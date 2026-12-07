use std::{
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    time::{Duration, Instant},
};

use eframe::egui::{
    self, Align, Align2, Context, FontId, Key, Layout, Modifiers, Rect, RichText, ScrollArea,
    Sense, Stroke, Ui, Vec2, WidgetInfo, WidgetType, pos2, vec2,
};

use crate::{
    appearance::{self, *},
    model::{Settings, Source, Status, Transfer, expand_path},
    updates::{self, Available, Kind as UpdateKind, Updater},
    worker::{Action, Command, Connection, Event, Snapshot, Worker},
};

#[derive(Clone, Copy, Default, PartialEq)]
enum Filter {
    #[default]
    All,
    InProgress,
    Complete,
    Failed,
}

impl Filter {
    fn label(self) -> &'static str {
        match self {
            Self::All => "All downloads",
            Self::InProgress => "In progress",
            Self::Complete => "Completed",
            Self::Failed => "Failed",
        }
    }

    fn matches(self, status: Status) -> bool {
        match self {
            Self::All => true,
            Self::InProgress => !status.is_finished(),
            Self::Complete => status == Status::Complete,
            Self::Failed => status == Status::Error,
        }
    }

    fn empty(self) -> &'static str {
        match self {
            Self::All => "No downloads yet",
            Self::InProgress => "No downloads in progress",
            Self::Complete => "No completed downloads",
            Self::Failed => "No failed downloads",
        }
    }
}

struct AddForm {
    links: String,
    files: Vec<Source>,
    directory: String,
    error: Option<String>,
    pending: bool,
    focus: bool,
}

struct SettingsForm {
    directory: String,
    concurrency: u8,
    error: Option<String>,
    pending: bool,
}

struct Notice {
    message: String,
    error: bool,
    until: Instant,
}

struct UpdatePanel {
    updater: Updater,
    available: Available,
    busy: Option<String>,
    error: Option<String>,
    checked: bool,
    restart_needed: bool,
    app_installed: bool,
}

impl UpdatePanel {
    fn new(context: &Context) -> std::io::Result<Self> {
        let mut panel = Self {
            updater: Updater::spawn(context.clone())?,
            available: Available::default(),
            busy: None,
            error: None,
            checked: false,
            restart_needed: false,
            app_installed: false,
        };
        if updates::enabled() {
            panel.check();
        }
        Ok(panel)
    }

    fn check(&mut self) {
        if self.busy.is_none() {
            self.error = None;
            if self.updater.check() {
                self.busy = Some("Checking GitHub for updates…".into());
            } else {
                self.error =
                    Some("The update worker stopped. Restart Pinion and try again.".into());
            }
        }
    }

    fn has_updates(&self) -> bool {
        (!self.app_installed && self.available.app.is_some()) || self.available.aria.is_some()
    }

    fn show(&mut self, ui: &mut Ui) -> bool {
        ui.separator();
        ui.horizontal(|ui| {
            ui.label(RichText::new("Updates").strong());
            ui.label(RichText::new(format!("Pinion {}", env!("CARGO_PKG_VERSION"))).color(MUTED));
        });
        if !updates::enabled() {
            ui.label(RichText::new("Updates are available in GitHub release builds.").color(MUTED));
            return false;
        }
        if let Some(busy) = &self.busy {
            ui.label(RichText::new(busy).color(AMBER));
        }
        if let Some(error) = &self.error {
            ui.label(RichText::new(error).color(RED));
        }
        if self.checked
            && !self.has_updates()
            && self.busy.is_none()
            && self.error.is_none()
            && !self.restart_needed
        {
            ui.label(RichText::new("You’re up to date.").color(MUTED));
        }
        for candidate in [&self.available.app, &self.available.aria]
            .into_iter()
            .flatten()
        {
            if candidate.kind == UpdateKind::Pinion && self.app_installed {
                continue;
            }
            let label = format!("Install {} {}", candidate.kind.label(), candidate.version);
            if ui
                .add_enabled(self.busy.is_none(), egui::Button::new(label))
                .clicked()
            {
                self.error = None;
                if self.updater.install(candidate.clone()) {
                    self.busy = Some(format!(
                        "Downloading {} {}…",
                        candidate.kind.label(),
                        candidate.version
                    ));
                } else {
                    self.error =
                        Some("The update worker stopped. Restart Pinion and try again.".into());
                }
            }
        }
        if ui
            .add_enabled(self.busy.is_none(), egui::Button::new("Check for updates"))
            .clicked()
        {
            self.check();
        }
        if self.restart_needed {
            ui.label(RichText::new("Restart Pinion to use the installed update.").color(GREEN));
            return ui.button("Restart Pinion").clicked();
        }
        false
    }
}

