use std::path::{Path, PathBuf};

use anyhow::{Result, bail};
use directories::{BaseDirs, UserDirs};
use serde::{Deserialize, Serialize};
use url::Url;

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub struct Settings {
    pub download_dir: PathBuf,
    pub max_downloads: u8,
}

impl Default for Settings {
    fn default() -> Self {
        let download_dir = UserDirs::new()
            .and_then(|dirs| dirs.download_dir().map(Path::to_path_buf))
            .or_else(|| BaseDirs::new().map(|dirs| dirs.home_dir().join("Downloads")))
            .unwrap_or_else(|| PathBuf::from("Downloads"));
        Self {
            download_dir,
            max_downloads: 4,
        }
    }
}

#[derive(Clone, Debug, Deserialize, Serialize)]
pub enum Source {
    Url(String),
    Torrent(PathBuf),
}

impl Source {
    pub fn parse(line: &str) -> Result<Self> {
        if let Ok(url) = Url::parse(line) {
            match url.scheme() {
                "http" | "https" | "ftp" if url.has_host() && line.contains("://") => {
                    return Ok(Self::Url(line.to_owned()));
                }
                "magnet"
                    if url
                        .query_pairs()
                        .any(|(key, value)| key == "xt" && !value.is_empty()) =>
                {
                    return Ok(Self::Url(line.to_owned()));
                }
                "file" => {
                    let path = url
                        .to_file_path()
                        .map_err(|()| anyhow::anyhow!("Invalid local file URL"))?;
                    return Self::torrent(path);
                }
                _ => {}
            }
        }
        if line.contains("://") || line.to_ascii_lowercase().starts_with("magnet:") {
            bail!("Enter a valid HTTP, HTTPS, FTP, or magnet link.");
        }
        Self::torrent(expand_path(line))
    }

    pub fn torrent(path: PathBuf) -> Result<Self> {
        if path
            .extension()
            .is_some_and(|ext| ext.eq_ignore_ascii_case("torrent"))
        {
            return Ok(Self::Torrent(path));
        }
        bail!("Enter an HTTP, HTTPS, FTP, or magnet link, or a local .torrent path.")
    }

    pub fn label(&self) -> String {
        match self {
            Self::Url(raw) => {
                let Ok(url) = Url::parse(raw) else {
                    return "Download".into();
                };
                if url.scheme() == "magnet" {
                    return url
                        .query_pairs()
                        .find(|(key, value)| key == "dn" && !value.is_empty())
                        .map_or_else(|| "Magnet download".into(), |(_, value)| value.into_owned());
                }
                url.path_segments()
                    .and_then(|mut segments| segments.rfind(|segment| !segment.is_empty()))
                    .map(|segment| {
                        percent_encoding::percent_decode_str(segment)
                            .decode_utf8_lossy()
                            .into_owned()
                    })
                    .or_else(|| url.host_str().map(str::to_owned))
                    .unwrap_or_else(|| "Download".into())
            }
            Self::Torrent(path) => path
                .file_stem()
                .unwrap_or_default()
                .to_string_lossy()
                .into_owned(),
        }
    }
}

pub fn expand_path(value: &str) -> PathBuf {
    if let Some(relative) = value.trim().strip_prefix("~/")
        && let Some(base) = BaseDirs::new()
    {
        return base.home_dir().join(relative);
    }
    PathBuf::from(value.trim())
}

#[derive(Clone, Debug, Deserialize, Serialize)]
pub struct Request {
    pub source: Source,
    pub directory: PathBuf,
}

#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Status {
    Active,
    Waiting,
    Paused,
    Complete,
    Error,
    Removed,
}

impl Status {
    pub fn label(self) -> &'static str {
        match self {
            Self::Active => "Downloading",
            Self::Waiting => "Queued",
            Self::Paused => "Paused",
            Self::Complete => "Complete",
            Self::Error => "Failed",
            Self::Removed => "Removed",
        }
    }

    pub fn is_finished(self) -> bool {
        matches!(self, Self::Complete | Self::Error | Self::Removed)
    }
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub struct Transfer {
    pub id: String,
    pub name: String,
    pub status: Status,
    pub total: u64,
    pub completed: u64,
    pub speed: u64,
    pub directory: PathBuf,
    pub files: Vec<PathBuf>,
    pub error: Option<String>,
    pub retryable: bool,
}

impl Transfer {
    pub fn fraction(&self) -> f32 {
        if self.status == Status::Complete {
            return 1.0;
        }
        if self.total == 0 {
            return 0.0;
        }
        (self.completed as f64 / self.total as f64).min(1.0) as f32
    }

    pub fn eta(&self) -> Option<u64> {
        if self.status == Status::Active && self.speed > 0 && self.total > self.completed {
            return Some((self.total - self.completed).div_ceil(self.speed));
        }
        None
    }
}
