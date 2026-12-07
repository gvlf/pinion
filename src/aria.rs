use std::{
    ffi::OsString,
    fs::{self, File, OpenOptions},
    io::{Read, Write},
    net::{Ipv4Addr, TcpListener},
    path::{Path, PathBuf},
    process::{Child, Command, Stdio},
    thread,
    time::{Duration, Instant},
};

use anyhow::{Context, Result, anyhow, bail};
use base64::{Engine as _, engine::general_purpose::STANDARD};
use serde::{Deserialize, de::DeserializeOwned};
use serde_json::{Value, json};

use crate::model::{Request, Source, Status, Transfer};

const MAX_TORRENT_BYTES: u64 = 8 * 1024 * 1024;
const STATUS_KEYS: &[&str] = &[
    "gid",
    "status",
    "totalLength",
    "completedLength",
    "downloadSpeed",
    "errorMessage",
    "dir",
    "files",
    "bittorrent",
    "followedBy",
];

struct Rpc {
    agent: ureq::Agent,
    url: String,
    token: Value,
}

impl Rpc {
    fn new(port: u16, secret: &str) -> Self {
        Self {
            agent: ureq::Agent::config_builder()
                .proxy(None)
                .max_redirects(0)
                .http_status_as_error(false)
                .timeout_global(Some(Duration::from_secs(2)))
                .build()
                .into(),
            url: format!("http://127.0.0.1:{port}/jsonrpc"),
            token: json!(format!("token:{secret}")),
        }
    }

    fn authenticated(&self, params: Vec<Value>) -> Vec<Value> {
        std::iter::once(self.token.clone()).chain(params).collect()
    }

    fn call<T: DeserializeOwned>(&self, method: &str, params: Vec<Value>) -> Result<T> {
        self.send(method, self.authenticated(params))
    }

    fn send<T: DeserializeOwned>(&self, method: &str, params: Vec<Value>) -> Result<T> {
        #[derive(Deserialize)]
        struct Reply {
            result: Option<Value>,
            error: Option<RpcError>,
        }
        #[derive(Deserialize)]
        struct RpcError {
            message: String,
        }

        let response: Reply = self
            .agent
            .post(&self.url)
            .send_json(json!({"jsonrpc": "2.0", "id": 1, "method": method, "params": params}))
            .context("Could not reach the local aria2 process")?
            .body_mut()
            .with_config()
            .limit(32 * 1024 * 1024)
            .read_json()
            .context("Could not read the aria2 reply")?;
        if let Some(error) = response.error {
            bail!("{}", error.message);
        }
        serde_json::from_value(response.result.context("aria2 returned no result")?)
            .with_context(|| format!("aria2 returned an invalid result for {method}"))
    }
}

pub struct Aria {
    child: Child,
    rpc: Rpc,
    version: String,
    _config: tempfile::NamedTempFile,
    log: tempfile::NamedTempFile,
}