pub struct Pinion {
    worker: Worker,
    snapshot: Snapshot,
    filter: Filter,
    selected: Option<String>,
    search: String,
    add: Option<AddForm>,
    settings: Option<SettingsForm>,
    notice: Option<Notice>,
    updates: UpdatePanel,
    restart: Arc<AtomicBool>,
}

impl Pinion {
    pub fn new(context: &Context, restart: Arc<AtomicBool>) -> std::io::Result<Self> {
        appearance::apply(context);
        Ok(Self {
            worker: Worker::spawn(context.clone())?,
            snapshot: Snapshot::default(),
            filter: Filter::default(),
            selected: None,
            search: String::new(),
            add: None,
            settings: None,
            notice: None,
            updates: UpdatePanel::new(context)?,
            restart,
        })
    }

    fn ready(&self) -> bool {
        matches!(self.snapshot.connection, Connection::Ready(_))
    }

    fn notify(&mut self, message: impl Into<String>, error: bool) {
        let duration = if error { 10 } else { 4 };
        self.notice = Some(Notice {
            message: message.into(),
            error,
            until: Instant::now() + Duration::from_secs(duration),
        });
    }

    fn send(&mut self, command: Command) -> bool {
        if self.worker.send(command) {
            return true;
        }
        self.notify(
            "The download worker stopped. Restart Pinion to reconnect.",
            true,
        );
        false
    }

    fn events(&mut self, context: &Context) {
        let events: Vec<_> = self.worker.events().collect();
        for event in events {
            match event {
                Event::Snapshot(snapshot) => {
                    if let Some(selected) = &self.selected
                        && !snapshot.transfers.iter().any(|row| row.id == *selected)
                    {
                        self.selected = None;
                    }
                    self.snapshot = snapshot;
                }
                Event::Added { accepted, rejected } => {
                    if accepted > 0 {
                        let label = if accepted == 1 {
                            "download"
                        } else {
                            "downloads"
                        };
                        self.notify(format!("Added {accepted} {label}"), false);
                        self.filter = Filter::All;
                        self.search.clear();
                    }
                    if rejected.is_empty() {
                        self.add = None;
                    } else if let Some(form) = self.add.as_mut() {
                        form.pending = false;
                        form.links.clear();
                        form.error = Some(
                            rejected
                                .iter()
                                .take(3)
                                .map(|entry| format!("{}: {}", entry.source.label(), entry.message))
                                .collect::<Vec<_>>()
                                .join("\n"),
                        );
                        form.files = rejected.into_iter().map(|entry| entry.source).collect();
                    }
                }
                Event::Configured(Ok(())) => {
                    self.settings = None;
                    self.notify("Settings saved", false);
                }
                Event::Configured(Err(error)) => {
                    if let Some(form) = self.settings.as_mut() {
                        form.error = Some(error);
                        form.pending = false;
                    }
                }
                Event::ActionFinished(Ok(message)) if !message.is_empty() => {
                    self.notify(message, false)
                }
                Event::ActionFinished(Err(error)) => self.notify(error, true),
                Event::ActionFinished(Ok(_)) => {}
            }
        }
        let updates: Vec<_> = self.updates.updater.events().collect();
        for event in updates {
            match event {
                updates::Event::DownloadingAria(version) => {
                    self.updates.busy = Some(format!("Downloading aria2 {version}…"))
                }
                updates::Event::AriaReady => {
                    self.send(Command::ActivateAria);
                }
                updates::Event::Checked(result) => {
                    self.updates.busy = None;
                    match result {
                        Ok(available) => {
                            self.updates.checked = true;
                            self.updates.available = *available;
                            if self.snapshot.connection == Connection::NeedsAria {
                                self.send(Command::ActivateAria);
                            }
                        }
                        Err(error) => self.updates.error = Some(error),
                    }
                }
                updates::Event::Installed(kind, result) => {
                    self.updates.busy = None;
                    match result {
                        Ok(version) => {
                            self.updates.restart_needed = true;
                            match kind {
                                UpdateKind::Pinion => {
                                    self.updates.app_installed = true;
                                    self.updates.available.app = None;
                                }
                                UpdateKind::Aria => self.updates.available.aria = None,
                            }
                            self.notify(
                                format!(
                                    "{} {version} installed. Restart Pinion to use it.",
                                    kind.label()
                                ),
                                false,
                            );
                        }
                        Err(error) => self.updates.error = Some(error),
                    }
                }
            }
        }
        if let Some(notice) = &self.notice {
            let remaining = notice.until.saturating_duration_since(Instant::now());
            if remaining.is_zero() {
                self.notice = None;
            } else {
                context.request_repaint_after(remaining);
            }
        }
    }

