use std::{
    fs::{self, File, OpenOptions},
    io::{self, Read, Write},
    path::{Path, PathBuf},
    sync::{
        Arc,
        mpsc::{self, Receiver, Sender},
    },
    thread,
    time::Duration,
};

use anyhow::{Context, Result, bail, ensure};
use eframe::egui;
use semver::Version;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use tempfile::NamedTempFile;

use crate::storage::{data_directory, ensure_data_directory};

const MAX_BINARY_BYTES: u64 = 128 * 1024 * 1024;
const APP_VERSION: &str = env!("CARGO_PKG_VERSION");

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    Pinion,
    Aria,
}

impl Kind {
    pub fn label(self) -> &'static str {
        match self {
            Self::Pinion => "Pinion",
            Self::Aria => "aria2",
        }
    }
}

#[derive(Clone)]
pub struct Candidate {
    pub kind: Kind,
    pub version: Version,
    name: String,
    tag: String,
    stamp: Stamp,
}

#[derive(Default)]
pub struct Available {
    pub app: Option<Candidate>,
    pub aria: Option<Candidate>,
}

pub enum Event {
    DownloadingAria(Version),
    AriaReady,
    Checked(Result<Box<Available>, String>),
    Installed(Kind, Result<Version, String>),
}

pub struct Updater {
    commands: Sender<Job>,
    events: Receiver<Event>,
}

enum Job {
    Check,
    Install(Candidate),
}

impl Updater {
    pub fn spawn(context: egui::Context) -> io::Result<Self> {
        let (commands, inbox) = mpsc::channel();
        let (outbox, events) = mpsc::channel();
        thread::Builder::new()
            .name("pinion-updates".into())
            .spawn(move || {
                let send = |event| {
                    let _ = outbox.send(event);
                    context.request_repaint();
                };
                while let Ok(job) = inbox.recv() {
                    let event = match job {
                        Job::Check => Event::Checked(
                            (|| {
                                let source = Source::configured()?.context(
                                    "This build has no GitHub release repository configured",
                                )?;
                                source.check(&send).map(Box::new)
                            })()
                            .map_err(|error| format!("{error:#}")),
                        ),
                        Job::Install(candidate) => Event::Installed(
                            candidate.kind,
                            (|| {
                                let source = Source::configured()?.context(
                                    "This build has no GitHub release repository configured",
                                )?;
                                source.install(&candidate)?;
                                Ok::<_, anyhow::Error>(candidate.version)
                            })()
                            .map_err(|error| format!("{error:#}")),
                        ),
                    };
                    send(event);
                }
            })?;
        Ok(Self { commands, events })
    }

    pub fn check(&self) -> bool {
        self.commands.send(Job::Check).is_ok()
    }

    pub fn install(&self, candidate: Candidate) -> bool {
        self.commands.send(Job::Install(candidate)).is_ok()
    }

    pub fn events(&self) -> impl Iterator<Item = Event> + '_ {
        self.events.try_iter()
    }
}

struct Platform {
    name: &'static str,
    suffix: &'static str,
}

impl Platform {
    fn current() -> Option<Self> {
        match (std::env::consts::OS, std::env::consts::ARCH) {
            ("windows", "x86_64") => Some(Self {
                name: "windows-x86_64",
                suffix: ".exe",
            }),
            ("linux", "x86_64") => Some(Self {
                name: "linux-x86_64",
                suffix: "",
            }),
            _ => None,
        }
    }

    fn app_asset(&self) -> String {
        format!("pinion-{}{}", self.name, self.suffix)
    }

    fn aria_version(&self, filename: &str) -> Option<Version> {
        let ending = format!("-{}{}", self.name, self.suffix);
        let version =
            Version::parse(filename.strip_prefix("aria2-")?.strip_suffix(&ending)?).ok()?;
        version.pre.is_empty().then_some(version)
    }
}

fn release_repo() -> Option<String> {
    option_env!("PINION_RELEASE_REPOSITORY")
        .map(str::to_owned)
        .or_else(|| std::env::var("PINION_RELEASE_REPOSITORY").ok())
        .filter(|value| !value.is_empty())
}