impl Aria {
    pub fn start(executable: &std::ffi::OsStr, data_dir: &Path, max_downloads: u8) -> Result<Self> {
        let mut random = [0; 32];
        getrandom::fill(&mut random)
            .map_err(|error| anyhow!("Generate the aria2 RPC secret: {error}"))?;
        let secret: String = random.iter().map(|byte| format!("{byte:02x}")).collect();
        let mut config = tempfile::NamedTempFile::new_in(data_dir)?;
        writeln!(config, "rpc-secret={secret}")?;
        config.flush()?;

        let session = data_dir.join("aria2.session");
        OpenOptions::new()
            .create(true)
            .append(true)
            .open(&session)
            .context("Open the aria2 session file")?;
        let log = tempfile::NamedTempFile::new_in(data_dir)?;
        let log_output = log.reopen()?;
        let port = TcpListener::bind((Ipv4Addr::LOCALHOST, 0))?
            .local_addr()?
            .port();
        let mut command = Command::new(executable);
        command
            .arg(path_option("--conf-path=", config.path()))
            .args([
                "--enable-rpc=true",
                "--rpc-listen-all=false",
                "--rpc-allow-origin-all=false",
                "--rpc-max-request-size=12M",
            ])
            .arg(format!("--rpc-listen-port={port}"))
            .arg(path_option("--input-file=", &session))
            .arg(path_option("--save-session=", &session))
            .arg(path_option("--dht-file-path=", &data_dir.join("dht.dat")))
            .arg(path_option("--dht-file-path6=", &data_dir.join("dht6.dat")))
            .arg(format!("--stop-with-process={}", std::process::id()))
            .arg(format!("--max-concurrent-downloads={max_downloads}"))
            .args([
                "--save-session-interval=10",
                "--continue=true",
                "--seed-time=0",
                "--max-download-result=1000",
                "--summary-interval=0",
                "--show-console-readout=false",
                "--console-log-level=warn",
                "--enable-color=false",
            ])
            .stdin(Stdio::null())
            .stdout(log_output.try_clone()?)
            .stderr(log_output);
        #[cfg(windows)]
        {
            use std::os::windows::process::CommandExt;
            command.creation_flags(0x08000000);
        }

        let child = command.spawn().with_context(|| format!(
            "Could not start {}. Install aria2 and put aria2c on PATH, or set PINION_ARIA2 to its path",
            executable.to_string_lossy()
        ))?;
        let mut aria = Self {
            child,
            rpc: Rpc::new(port, &secret),
            version: String::new(),
            _config: config,
            log,
        };
        let deadline = Instant::now() + Duration::from_secs(4);
        loop {
            aria.check_process()?;
            if let Ok(version) = aria.rpc.call::<Version>("aria2.getVersion", vec![]) {
                aria.version = version.version;
                return Ok(aria);
            }
            if Instant::now() >= deadline {
                bail!(
                    "aria2 started but its local RPC service did not respond{}",
                    aria.log_suffix()
                );
            }
            thread::sleep(Duration::from_millis(80));
        }
    }

    pub fn version(&self) -> &str {
        &self.version
    }

    fn check_process(&mut self) -> Result<()> {
        if let Some(status) = self.child.try_wait()? {
            bail!("aria2 exited ({status}){}", self.log_suffix());
        }
        Ok(())
    }

    fn log_suffix(&self) -> String {
        let mut output = String::new();
        if let Ok(log) = self.log.reopen() {
            let _ = log.take(16 * 1024).read_to_string(&mut output);
        }
        output
            .lines()
            .rev()
            .map(str::trim)
            .find(|line| !line.is_empty())
            .map(|line| format!(". {}", line.chars().take(400).collect::<String>()))
            .unwrap_or_default()
    }

    pub fn jobs(&mut self, stopped_limit: usize) -> Result<Jobs> {
        self.check_process()?;
        let call = |method, params| json!({"methodName": method, "params": self.rpc.authenticated(params)});
        let calls = vec![
            call(
                "aria2.tellWaiting",
                vec![json!(0), json!(i32::MAX), json!(STATUS_KEYS)],
            ),
            call("aria2.tellActive", vec![json!(STATUS_KEYS)]),
            call(
                "aria2.tellStopped",
                vec![json!(-1), json!(stopped_limit), json!(STATUS_KEYS)],
            ),
        ];
        let [[waiting], [active], [stopped]] =
            self.rpc.send("system.multicall", vec![json!(calls)])?;
        Ok(Jobs {
            waiting,
            active,
            stopped,
        })
    }

    pub fn add(&self, request: &Request) -> Result<String> {
        let directory = request
            .directory
            .to_str()
            .context("aria2 requires a UTF-8 destination path")?;
        let options = json!({"dir": directory});
        match &request.source {
            Source::Url(url) => self.rpc.call("aria2.addUri", vec![json!([url]), options]),
            Source::Torrent(path) => {
                let file = File::open(path).with_context(|| format!("Open {}", path.display()))?;
                let mut bytes = Vec::new();
                file.take(MAX_TORRENT_BYTES + 1).read_to_end(&mut bytes)?;
                if bytes.len() as u64 > MAX_TORRENT_BYTES {
                    bail!("Torrent files can be at most 8 MiB");
                }
                self.rpc.call(
                    "aria2.addTorrent",
                    vec![json!(STANDARD.encode(bytes)), json!([]), options],
                )
            }
        }
    }