    fn show_add(&mut self) {
        if self.add.is_none() {
            self.settings = None;
            self.add = Some(AddForm {
                links: String::new(),
                files: Vec::new(),
                directory: self.snapshot.settings.download_dir.display().to_string(),
                error: None,
                pending: false,
                focus: true,
            });
        }
    }

    fn show_settings(&mut self) {
        self.settings = Some(SettingsForm {
            directory: self.snapshot.settings.download_dir.display().to_string(),
            concurrency: self.snapshot.settings.max_downloads,
            error: None,
            pending: false,
        });
    }

    fn shortcuts(&mut self, context: &Context) {
        if self.add.is_none()
            && self.settings.is_none()
            && context.input_mut(|input| input.consume_key(Modifiers::COMMAND, Key::N))
        {
            self.show_add();
        }
        if self.settings.is_some() || self.add.as_ref().is_some_and(|form| form.pending) {
            return;
        }
        let files = context.input(|input| input.raw.dropped_files.clone());
        if files.is_empty() {
            return;
        }
        let torrents: Vec<_> = files
            .into_iter()
            .filter_map(|file| file.path)
            .filter_map(|path| Source::torrent(path).ok())
            .collect();
        if torrents.is_empty() {
            self.notify("Drop a local .torrent file to add it", true);
        } else {
            self.show_add();
            if let Some(form) = self.add.as_mut() {
                form.files.extend(torrents);
            }
        }
    }

    fn sidebar(&mut self, context: &Context) {
        egui::SidePanel::left("navigation")
            .exact_width(192.0)
            .resizable(false)
            .frame(panel(SIDEBAR, 14).stroke(Stroke::new(1.0_f32, BORDER)))
            .show(context, |ui| {
                ui.add_space(9.0);
                ui.horizontal(|ui| {
                    ui.add_space(4.0);
                    let (mark, _) = ui.allocate_exact_size(Vec2::splat(35.0), Sense::hover());
                    ui.painter().rect_filled(mark, 9, ACCENT);
                    Icon::Download.draw(ui.painter(), mark.center(), 22.0, BG);
                    ui.label(RichText::new("Pinion").size(23.0).strong());
                });
                ui.add_space(28.0);
                for (filter, icon) in [
                    (Filter::All, Icon::Layers),
                    (Filter::InProgress, Icon::Download),
                    (Filter::Complete, Icon::Check),
                    (Filter::Failed, Icon::Alert),
                ] {
                    if nav_item(ui, icon, filter.label(), self.filter == filter).clicked() {
                        self.filter = filter;
                        self.selected = None;
                    }
                }
                ui.with_layout(Layout::bottom_up(Align::Min), |ui| {
                    ui.add_space(5.0);
                    let (text, color) = match &self.snapshot.connection {
                        Connection::Ready(version) => (format!("aria2 {version}"), GREEN),
                        Connection::Connecting => ("Starting aria2".into(), AMBER),
                        Connection::NeedsAria => ("aria2 setup".into(), AMBER),
                        Connection::Unavailable(_) => ("aria2 offline".into(), RED),
                    };
                    ui.horizontal(|ui| {
                        ui.add_space(9.0);
                        let (dot, _) = ui.allocate_exact_size(Vec2::splat(8.0), Sense::hover());
                        ui.painter().circle_filled(dot.center(), 3.0, color);
                        ui.label(RichText::new(text).size(12.0).color(MUTED));
                    });
                    ui.add_space(7.0);
                    ui.separator();
                    if nav_item(ui, Icon::Settings, "Settings", self.settings.is_some()).clicked() {
                        self.show_settings();
                    }
                });
            });
    }

