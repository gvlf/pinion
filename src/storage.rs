use std::{
    collections::BTreeMap,
    fs::{self, File, OpenOptions},
    io::Write,
    path::{Path, PathBuf},
};

use anyhow::{Context, Result};
use directories::ProjectDirs;
use serde::{Deserialize, Serialize};

use crate::model::{Request, Settings, Transfer};

pub const HISTORY_LIMIT: usize = 500;

pub fn data_directory() -> Result<PathBuf> {
    let dirs = ProjectDirs::from("", "", "Pinion")
        .context("The system has no application data directory")?;
    Ok(dirs.data_local_dir().to_owned())
}

pub fn ensure_data_directory(directory: &Path) -> Result<()> {
    let mut builder = fs::DirBuilder::new();
    builder.recursive(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::DirBuilderExt;
        builder.mode(0o700);
    }
    builder
        .create(directory)
        .context("Create the Pinion data directory")
}

#[derive(Default, Deserialize, Serialize)]
#[serde(default)]
pub struct State {
    pub settings: Settings,
    pub requests: BTreeMap<String, Request>,
    pub history: Vec<Transfer>,
}

pub struct Storage {
    pub directory: PathBuf,
    _lock: File,
}

impl Storage {
    pub fn open_default() -> Result<Self> {
        Self::open(&data_directory()?)
    }

    pub fn open(directory: &Path) -> Result<Self> {
        ensure_data_directory(directory)?;
        let lock = OpenOptions::new()
            .read(true)
            .write(true)
            .create(true)
            .truncate(false)
            .open(directory.join("pinion.lock"))?;
        lock.try_lock()
            .context("Another Pinion window may already be using the download queue")?;
        Ok(Self {
            directory: directory.to_owned(),
            _lock: lock,
        })
    }

    pub fn load(&self) -> Result<State> {
        match File::open(self.directory.join("state.json")) {
            Ok(file) => serde_json::from_reader(file)
                .context("Read Pinion settings and history from state.json"),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(State::default()),
            Err(error) => Err(error).context("Open Pinion settings and history"),
        }
    }

    pub fn save(&self, state: &State) -> Result<()> {
        let mut temporary = tempfile::NamedTempFile::new_in(&self.directory)?;
        serde_json::to_writer(temporary.as_file_mut(), state)?;
        temporary.as_file_mut().flush()?;
        temporary.as_file().sync_all()?;
        temporary
            .persist(self.directory.join("state.json"))
            .context("Save Pinion settings and history")?;
        Ok(())
    }
}
