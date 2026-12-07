use std::{
    collections::HashSet,
    path::{Path, PathBuf},
    sync::mpsc::{self, Receiver, RecvTimeoutError, Sender},
    thread::{self, JoinHandle},
    time::Duration,
};

use anyhow::{Context, Result, bail};
use eframe::egui;

use crate::{
    aria::{Aria, destination},
    model::{Request, Settings, Source, Status, Transfer},
    storage::{HISTORY_LIMIT, State, Storage},
    updates,
};

#[cfg(test)]
mod tests;

const POLL_INTERVAL: Duration = Duration::from_millis(650);

#[derive(Clone, Debug, Default, PartialEq)]
pub enum Connection {
    #[default]
    Connecting,
    NeedsAria,
    Ready(String),
    Unavailable(String),
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Snapshot {
    pub connection: Connection,
    pub settings: Settings,
    pub transfers: Vec<Transfer>,
    pub warning: Option<String>,
}

pub enum Action {
    Pause,
    Resume,
    Retry,
    Remove,
}

pub enum Command {
    Add(Vec<Source>, PathBuf),
    Control(Action, String),
    Configure(Settings),
    Open(PathBuf),
    Reconnect,
    ActivateAria,
    Stop,
}

pub struct Rejection {
    pub source: Source,
    pub message: String,
}

pub enum Event {
    Snapshot(Snapshot),
    Added {
        accepted: usize,
        rejected: Vec<Rejection>,
    },
    Configured(Result<(), String>),
    ActionFinished(Result<String, String>),
}

pub struct Worker {
    commands: Sender<Command>,
    events: Receiver<Event>,
    thread: Option<JoinHandle<()>>,
}

impl Worker {
    pub fn spawn(context: egui::Context) -> std::io::Result<Self> {
        let (commands, inbox) = mpsc::channel();
        let (outbox, events) = mpsc::channel();
        let thread = thread::Builder::new()
            .name("pinion-downloads".into())
            .spawn(move || {
                run(inbox, |event| {
                    let _ = outbox.send(event);
                    context.request_repaint();
                });
            })?;
        Ok(Self {
            commands,
            events,
            thread: Some(thread),
        })
    }

    pub fn send(&self, command: Command) -> bool {
        self.commands.send(command).is_ok()
    }

    pub fn events(&self) -> impl Iterator<Item = Event> + '_ {
        self.events.try_iter()
    }
}