    fn main_area(&mut self, context: &Context) {
        egui::CentralPanel::default()
            .frame(panel(BG, 23))
            .show(context, |ui| {
                ui.horizontal(|ui| {
                    ui.label(RichText::new("Downloads").size(31.0).strong());
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        if ui
                            .add(primary("+  Add downloads"))
                            .on_hover_text(if cfg!(target_os = "macos") {
                                "Add downloads (Cmd+N)"
                            } else {
                                "Add downloads (Ctrl+N)"
                            })
                            .clicked()
                        {
                            self.show_add();
                        }
                    });
                });
                ui.add_space(10.0);
                self.banners(ui);
                self.summary(ui);
                ui.add_space(10.0);
                self.queue(ui);
            });
    }

    fn banners(&mut self, ui: &mut Ui) {
        match &self.snapshot.connection {
            Connection::Connecting => {
                ui.label(RichText::new("Starting the aria2 backend…").color(AMBER));
            }
            Connection::NeedsAria => {
                if let Some(busy) = &self.updates.busy {
                    ui.label(RichText::new(busy).color(AMBER));
                } else {
                    if let Some(error) = &self.updates.error {
                        ui.label(RichText::new(error).color(RED));
                    }
                    if ui.button("Retry aria2 setup").clicked() {
                        self.updates.check();
                    }
                }
            }
            Connection::Unavailable(reason) => {
                let retry = card()
                    .inner_margin(10)
                    .show(ui, |ui| {
                        let available = ui.available_width();
                        ui.horizontal(|ui| {
                            let retry = ui.button("Reconnect").clicked();
                            ui.add_sized(
                                [available - 116.0, 0.0],
                                egui::Label::new(RichText::new(reason).color(RED)).wrap(),
                            );
                            retry
                        })
                        .inner
                    })
                    .inner;
                if retry {
                    self.send(Command::Reconnect);
                }
                ui.add_space(4.0);
            }
            Connection::Ready(_) => {}
        }
        if let Some(warning) = &self.snapshot.warning {
            ui.label(RichText::new(warning).color(AMBER));
        }
        if self.updates.has_updates() || self.updates.restart_needed {
            let message = if self.updates.has_updates() {
                "Updates available"
            } else {
                "An update is ready to use"
            };
            ui.horizontal(|ui| {
                ui.label(RichText::new(message).color(ACCENT));
                if ui.button("Review updates").clicked() {
                    self.show_settings();
                }
            });
        }
        if let Some(notice) = &self.notice {
            ui.label(RichText::new(&notice.message).color(if notice.error { RED } else { GREEN }));
        }
    }

    fn summary(&self, ui: &mut Ui) {
        let mut active = 0;
        let mut waiting = 0;
        let mut speed: u64 = 0;
        for row in &self.snapshot.transfers {
            match row.status {
                Status::Active => {
                    active += 1;
                    speed = speed.saturating_add(row.speed);
                }
                Status::Waiting | Status::Paused => waiting += 1,
                _ => {}
            }
        }
        ui.columns(3, |tiles| {
            stat(&mut tiles[0], "Downloading", &active.to_string(), ACCENT);
            stat(
                &mut tiles[1],
                "Queued or paused",
                &waiting.to_string(),
                TEXT,
            );
            stat(&mut tiles[2], "Download speed", &rate(speed), GREEN);
        });
    }

    fn queue(&mut self, ui: &mut Ui) {
        let ready = self.ready();
        let width = ui.available_width() - 2.0;
        let height = ui.available_height().max(120.0) - 2.0;
        let mut chosen = None;
        let mut command = None;
        card().show(ui, |ui| {
            ui.set_min_size(vec2(width, height));
            ui.set_max_width(width);
            ui.add_space(6.0);
            ui.horizontal(|ui| {
                ui.add_space(16.0);
                ui.label(RichText::new(self.filter.label()).size(17.0).strong());
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    ui.add_space(13.0);
                    ui.add(
                        egui::TextEdit::singleline(&mut self.search)
                            .hint_text(RichText::new("Search downloads").color(MUTED))
                            .desired_width(156.0)
                            .margin(vec2(9.0, 6.0)),
                    );
                });
            });
            ui.add_space(4.0);

            let query = self.search.trim().to_lowercase();
            let rows: Vec<_> = self
                .snapshot
                .transfers
                .iter()
                .filter(|row| {
                    self.filter.matches(row.status)
                        && (query.is_empty() || row.name.to_lowercase().contains(&query))
                })
                .collect();
            if rows.is_empty() {
                let (available, _) = ui.allocate_exact_size(
                    vec2(width, ui.available_height().max(90.0)),
                    Sense::hover(),
                );
                let center = available.center();
                ui.painter()
                    .circle_filled(center - vec2(0.0, 21.0), 22.0, ACCENT_BG);
                Icon::Download.draw(ui.painter(), center - vec2(0.0, 21.0), 23.0, ACCENT);
                let message = if query.is_empty() {
                    self.filter.empty()
                } else {
                    "No matching downloads"
                };
                ui.painter().text(
                    center + vec2(0.0, 21.0),
                    Align2::CENTER_CENTER,
                    message,
                    FontId::proportional(17.0),
                    TEXT,
                );
                let helper = if !query.is_empty() {
                    Some("Try a different search.")
                } else if self.filter == Filter::All {
                    Some("Paste a link or drop a .torrent file.")
                } else {
                    None
                };
                if let Some(helper) = helper {
                    ui.painter().text(
                        center + vec2(0.0, 47.0),
                        Align2::CENTER_CENTER,
                        helper,
                        FontId::proportional(13.0),
                        MUTED,
                    );
                }
                return;
            }

            let (header, _) = ui.allocate_exact_size(vec2(width, 31.0), Sense::hover());
            let (status_x, transfer_x) = columns(header);
            ui.painter().rect_filled(header, 0, FIELD);
            for (x, label) in [
                (header.left() + 16.0, "Name"),
                (status_x + 8.0, "Status"),
                (transfer_x, "Transfer"),
            ] {
                ui.painter().text(
                    pos2(x, header.center().y),
                    Align2::LEFT_CENTER,
                    label,
                    FontId::proportional(12.0),
                    MUTED,
                );
            }
            ui.spacing_mut().item_spacing.y = 0.0;
            ScrollArea::vertical()
                .id_salt(("queue", self.filter.label()))
                .auto_shrink([false, false])
                .show_rows(ui, 62.0, rows.len(), |ui, range| {
                    for row in &rows[range] {
                        let selected = self.selected.as_deref() == Some(&row.id);
                        ui.push_id(&row.id, |ui| {
                            let response = transfer_row(ui, width, row, selected);
                            if response.clicked() {
                                chosen = Some(row.id.clone());
                            }
                            response.context_menu(|ui| {
                                if let Some(action) = transfer_actions(ui, row, ready) {
                                    command = Some(action);
                                    ui.close();
                                }
                            });
                        });
                    }
                });
        });
        if let Some(id) = chosen {
            self.selected = Some(id);
        }
        if let Some(command) = command {
            self.send(command);
        }
    }

    fn add_dialog(&mut self, context: &Context) {
        let ready = self.ready();
        let Some(form) = self.add.as_mut() else {
            return;
        };
        let mut cancel = false;
        let mut command = None;
        let response = modal("add-downloads").show(context, |ui| {
            ui.set_width(474.0);
            ui.label(RichText::new("Add downloads").size(23.0).strong());
            ui.label(RichText::new("Paste one link per line, enter a local .torrent path, or drop torrent files here.").color(MUTED));
            ui.add_space(5.0);
            ui.add_enabled_ui(!form.pending, |ui| {
                ui.label("Links or torrent paths");
                let editor = ui.add(egui::TextEdit::multiline(&mut form.links)
                    .hint_text(RichText::new("https://example.com/file.zip").color(MUTED))
                    .margin(vec2(8.0, 7.0)).desired_rows(5).desired_width(f32::INFINITY));
                if std::mem::take(&mut form.focus) { editor.request_focus(); }
                if !form.files.is_empty() {
                    let mut remove = None;
                    ScrollArea::vertical().max_height(90.0).show(ui, |ui| {
                        for (index, source) in form.files.iter().enumerate() {
                            ui.horizontal(|ui| {
                                if icon_button(ui, Icon::Close, "Remove from this batch").clicked() { remove = Some(index); }
                                ui.add(egui::Label::new(source.label()).truncate());
                            });
                        }
                    });
                    if let Some(index) = remove { form.files.remove(index); }
                }
                ui.label("Save to");
                ui.add(egui::TextEdit::singleline(&mut form.directory).margin(vec2(8.0, 7.0)).desired_width(f32::INFINITY));
            });
            if let Some(error) = &form.error { ui.label(RichText::new(error).color(RED)); }
            if !ready { ui.label(RichText::new("Downloads are available once aria2 is ready.").color(AMBER)); }
            ui.add_space(8.0);
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                let label = if form.pending { "Adding…" } else { "Add to queue" };
                let has_sources = !form.links.trim().is_empty() || !form.files.is_empty();
                if ui.add_enabled(ready && has_sources && !form.pending, primary(label)).clicked() {
                    match form.sources() {
                        Ok(sources) if !form.directory.trim().is_empty() => {
                            form.error = None;
                            form.pending = true;
                            command = Some(Command::Add(sources, expand_path(&form.directory)));
                        }
                        Ok(_) => form.error = Some("Choose a download folder.".into()),
                        Err(error) => form.error = Some(error),
                    }
                }
                cancel = ui.add_enabled(!form.pending, egui::Button::new("Cancel")).clicked();
            });
        });
        if !form.pending && (cancel || response.should_close()) {
            self.add = None;
        }
        if let Some(command) = command
            && !self.send(command)
            && let Some(form) = self.add.as_mut()
        {
            form.pending = false;
        }
    }

    fn settings_dialog(&mut self, context: &Context) {
        let Some(form) = self.settings.as_mut() else {
            return;
        };
        let mut cancel = false;
        let mut command = None;
        let mut restart = false;
        let response = modal("settings").show(context, |ui| {
            ui.set_width(400.0);
            ui.label(RichText::new("Settings").size(23.0).strong());
            ui.add_space(7.0);
            ui.add_enabled_ui(!form.pending, |ui| {
                ui.label("Default download folder");
                ui.add(
                    egui::TextEdit::singleline(&mut form.directory)
                        .margin(vec2(8.0, 7.0))
                        .desired_width(f32::INFINITY),
                );
                ui.add_space(6.0);
                ui.horizontal(|ui| {
                    ui.label("Simultaneous downloads");
                    ui.add(egui::DragValue::new(&mut form.concurrency).range(1..=16));
                });
            });
            if let Some(error) = &form.error {
                ui.label(RichText::new(error).color(RED));
            }
            ui.add_space(6.0);
            restart = self.updates.show(ui);
            ui.add_space(12.0);
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                let label = if form.pending {
                    "Saving…"
                } else {
                    "Save settings"
                };
                if ui
                    .add_enabled(
                        !form.pending && !form.directory.trim().is_empty(),
                        primary(label),
                    )
                    .clicked()
                {
                    form.pending = true;
                    form.error = None;
                    command = Some(Command::Configure(Settings {
                        download_dir: expand_path(&form.directory),
                        max_downloads: form.concurrency,
                    }));
                }
                cancel = ui
                    .add_enabled(!form.pending, egui::Button::new("Cancel"))
                    .clicked();
            });
        });
        if !form.pending && (cancel || response.should_close()) {
            self.settings = None;
        }
        if restart {
            self.restart.store(true, Ordering::Relaxed);
            context.send_viewport_cmd(egui::ViewportCommand::Close);
        }
        if let Some(command) = command
            && !self.send(command)
            && let Some(form) = self.settings.as_mut()
        {
            form.pending = false;
        }
    }
}