    pub fn control(&self, method: &str, id: &str) -> Result<()> {
        self.rpc.call::<String>(method, vec![json!(id)])?;
        Ok(())
    }

    pub fn set_concurrency(&self, count: u8) -> Result<()> {
        self.rpc.call::<String>(
            "aria2.changeGlobalOption",
            vec![json!({"max-concurrent-downloads": count.to_string()})],
        )?;
        Ok(())
    }

    pub fn save_session(&self) -> Result<()> {
        self.rpc.call::<String>("aria2.saveSession", vec![])?;
        Ok(())
    }
}

impl Drop for Aria {
    fn drop(&mut self) {
        if matches!(self.child.try_wait(), Ok(Some(_))) {
            return;
        }
        if !self.version.is_empty() {
            let _ = self.rpc.call::<String>("aria2.shutdown", vec![]);
            let deadline = Instant::now() + Duration::from_secs(3);
            while Instant::now() < deadline {
                if matches!(self.child.try_wait(), Ok(Some(_))) {
                    return;
                }
                thread::sleep(Duration::from_millis(40));
            }
        }
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

fn path_option(name: &str, path: &Path) -> OsString {
    let mut option = OsString::from(name);
    option.push(path);
    option
}

#[derive(Deserialize)]
struct Version {
    version: String,
}

pub struct Jobs {
    pub waiting: Vec<RawTransfer>,
    pub active: Vec<RawTransfer>,
    pub stopped: Vec<RawTransfer>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RawTransfer {
    pub gid: String,
    pub status: Status,
    #[serde(default)]
    pub followed_by: Vec<String>,
    total_length: String,
    completed_length: String,
    download_speed: String,
    #[serde(default)]
    error_message: Option<String>,
    #[serde(default)]
    dir: PathBuf,
    #[serde(default)]
    files: Vec<RawFile>,
    bittorrent: Option<BitTorrent>,
}

#[derive(Deserialize)]
struct RawFile {
    path: PathBuf,
}

#[derive(Deserialize)]
struct BitTorrent {
    info: Option<TorrentInfo>,
}

#[derive(Deserialize)]
struct TorrentInfo {
    name: String,
}

impl RawTransfer {
    pub fn display(self, request: Option<&Request>) -> Transfer {
        let directory = if self.dir.as_os_str().is_empty() {
            request
                .map(|request| request.directory.clone())
                .unwrap_or_default()
        } else {
            self.dir
        };
        let files: Vec<_> = self
            .files
            .into_iter()
            .map(|file| file.path)
            .filter(|path| !path.as_os_str().is_empty())
            .collect();
        let name = self
            .bittorrent
            .and_then(|torrent| torrent.info)
            .map(|info| info.name)
            .filter(|name| !name.is_empty())
            .or_else(|| {
                files
                    .first()
                    .and_then(|path| path.file_name())
                    .map(|name| name.to_string_lossy().into_owned())
            })
            .or_else(|| request.map(|request| request.source.label()))
            .unwrap_or_else(|| "Download".into());

        Transfer {
            id: self.gid,
            name,
            status: self.status,
            total: self.total_length.parse().unwrap_or(0),
            completed: self.completed_length.parse().unwrap_or(0),
            speed: self.download_speed.parse().unwrap_or(0),
            directory,
            files,
            error: self.error_message.filter(|message| !message.is_empty()),
            retryable: request.is_some(),
        }
    }
}

pub fn destination(path: &Path) -> Result<PathBuf> {
    if path.as_os_str().is_empty() {
        bail!("Choose a download folder");
    }
    let path_text = path
        .to_str()
        .context("aria2 requires a UTF-8 destination path")?;
    if path_text.contains(['\n', '\r']) {
        bail!("The download folder cannot contain a line break");
    }
    fs::create_dir_all(path)
        .with_context(|| format!("Create download folder {}", path.display()))?;
    std::path::absolute(path).context("Resolve the download folder")
}