pub fn enabled() -> bool {
    release_repo().is_some() && Platform::current().is_some()
}

pub fn aria_executable(data_dir: &Path) -> Result<Option<PathBuf>> {
    if let Some(executable) = std::env::var_os("PINION_ARIA2") {
        return Ok(Some(PathBuf::from(executable)));
    }
    if !enabled() {
        return Ok(Some(PathBuf::from("aria2c")));
    }
    Ok(AriaInstall::new(data_dir)
        .current()?
        .map(|entry| entry.path))
}

struct Source {
    repo: String,
    platform: Platform,
}

impl Source {
    fn configured() -> Result<Option<Self>> {
        let (Some(repo), Some(platform)) = (release_repo(), Platform::current()) else {
            return Ok(None);
        };
        let (owner, name) = repo
            .split_once('/')
            .context("Release repository must use owner/repository")?;
        ensure!(
            valid_slug(owner) && valid_slug(name),
            "Release repository must use owner/repository"
        );
        Ok(Some(Self { repo, platform }))
    }

    fn check(&self, send: &impl Fn(Event)) -> Result<Available> {
        let release: Release = https_agent(Duration::from_secs(12))
            .get(format!(
                "https://api.github.com/repos/{}/releases/latest",
                self.repo
            ))
            .header("Accept", "application/vnd.github+json")
            .call()
            .context("Check Pinion's latest GitHub release")?
            .body_mut()
            .with_config()
            .limit(2 * 1024 * 1024)
            .read_json()
            .context("Read the GitHub release information")?;
        let version = release.version()?;
        let mut available = Available::default();
        if std::env::var_os("PINION_ARIA2").is_none() {
            let data_dir = data_directory()?;
            let current = AriaInstall::new(&data_dir).current()?;
            let newest = release.aria(
                &self.platform,
                current.as_ref().map(|current| &current.version),
            )?;
            match (current, newest) {
                (None, Some(candidate)) => {
                    send(Event::DownloadingAria(candidate.version.clone()));
                    self.install(&candidate)?;
                    send(Event::AriaReady);
                }
                (None, None) => {
                    bail!("The latest Pinion release has no aria2 binary for this platform")
                }
                (Some(_), candidate) => available.aria = candidate,
            }
        }
        if version > Version::parse(APP_VERSION)? {
            available.app = release.app(version, &self.platform)?;
        }
        Ok(available)
    }

    fn install(&self, candidate: &Candidate) -> Result<()> {
        let directory = data_directory()?;
        ensure_data_directory(&directory)?;
        let url = format!(
            "https://github.com/{}/releases/download/{}/{}",
            self.repo, candidate.tag, candidate.name
        );
        let mut response = https_agent(Duration::from_secs(75))
            .get(&url)
            .call()
            .with_context(|| {
                format!("Download {} {}", candidate.kind.label(), candidate.version)
            })?;
        let mut temporary = NamedTempFile::new_in(&directory)?;
        copy_verified(
            response.body_mut().as_reader(),
            temporary.as_file_mut(),
            &candidate.stamp,
        )?;
        temporary.as_file_mut().flush()?;
        temporary.as_file().sync_all()?;
        match candidate.kind {
            Kind::Aria => AriaInstall::new(&directory).install(candidate, temporary),
            Kind::Pinion => {
                let _lock = lock(&directory.join("app-update.lock"))?;
                apply_app_update(&std::env::current_exe()?, temporary.reopen()?).context(
                    "Replace the Pinion executable. The folder containing it must be writable",
                )
            }
        }
    }
}

fn valid_slug(value: &str) -> bool {
    !value.is_empty()
        && value != "."
        && value != ".."
        && value
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || b"-_.".contains(&byte))
}