impl eframe::App for Pinion {
    fn update(&mut self, context: &Context, _frame: &mut eframe::Frame) {
        self.events(context);
        self.shortcuts(context);
        self.sidebar(context);

        let selected = self
            .selected
            .as_ref()
            .and_then(|id| self.snapshot.transfers.iter().find(|row| &row.id == id));
        let compact = context.content_rect().width() < 980.0;
        let mut show_queue = true;
        if let Some(row) = selected {
            let ready = self.ready();
            let (closed, command) = if compact {
                show_queue = false;
                egui::CentralPanel::default()
                    .frame(panel(BG, 24))
                    .show(context, |ui| details(ui, row, ready))
                    .inner
            } else {
                egui::SidePanel::right("details")
                    .exact_width(276.0)
                    .resizable(false)
                    .frame(panel(SIDEBAR, 18).stroke(Stroke::new(1.0_f32, BORDER)))
                    .show(context, |ui| details(ui, row, ready))
                    .inner
            };
            if closed {
                self.selected = None;
            }
            if let Some(command) = command {
                self.send(command);
            }
        }
        if show_queue {
            self.main_area(context);
        } else if let Some(notice) = &self.notice {
            egui::Area::new(egui::Id::new("details-notice"))
                .anchor(Align2::RIGHT_BOTTOM, vec2(-16.0, -16.0))
                .show(context, |ui| {
                    card().inner_margin(10).show(ui, |ui| {
                        ui.set_max_width(320.0);
                        ui.label(RichText::new(&notice.message).color(if notice.error {
                            RED
                        } else {
                            GREEN
                        }));
                    });
                });
        }
        self.add_dialog(context);
        self.settings_dialog(context);
    }
}