impl Drop for Worker {
    fn drop(&mut self) {
        let _ = self.commands.send(Command::Stop);
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

fn run(inbox: Receiver<Command>, send: impl Fn(Event)) {
    let mut snapshot = Snapshot::default();
    let mut engine = None;
    connect(&mut engine, &mut snapshot, &send);
    loop {
        match inbox.recv_timeout(POLL_INTERVAL) {
            Err(RecvTimeoutError::Disconnected) | Ok(Command::Stop) => break,
            Ok(Command::Reconnect) => connect(&mut engine, &mut snapshot, &send),
            Ok(Command::ActivateAria) => {
                if engine.as_ref().is_none_or(|engine| engine.aria.is_none()) {
                    connect(&mut engine, &mut snapshot, &send);
                }
            }
            Ok(Command::Open(path)) => {
                send(Event::ActionFinished(
                    open_path(&path).map_err(|error| format!("{error:#}")),
                ));
            }
            instruction => {
                if let Some(engine) = engine.as_mut() {
                    match instruction {
                        Ok(Command::Add(sources, directory)) => {
                            let (accepted, rejected) = engine.add(sources, &directory);
                            publish(engine, &mut snapshot, &send);
                            send(Event::Added { accepted, rejected });
                        }
                        Ok(Command::Control(action, id)) => {
                            let result = engine
                                .control(action, &id)
                                .map_err(|error| format!("{error:#}"));
                            publish(engine, &mut snapshot, &send);
                            send(Event::ActionFinished(result));
                        }
                        Ok(Command::Configure(settings)) => {
                            let result = engine
                                .configure(settings)
                                .map_err(|error| format!("{error:#}"));
                            publish(engine, &mut snapshot, &send);
                            send(Event::Configured(result));
                        }
                        Err(RecvTimeoutError::Timeout) => publish(engine, &mut snapshot, &send),
                        _ => unreachable!(),
                    }
                } else {
                    let message = || {
                        "Pinion could not open its local queue. Reconnect and try again.".to_owned()
                    };
                    match instruction {
                        Ok(Command::Add(sources, _)) => send(Event::Added {
                            accepted: 0,
                            rejected: sources
                                .into_iter()
                                .map(|source| Rejection {
                                    source,
                                    message: message(),
                                })
                                .collect(),
                        }),
                        Ok(Command::Configure(_)) => send(Event::Configured(Err(message()))),
                        Ok(Command::Control(..)) => send(Event::ActionFinished(Err(message()))),
                        _ => {}
                    }
                }
            }
        }
    }
    if let Some(engine) = engine.as_mut() {
        engine.shutdown();
    }
}

fn connect(engine: &mut Option<Engine>, snapshot: &mut Snapshot, send: &impl Fn(Event)) {
    snapshot.connection = Connection::Connecting;
    send(Event::Snapshot(snapshot.clone()));
    if engine.is_none() {
        match Storage::open_default().and_then(Engine::open) {
            Ok(opened) => *engine = Some(opened),
            Err(error) => {
                snapshot.connection = Connection::Unavailable(format!("{error:#}"));
                send(Event::Snapshot(snapshot.clone()));
                return;
            }
        }
    }
    if let Some(engine) = engine.as_mut() {
        match updates::aria_executable(&engine.storage.directory) {
            Ok(Some(executable)) => engine.connect(executable.as_os_str()),
            Ok(None) => engine.connection = Connection::NeedsAria,
            Err(error) => engine.connection = Connection::Unavailable(format!("{error:#}")),
        }
        publish(engine, snapshot, send);
    }
}

fn publish(engine: &mut Engine, last: &mut Snapshot, send: &impl Fn(Event)) {
    engine.refresh();
    let snapshot = engine.snapshot();
    if *last != snapshot {
        *last = snapshot.clone();
        send(Event::Snapshot(snapshot));
    }
}

fn open_path(path: &Path) -> Result<String> {
    if !path.exists() {
        bail!("{} is missing or has moved", path.display());
    }
    open::that_detached(path).with_context(|| format!("Open {}", path.display()))?;
    Ok(String::new())
}

struct Engine {
    aria: Option<Aria>,
    storage: Storage,
    state: State,
    live: Vec<Transfer>,
    stopped_ids: HashSet<String>,
    hidden: HashSet<String>,
    connection: Connection,
    warning: Option<String>,
    dirty: bool,
    session_dirty: bool,
}

impl Engine {
    fn open(storage: Storage) -> Result<Self> {
        let state = storage.load()?;
        Ok(Self {
            storage,
            state,
            aria: None,
            live: Vec::new(),
            stopped_ids: HashSet::new(),
            hidden: HashSet::new(),
            connection: Connection::Connecting,
            warning: None,
            dirty: false,
            session_dirty: false,
        })
    }

    fn connect(&mut self, executable: &std::ffi::OsStr) {
        self.shutdown();
        self.hidden.clear();
        self.stopped_ids.clear();
        match Aria::start(
            executable,
            &self.storage.directory,
            self.state.settings.max_downloads.clamp(1, 16),
        ) {
            Ok(aria) => {
                self.connection = Connection::Ready(aria.version().to_owned());
                self.aria = Some(aria);
            }
            Err(error) => self.connection = Connection::Unavailable(format!("{error:#}")),
        }
    }

    fn snapshot(&self) -> Snapshot {
        Snapshot {
            connection: self.connection.clone(),
            settings: self.state.settings.clone(),
            transfers: self
                .live
                .iter()
                .chain(&self.state.history)
                .cloned()
                .collect(),
            warning: self.warning.clone(),
        }
    }

    fn refresh(&mut self) {
        let finished_errors = self.refresh_transfers();
        self.warning = self
            .flush(finished_errors)
            .err()
            .map(|error| format!("{error:#}"));
    }

    fn refresh_transfers(&mut self) -> Vec<String> {
        let Some(aria) = self.aria.as_mut() else {
            return Vec::new();
        };
        let jobs = match aria.jobs(HISTORY_LIMIT) {
            Ok(jobs) => jobs,
            Err(error) => {
                self.connection = Connection::Unavailable(format!("{error:#}"));
                return Vec::new();
            }
        };
        self.connection = Connection::Ready(aria.version().to_owned());
        self.stopped_ids = jobs.stopped.iter().map(|job| job.gid.clone()).collect();
        let finished_errors = jobs
            .stopped
            .iter()
            .filter(|job| job.status == Status::Error)
            .map(|job| job.gid.clone())
            .collect();

        for job in &jobs.stopped {
            if !job.followed_by.is_empty()
                && let Some(request) = self.state.requests.remove(&job.gid)
            {
                for id in &job.followed_by {
                    self.state
                        .requests
                        .entry(id.clone())
                        .or_insert_with(|| request.clone());
                }
                self.dirty = true;
            }
        }

        for job in jobs.stopped.into_iter().rev() {
            if matches!(job.status, Status::Complete | Status::Error)
                && job.followed_by.is_empty()
                && !self.hidden.contains(&job.gid)
            {
                let request = self.state.requests.get(&job.gid);
                self.remember(job.display(request));
            }
        }
        self.live = jobs
            .active
            .into_iter()
            .chain(jobs.waiting)
            .filter(|job| !self.hidden.contains(&job.gid))
            .map(|job| {
                let request = self.state.requests.get(&job.gid);
                job.display(request)
            })
            .collect();
        finished_errors
    }

    fn remember(&mut self, transfer: Transfer) {
        if let Some(previous) = self
            .state
            .history
            .iter_mut()
            .find(|row| row.id == transfer.id)
        {
            if *previous != transfer {
                *previous = transfer;
                self.dirty = true;
            }
        } else {
            self.state.history.insert(0, transfer);
            if self.state.history.len() > HISTORY_LIMIT
                && let Some(expired) = self.state.history.pop()
            {
                self.state.requests.remove(&expired.id);
            }
            self.dirty = true;
        }
    }

    fn flush(&mut self, finished_errors: Vec<String>) -> Result<()> {
        if self.dirty {
            self.storage
                .save(&self.state)
                .context("Pinion could not save the download history or settings")?;
            self.dirty = false;
        }
        if let Some(aria) = self.aria.as_ref() {
            // aria2 includes errors in its session. Once history is durable, keep those
            // entries in Pinion only so a restart doesn't silently retry them.
            for id in finished_errors {
                aria.control("aria2.removeDownloadResult", &id)?;
                self.stopped_ids.remove(&id);
                self.session_dirty = true;
            }
            if self.session_dirty {
                aria.save_session()
                    .context("aria2 could not save unfinished downloads")?;
                self.session_dirty = false;
            }
        }
        Ok(())
    }

    fn add(&mut self, sources: Vec<Source>, directory: &Path) -> (usize, Vec<Rejection>) {
        let prepared = self.backend().and_then(|_| destination(directory));
        let mut accepted = 0;
        let mut rejected = Vec::new();
        for source in sources {
            let result = match &prepared {
                Ok(directory) => self.enqueue(Request {
                    source: source.clone(),
                    directory: directory.clone(),
                }),
                Err(error) => Err(anyhow::anyhow!("{error:#}")),
            };
            match result {
                Ok(_) => accepted += 1,
                Err(error) => rejected.push(Rejection {
                    source,
                    message: format!("{error:#}"),
                }),
            }
        }
        (accepted, rejected)
    }

    fn backend(&self) -> Result<&Aria> {
        if !matches!(self.connection, Connection::Ready(_)) {
            bail!("The aria2 backend is disconnected");
        }
        self.aria
            .as_ref()
            .context("The aria2 backend is disconnected")
    }

    fn enqueue(&mut self, mut request: Request) -> Result<String> {
        if let Source::Torrent(path) = &mut request.source {
            *path = std::path::absolute(&*path).context("Resolve the local torrent path")?;
        }
        let id = self.backend()?.add(&request)?;
        self.state.requests.insert(id.clone(), request);
        self.dirty = true;
        self.session_dirty = true;
        Ok(id)
    }

    fn control(&mut self, action: Action, id: &str) -> Result<String> {
        let row = self
            .live
            .iter()
            .chain(&self.state.history)
            .find(|row| row.id == id)
            .context("That download is no longer in the queue")?;
        let status = row.status;
        let message = match action {
            Action::Pause if matches!(status, Status::Active | Status::Waiting) => {
                self.backend()?.control("aria2.forcePause", id)?;
                "Download paused"
            }
            Action::Resume if status == Status::Paused => {
                self.backend()?.control("aria2.unpause", id)?;
                "Download resumed"
            }
            Action::Retry if status == Status::Error => {
                let request = self
                    .state
                    .requests
                    .get(id)
                    .cloned()
                    .context("The original download source is unavailable")?;
                self.enqueue(request)?;
                self.forget(id);
                "Download queued again"
            }
            Action::Remove => {
                if !status.is_finished() {
                    self.backend()?.control("aria2.forceRemove", id)?;
                }
                self.forget(id);
                "Download removed from the list"
            }
            _ => bail!(
                "That action is unavailable for a {} download",
                status.label().to_lowercase()
            ),
        };
        self.session_dirty = true;
        Ok(message.into())
    }

    fn forget(&mut self, id: &str) {
        if self.stopped_ids.remove(id)
            && let Some(aria) = self.aria.as_ref()
        {
            let _ = aria.control("aria2.removeDownloadResult", id);
        }
        self.hidden.insert(id.to_owned());
        self.live.retain(|row| row.id != id);
        self.state.history.retain(|row| row.id != id);
        self.state.requests.remove(id);
        self.dirty = true;
    }

    fn configure(&mut self, mut settings: Settings) -> Result<()> {
        if !(1..=16).contains(&settings.max_downloads) {
            bail!("The concurrent download limit must be between 1 and 16");
        }
        settings.download_dir = destination(&settings.download_dir)?;
        if settings.max_downloads != self.state.settings.max_downloads
            && let Some(aria) = self.aria.as_ref()
        {
            aria.set_concurrency(settings.max_downloads)?;
        }
        self.state.settings = settings;
        self.dirty = true;
        self.flush(Vec::new())
    }

    fn shutdown(&mut self) {
        if self.aria.is_some() {
            self.refresh();
            self.aria.take();
        }
    }
}