fn https_agent(timeout: Duration) -> ureq::Agent {
    #[allow(
        deprecated,
        reason = "ring supports the portable Windows and Linux builds"
    )]
    let provider = rustls::crypto::ring::default_provider();
    let tls = ureq::tls::TlsConfig::builder()
        .unversioned_rustls_crypto_provider(Arc::new(provider))
        .build();
    ureq::Agent::config_builder()
        .tls_config(tls)
        .https_only(true)
        .max_redirects(5)
        .user_agent(concat!("Pinion/", env!("CARGO_PKG_VERSION")))
        .timeout_global(Some(timeout))
        .build()
        .into()
}

#[derive(Deserialize)]
struct Release {
    tag_name: String,
    assets: Vec<ReleaseAsset>,
}

#[derive(Deserialize)]
struct ReleaseAsset {
    name: String,
    size: u64,
    digest: Option<String>,
}

impl Release {
    fn version(&self) -> Result<Version> {
        let version = Version::parse(
            self.tag_name
                .strip_prefix('v')
                .context("A release tag must start with v")?,
        )?;
        ensure!(
            version.pre.is_empty() && version.build.is_empty(),
            "Pinion needs a stable vMAJOR.MINOR.PATCH release"
        );
        Ok(version)
    }

    fn app(&self, version: Version, platform: &Platform) -> Result<Option<Candidate>> {
        let name = platform.app_asset();
        self.assets
            .iter()
            .find(|asset| asset.name == name)
            .map(|asset| self.candidate(Kind::Pinion, asset, version))
            .transpose()
    }

    fn aria(&self, platform: &Platform, installed: Option<&Version>) -> Result<Option<Candidate>> {
        self.assets
            .iter()
            .filter_map(|asset| {
                platform
                    .aria_version(&asset.name)
                    .map(|version| (version, asset))
            })
            .filter(|(version, _)| installed.is_none_or(|installed| version > installed))
            .max_by(|a, b| a.0.cmp(&b.0))
            .map(|(version, asset)| self.candidate(Kind::Aria, asset, version))
            .transpose()
    }

    fn candidate(&self, kind: Kind, asset: &ReleaseAsset, version: Version) -> Result<Candidate> {
        let digest = asset
            .digest
            .as_deref()
            .and_then(|digest| digest.strip_prefix("sha256:"))
            .with_context(|| {
                format!("GitHub did not provide a SHA-256 digest for {}", asset.name)
            })?;
        let stamp = Stamp {
            bytes: asset.size,
            sha256: digest.to_ascii_lowercase(),
        };
        stamp.validate()?;
        Ok(Candidate {
            kind,
            version,
            tag: self.tag_name.clone(),
            name: asset.name.clone(),
            stamp,
        })
    }
}

#[derive(Clone, Deserialize, Serialize)]
struct Stamp {
    bytes: u64,
    sha256: String,
}

impl Stamp {
    fn validate(&self) -> Result<()> {
        ensure!(
            (1..=MAX_BINARY_BYTES).contains(&self.bytes),
            "The release file size is outside Pinion's limits"
        );
        ensure!(
            self.sha256.len() == 64 && self.sha256.bytes().all(|byte| byte.is_ascii_hexdigit()),
            "Invalid SHA-256 digest"
        );
        Ok(())
    }
}

fn copy_verified(reader: impl Read, mut output: impl Write, stamp: &Stamp) -> Result<()> {
    stamp.validate()?;
    let mut sha = Sha256::new();
    let mut bounded = reader.take(stamp.bytes + 1);
    let mut bytes = 0;
    let mut buffer = [0; 32 * 1024];
    loop {
        let read = bounded.read(&mut buffer)?;
        if read == 0 {
            break;
        }
        bytes += read as u64;
        ensure!(
            bytes <= stamp.bytes,
            "The release file is larger than expected"
        );
        sha.update(&buffer[..read]);
        output.write_all(&buffer[..read])?;
    }
    ensure!(
        bytes == stamp.bytes,
        "The release file is shorter than expected"
    );
    ensure!(
        format!("{:x}", sha.finalize()) == stamp.sha256,
        "The release file failed SHA-256 verification"
    );
    Ok(())
}

#[derive(Deserialize, Serialize)]
struct StoredAria {
    version: Version,
    stamp: Stamp,
}