impl AddForm {
    fn sources(&self) -> Result<Vec<Source>, String> {
        let mut sources = self.files.clone();
        for (index, line) in self.links.lines().enumerate() {
            let line = line.trim();
            if !line.is_empty() {
                sources.push(
                    Source::parse(line).map_err(|error| format!("Line {}: {error}", index + 1))?,
                );
            }
        }
        Ok(sources)
    }
}

fn modal(name: &'static str) -> egui::Modal {
    egui::Modal::new(egui::Id::new(name)).frame(card().inner_margin(23))
}

fn stat(ui: &mut Ui, label: &str, value: &str, color: egui::Color32) {
    let width = ui.available_width() - 28.0;
    card().inner_margin(13).show(ui, |ui| {
        ui.set_min_width(width);
        ui.label(RichText::new(label).size(12.0).color(MUTED));
        ui.label(RichText::new(value).size(20.0).strong().color(color));
    });
}

fn columns(rect: Rect) -> (f32, f32) {
    let transfer_width = if rect.width() >= 520.0 { 155.0 } else { 114.0 };
    let transfer_x = rect.right() - transfer_width;
    (transfer_x - 112.0, transfer_x)
}

fn transfer_row(ui: &mut Ui, width: f32, row: &Transfer, selected: bool) -> egui::Response {
    let (rect, response) = ui.allocate_exact_size(vec2(width, 62.0), Sense::click());
    response.widget_info(|| {
        WidgetInfo::selected(
            WidgetType::SelectableLabel,
            true,
            selected,
            format!("{}, {}", row.name, row.status.label()),
        )
    });
    let painter = ui.painter();
    if selected || response.hovered() {
        painter.rect_filled(
            rect.shrink(1.0),
            4,
            if selected { ACCENT_BG } else { SIDEBAR },
        );
    }
    let (status_x, transfer_x) = columns(rect);
    let color = status_color(row.status);
    let center = rect.center().y;
    let icon_rect = Rect::from_center_size(pos2(rect.left() + 32.0, center), Vec2::splat(30.0));
    painter.rect_filled(icon_rect, 7, FIELD);
    Icon::File.draw(painter, icon_rect.center(), 19.0, color);
    let name = pos2(rect.left() + 57.0, rect.top() + 13.0);
    let label = |text, y, color, size| {
        let mut job = egui::text::LayoutJob::simple(
            text,
            FontId::proportional(size),
            color,
            (status_x - name.x - 12.0).max(5.0),
        );
        job.wrap.max_rows = 1;
        job.wrap.break_anywhere = true;
        painter.galley(pos2(name.x, y), painter.layout_job(job), color);
    };
    label(row.name.clone(), name.y, TEXT, 14.0);
    label(
        row.directory.display().to_string(),
        rect.top() + 32.0,
        MUTED,
        11.0,
    );
    let painter = ui.painter();
    painter.circle_filled(pos2(status_x + 12.0, center), 3.0, color);
    painter.text(
        pos2(status_x + 21.0, center),
        Align2::LEFT_CENTER,
        row.status.label(),
        FontId::proportional(12.0),
        color,
    );
    let info = if row.status == Status::Active && row.speed > 0 {
        rate(row.speed)
    } else if row.total == 0 {
        "—".to_owned()
    } else {
        size(row.total)
    };
    painter.text(
        pos2(transfer_x, center - 7.0),
        Align2::LEFT_CENTER,
        info,
        FontId::proportional(12.0),
        TEXT,
    );
    progress(
        painter,
        Rect::from_min_max(
            pos2(transfer_x, center + 6.0),
            pos2(rect.right() - 19.0, center + 11.0),
        ),
        row.fraction(),
        color,
    );
    painter.hline(
        rect.left() + 12.0..=rect.right() - 12.0,
        rect.bottom(),
        Stroke::new(1.0_f32, BORDER),
    );
    row_focus(ui, rect, &response);
    response.on_hover_cursor(egui::CursorIcon::PointingHand)
}

fn details(ui: &mut Ui, row: &Transfer, ready: bool) -> (bool, Option<Command>) {
    let mut closed = false;
    let mut action = None;
    ui.horizontal(|ui| {
        ui.label(RichText::new("Download details").size(17.0).strong());
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            closed = icon_button(ui, Icon::Close, "Close details").clicked();
        });
    });
    ui.separator();
    ScrollArea::vertical()
        .auto_shrink([false, false])
        .show(ui, |ui| {
            ui.label(RichText::new(&row.name).size(20.0).strong());
            let color = status_color(row.status);
            ui.label(RichText::new(row.status.label()).color(color));
            let (bar, _) = ui.allocate_exact_size(vec2(ui.available_width(), 6.0), Sense::hover());
            progress(ui.painter(), bar, row.fraction(), color);
            let transferred = if row.total > 0 {
                format!(
                    "{} of {} · {:.0}%",
                    size(row.completed),
                    size(row.total),
                    row.fraction() * 100.0
                )
            } else {
                format!("{} transferred", size(row.completed))
            };
            ui.label(RichText::new(transferred).size(12.0).color(MUTED));
            if row.status == Status::Active {
                let eta = row
                    .eta()
                    .map(|seconds| format!(" · {} left", remaining(seconds)))
                    .unwrap_or_default();
                ui.label(RichText::new(format!("{}{eta}", rate(row.speed))).color(MUTED));
            }
            if let Some(error) = &row.error {
                ui.label(RichText::new(error).color(RED));
            }
            ui.separator();
            ui.horizontal_wrapped(|ui| {
                action = transfer_actions(ui, row, ready);
            });
            if !row.directory.as_os_str().is_empty() {
                ui.add_space(9.0);
                ui.label(RichText::new("Save location").strong());
                ui.add(
                    egui::Label::new(
                        RichText::new(row.directory.display().to_string()).color(MUTED),
                    )
                    .selectable(true)
                    .wrap(),
                );
            }
            if !row.files.is_empty() {
                ui.add_space(7.0);
                ui.label(RichText::new(format!("Files ({})", row.files.len())).strong());
                for file in row.files.iter().take(100) {
                    let relative = file.strip_prefix(&row.directory).unwrap_or(file);
                    ui.add(
                        egui::Label::new(RichText::new(relative.to_string_lossy()).color(MUTED))
                            .wrap(),
                    );
                }
                if row.files.len() > 100 {
                    ui.label(
                        RichText::new(format!("{} more files", row.files.len() - 100)).color(MUTED),
                    );
                }
            }
        });
    (closed, action)
}