struct CurrentAria {
    version: Version,
    path: PathBuf,
}

struct AriaInstall(PathBuf);

impl AriaInstall {
    fn new(data_dir: &Path) -> Self {
        Self(data_dir.join("aria2"))
    }

    fn binary(&self, installed: &StoredAria) -> PathBuf {
        self.0.join(format!(
            "aria2c-{}-{}{}",
            installed.version,
            installed.stamp.sha256,
            std::env::consts::EXE_SUFFIX
        ))
    }

    fn current(&self) -> Result<Option<CurrentAria>> {
        let marker = match File::open(self.0.join("installed.json")) {
            Ok(file) => file,
            Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(None),
            Err(error) => return Err(error).context("Open the managed aria2 installation"),
        };
        let Ok(installed) = serde_json::from_reader::<_, StoredAria>(marker.take(4096)) else {
            return Ok(None);
        };
        if installed.stamp.validate().is_err() {
            return Ok(None);
        }
        let path = self.binary(&installed);
        let file = match File::open(&path) {
            Ok(file) => file,
            Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(None),
            Err(error) => return Err(error).context("Read the managed aria2 binary"),
        };
        if copy_verified(file, io::sink(), &installed.stamp).is_err() {
            return Ok(None);
        }
        Ok(Some(CurrentAria {
            version: installed.version,
            path,
        }))
    }

    fn install(&self, candidate: &Candidate, bin: NamedTempFile) -> Result<()> {
        fs::create_dir_all(&self.0).context("Create the managed aria2 directory")?;
        let _lock = lock(&self.0.join("install.lock"))?;
        if self
            .current()?
            .is_some_and(|current| current.version >= candidate.version)
        {
            return Ok(());
        }

        let installed = StoredAria {
            version: candidate.version.clone(),
            stamp: candidate.stamp.clone(),
        };
        let path = self.binary(&installed);
        make_executable(bin.as_file(), None)?;
        bin.persist(&path)
            .context("Save the verified aria2 binary")?;
        let mut command = std::process::Command::new(&path);
        command.arg("--version");
        #[cfg(windows)]
        {
            use std::os::windows::process::CommandExt;
            command.creation_flags(0x08000000);
        }
        let result = command
            .output()
            .context("Start the verified aria2 binary")?;
        let output = String::from_utf8_lossy(&result.stdout);
        let expected = format!("aria2 version {}", installed.version);
        ensure!(
            result.status.success() && output.lines().next() == Some(expected.as_str()),
            "The downloaded aria2 did not report version {}",
            installed.version
        );

        let mut marker = NamedTempFile::new_in(&self.0)?;
        serde_json::to_writer(marker.as_file_mut(), &installed)?;
        marker.as_file().sync_all()?;
        marker
            .persist(self.0.join("installed.json"))
            .context("Activate the verified aria2 installation")?;
        Ok(())
    }
}

fn lock(path: &Path) -> Result<File> {
    let file = OpenOptions::new()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .open(path)?;
    file.try_lock()
        .context("Another Pinion window is already installing an update")?;
    Ok(file)
}

fn make_executable(file: &File, original: Option<&File>) -> Result<()> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mode = original
            .map(|file| file.metadata().map(|m| m.permissions().mode() & 0o777))
            .transpose()?
            .unwrap_or(0o700);
        file.set_permissions(fs::Permissions::from_mode(mode))?;
    }
    #[cfg(not(unix))]
    let _ = (file, original);
    Ok(())
}