fn transfer_actions(ui: &mut Ui, row: &Transfer, ready: bool) -> Option<Command> {
    let action = match row.status {
        Status::Active | Status::Waiting => Some(("Pause", Action::Pause)),
        Status::Paused => Some(("Resume", Action::Resume)),
        Status::Error if row.retryable => Some(("Retry", Action::Retry)),
        _ => None,
    };
    if let Some((label, action)) = action
        && ui.add_enabled(ready, egui::Button::new(label)).clicked()
    {
        return Some(Command::Control(action, row.id.clone()));
    }
    if row.status == Status::Complete && row.files.len() == 1 && ui.button("Open file").clicked() {
        let path = row.directory.join(&row.files[0]);
        return Some(Command::Open(path));
    }
    if !row.directory.as_os_str().is_empty() && ui.button("Open folder").clicked() {
        return Some(Command::Open(row.directory.clone()));
    }
    if ui
        .add_enabled(
            ready || row.status.is_finished(),
            egui::Button::new("Remove"),
        )
        .on_hover_text("Remove this entry and keep its files")
        .clicked()
    {
        return Some(Command::Control(Action::Remove, row.id.clone()));
    }
    None
}

fn size(bytes: u64) -> String {
    if bytes < 1024 {
        return format!("{bytes} B");
    }
    let mut scaled = bytes as f64;
    for unit in ["KiB", "MiB", "GiB", "TiB"] {
        scaled /= 1024.0;
        if scaled < 1024.0 || unit == "TiB" {
            return format!("{scaled:.1} {unit}");
        }
    }
    unreachable!()
}

fn rate(bytes_per_second: u64) -> String {
    format!("{}/s", size(bytes_per_second))
}

fn remaining(seconds: u64) -> String {
    match seconds {
        0..60 => format!("{seconds}s"),
        60..3600 => format!("{}m {}s", seconds / 60, seconds % 60),
        _ => format!("{}h {}m", seconds / 3600, seconds / 60 % 60),
    }
}