fn apply_app_update(path: &Path, mut payload: File) -> Result<()> {
    let folder = path.parent().context("Find the Pinion executable folder")?;
    let mut candidate = NamedTempFile::new_in(folder)?;
    io::copy(&mut payload, candidate.as_file_mut())?;
    make_executable(candidate.as_file(), Some(&File::open(path)?))?;
    candidate.as_file().sync_all()?;

    #[cfg(not(windows))]
    candidate.persist(path)?;
    #[cfg(windows)]
    {
        let mut name = path
            .file_name()
            .context("Find the Pinion executable name")?
            .to_owned();
        name.push(".previous");
        let backup = folder.join(name);
        match fs::remove_file(&backup) {
            Ok(()) => {}
            Err(error) if error.kind() == io::ErrorKind::NotFound => {}
            Err(error) => return Err(error).context("Remove the backup from the previous update"),
        }
        fs::rename(path, &backup).context("Back up the running Pinion executable")?;
        if let Err(error) = candidate.persist_noclobber(path) {
            fs::rename(&backup, path).with_context(|| {
                format!(
                    "Could not restore the executable from {} after: {error}",
                    backup.display()
                )
            })?;
            return Err(error).context("Restore the original executable after the update failed");
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn stamp(payload: &[u8]) -> Stamp {
        Stamp {
            bytes: payload.len() as u64,
            sha256: format!("{:x}", Sha256::digest(payload)),
        }
    }

    #[test]
    fn rejects_bad_release_sizes_and_digests() {
        let payload = b"verified binary";
        let mut output = Vec::new();
        copy_verified(payload.as_slice(), &mut output, &stamp(payload)).unwrap();
        assert_eq!(output, payload);
        assert!(copy_verified(&payload[..2], io::sink(), &stamp(payload)).is_err());
        assert!(copy_verified(b"different file!".as_slice(), io::sink(), &stamp(payload)).is_err());
        let mut oversized = payload.to_vec();
        oversized.push(1);
        assert!(copy_verified(oversized.as_slice(), io::sink(), &stamp(payload)).is_err());
    }

    #[test]
    fn picks_the_newer_matching_runtime_and_requires_its_digest() {
        let platform = Platform {
            name: "windows-x86_64",
            suffix: ".exe",
        };
        let digest = format!("sha256:{}", stamp(b"aria2 executable").sha256);
        let mut release = Release {
            tag_name: "v0.2.0".into(),
            assets: [
                "aria2-1.37.0-windows-x86_64.exe",
                "aria2-1.39.0-linux-x86_64",
                "aria2-1.38.0-windows-x86_64.exe",
            ]
            .into_iter()
            .map(|name| ReleaseAsset {
                name: name.into(),
                size: 15,
                digest: Some(digest.clone()),
            })
            .collect(),
        };
        assert_eq!(
            release
                .aria(&platform, Some(&Version::new(1, 37, 0)))
                .unwrap()
                .unwrap()
                .version,
            Version::new(1, 38, 0)
        );
        assert!(
            release
                .aria(&platform, Some(&Version::new(1, 38, 0)))
                .unwrap()
                .is_none()
        );
        release.assets[2].digest = None;
        assert!(release.aria(&platform, None).is_err());
    }

    #[test]
    fn cached_aria_requires_an_intact_binary() {
        let folder = tempfile::tempdir().unwrap();
        let install = AriaInstall::new(folder.path());
        fs::create_dir(&install.0).unwrap();
        let marker = StoredAria {
            version: Version::new(1, 37, 0),
            stamp: stamp(b"aria2 binary"),
        };
        let path = install.binary(&marker);
        serde_json::to_writer(
            File::create(install.0.join("installed.json")).unwrap(),
            &marker,
        )
        .unwrap();
        assert!(install.current().unwrap().is_none());
        fs::write(&path, b"aria2 binary").unwrap();
        assert_eq!(install.current().unwrap().unwrap().path, path);
        fs::write(&path, b"corrupt file").unwrap();
        assert!(install.current().unwrap().is_none());
    }

    #[test]
    fn verified_app_payload_replaces_the_existing_portable_file() {
        let folder = tempfile::tempdir().unwrap();
        let application = folder.path().join("pinion.exe");
        let update = folder.path().join("new.exe");
        fs::write(&application, b"old app").unwrap();
        fs::write(&update, b"new app").unwrap();
        apply_app_update(&application, File::open(update).unwrap()).unwrap();
        assert_eq!(fs::read(&application).unwrap(), b"new app");
        #[cfg(windows)]
        assert_eq!(
            fs::read(folder.path().join("pinion.exe.previous")).unwrap(),
            b"old app"
        );
    }
}
