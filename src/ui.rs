use eframe::egui::{
    self, Align, Color32, CornerRadius, FontId, Frame, Layout, Margin, RichText, Stroke, Vec2,
};
use mcrslauncher::{
    engine::{self, Output},
    github::{self, Catalog},
    model::{
        Account, BuildProfile, Channel, ModKind, ModSearchHit, ModSource, Paths, Receipt, Settings,
        Snapshot, UpdateCheckInterval,
    },
    profiles::{ProfileCommand, ProfileEvent, ProfileWorker, SkinFile, SkinModel},
    progress::{TransferProgress, format_duration},
    updater::{self, LauncherRelease, UpdateOutcome},
    worker::{Action, BackgroundTask, BackgroundUpdater, Event, Worker, WorkerLifetime},
};
use std::{
    collections::{HashMap, VecDeque},
    time::{Duration, Instant, SystemTime},
};

const BG: Color32 = Color32::from_rgb(17, 19, 20);
const PANEL: Color32 = Color32::from_rgb(22, 25, 27);
const CARD: Color32 = Color32::from_rgb(27, 31, 33);
const LINE: Color32 = Color32::from_rgb(42, 48, 51);
const TEXT: Color32 = Color32::from_rgb(238, 241, 238);
const MUTED: Color32 = Color32::from_rgb(143, 156, 150);
const ACCENT: Color32 = Color32::from_rgb(238, 166, 111);
const GREEN: Color32 = Color32::from_rgb(152, 201, 150);

#[derive(Clone, Copy, PartialEq)]
enum Page {
    Play,
    Mods,
    Updates,
    Settings,
}

impl Page {
    const ALL: [Self; 4] = [Self::Play, Self::Mods, Self::Updates, Self::Settings];

    fn label(self) -> &'static str {
        match self {
            Self::Play => "Play",
            Self::Mods => "Mods",
            Self::Updates => "Updates",
            Self::Settings => "Settings",
        }
    }
}

enum Confirm {
    UpdateMods,
    Remove(String),
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum ModsTab {
    Installed,
    Browse,
    GitHub,
}

#[derive(Clone, PartialEq)]
enum AccountChoice {
    Guest,
    Offline(String),
    Microsoft(String),
}

struct SkinEditor {
    account: Account,
    model: SkinModel,
    skin: Option<SkinFile>,
    preview: Option<egui::TextureHandle>,
    choosing: bool,
    uploading: bool,
}

pub struct Launcher {
    worker: Worker,
    updater: BackgroundUpdater,
    profiles: ProfileWorker,
    heads: HashMap<String, egui::TextureHandle>,
    skin_editor: Option<SkinEditor>,
    paths: Paths,
    settings: Settings,
    snapshot: Snapshot,
    receipt: Receipt,
    catalog: Option<Catalog>,
    catalog_channel: Channel,
    update_unavailable: Option<String>,
    launcher_release: Option<LauncherRelease>,
    launcher_update: Option<UpdateOutcome>,
    page: Page,
    busy: bool,
    stage: String,
    progress: Option<TransferProgress>,
    job_started: Option<Instant>,
    last_activity: String,
    bg_jobs: usize,
    bg_stage: String,
    bg_progress: Option<TransferProgress>,
    bg_started: Option<Instant>,
    error: Option<String>,
    notice: String,
    login: Option<(String, String)>,
    mods_tab: ModsTab,
    mod_search_query: String,
    mod_search_source: ModSource,
    mod_search_kind: ModKind,
    mod_search_all: bool,
    mod_search_results: Vec<ModSearchHit>,
    mod_search_loaded: bool,
    mod_url: String,
    horizon_repo_input: String,
    trust_mod: bool,
    confirm: Option<Confirm>,
    logs: VecDeque<String>,
    show_logs: bool,
    pending_check: bool,
    checked_at: Option<SystemTime>,
    last_check: Instant,
    last_launcher_check: Option<Instant>,
    playing: bool,
    new_offline_account: bool,
    offline_account_name: String,
    offline_account_error: Option<String>,
    pending_account: Option<String>,
}

impl Launcher {
    pub fn new(
        cc: &eframe::CreationContext<'_>,
        initial_page: &str,
        lifetime: WorkerLifetime,
    ) -> Self {
        configure(&cc.egui_ctx);
        let paths = Paths::discover().unwrap_or_else(|_| Paths {
            root: std::env::temp_dir().join("mcrslauncher"),
        });
        let (settings, error) = match paths.load_settings() {
            Ok(settings) => (settings, None),
            Err(error) => (
                Settings::default(),
                Some(format!("Settings could not be loaded: {error:#}")),
            ),
        };
        let pending_check = settings.auto_check && !settings.offline_mode;
        let horizon_repo_input = settings.horizon_repository.clone();
        let worker = Worker::new(paths.clone(), cc.egui_ctx.clone(), &lifetime);
        let updater =
            BackgroundUpdater::new(paths.clone(), cc.egui_ctx.clone(), worker.playing_flag());
        let mut app = Self {
            worker,
            updater,
            profiles: ProfileWorker::new(paths.clone(), cc.egui_ctx.clone()),
            heads: HashMap::new(),
            skin_editor: None,
            paths,
            catalog_channel: settings.channel,
            update_unavailable: None,
            launcher_release: None,
            launcher_update: None,
            settings,
            snapshot: Snapshot::default(),
            receipt: Receipt::default(),
            catalog: None,
            page: match initial_page {
                "mods" => Page::Mods,
                "updates" => Page::Updates,
                "settings" => Page::Settings,
                _ => Page::Play,
            },
            busy: false,
            stage: String::new(),
            progress: None,
            job_started: None,
            last_activity: String::new(),
            bg_jobs: 0,
            bg_stage: String::new(),
            bg_progress: None,
            bg_started: None,
            error: None,
            notice: String::new(),
            login: None,
            mods_tab: ModsTab::Installed,
            mod_search_query: String::new(),
            mod_search_source: ModSource::Horizon,
            mod_search_kind: ModKind::Mod,
            mod_search_all: false,
            mod_search_results: Vec::new(),
            mod_search_loaded: false,
            mod_url: String::new(),
            horizon_repo_input,
            trust_mod: false,
            confirm: None,
            logs: VecDeque::with_capacity(500),
            show_logs: false,
            pending_check,
            checked_at: None,
            last_check: Instant::now(),
            last_launcher_check: None,
            playing: false,
            new_offline_account: false,
            offline_account_name: String::new(),
            offline_account_error: None,
            pending_account: None,
        };
        app.start(Action::Refresh);
        app.error = error;
        app
    }

    fn resolved_horizon_repository(&self) -> String {
        self.settings
            .resolved_horizon_repository()
            .unwrap_or_else(|_| github::DEFAULT_REPOSITORY.into())
    }

    fn start(&mut self, action: Action) {
        if self.busy {
            return;
        }
        let label = action.label().to_string();
        if matches!(action, Action::CheckLauncherUpdate) {
            self.last_launcher_check = Some(Instant::now());
            self.launcher_release = None;
        }
        if matches!(
            action,
            Action::Setup
                | Action::RepairEngine
                | Action::InstallGame
                | Action::InstallLauncherUpdate(_)
        ) {
            self.updater.cancel();
        }
        let mut settings = self.settings.clone();
        // Setup is an explicit download request, including for a locally selected
        // offline profile. Keep the saved offline-play preference unchanged.
        if matches!(action, Action::Setup) {
            settings.offline_mode = false;
        }
        match self.worker.start(action, settings) {
            Ok(()) => {
                self.busy = true;
                self.stage = label;
                self.progress = None;
                self.job_started = Some(Instant::now());
                self.last_activity.clear();
                self.error = None;
                self.notice.clear();
            }
            Err(error) => self.error = Some(error.to_string()),
        }
    }

    fn start_background(&mut self, task: BackgroundTask) {
        if self.updater.start(task, self.settings.clone()) {
            self.bg_jobs += 1;
            if self.bg_started.is_none() {
                self.bg_started = Some(Instant::now());
            }
        }
    }

    fn receive(&mut self, ctx: &egui::Context) {
        // Bound work per frame even if a compiler floods the output pipe.
        for index in 0..128 {
            let Ok(event) = self.worker.events.try_recv() else {
                break;
            };
            match event {
                Event::Output(Output::Log(line)) => {
                    self.last_activity = line.trim().to_string();
                    if self.logs.len() == 500 {
                        self.logs.pop_front();
                    }
                    self.logs.push_back(line);
                }
                Event::Output(Output::Stage(stage)) => {
                    self.stage = stage;
                    self.progress = None;
                    self.last_activity.clear();
                }
                Event::Output(Output::Progress(progress)) => self.progress = Some(progress),
                Event::Output(Output::Login { url, code }) => {
                    if let Err(error) = open::that(&url) {
                        self.error = Some(format!("Open the sign-in link below: {error}"));
                    }
                    self.login = Some((url, code));
                }
                Event::Output(Output::Playing) => {
                    self.playing = true;
                    if self.settings.minimize_on_play {
                        ctx.send_viewport_cmd(egui::ViewportCommand::Minimized(true));
                    }
                }
                Event::Snapshot(snapshot) => {
                    if self.pending_account.as_ref().is_some_and(|uuid| {
                        snapshot
                            .accounts
                            .iter()
                            .any(|account| account.selected && &account.uuid == uuid)
                    }) {
                        self.pending_account = None;
                        let mut settings = self.settings.clone();
                        settings.offline_mode = false;
                        self.save_account_settings(settings);
                    }
                    let mut accounts = snapshot.accounts.clone();
                    accounts.sort_by_key(|account| !account.selected);
                    let _ = self
                        .profiles
                        .send(ProfileCommand::Load(accounts, self.settings.offline_mode));
                    self.snapshot = snapshot;
                }
                Event::Catalog(catalog) => {
                    self.update_unavailable = None;
                    self.catalog = Some(*catalog);
                    self.catalog_channel = self.settings.channel;
                    self.checked_at = Some(SystemTime::now());
                    self.last_check = Instant::now();
                }
                Event::UpdateUnavailable(message) => self.update_unavailable = Some(message),
                Event::LauncherRelease(release) => self.launcher_release = Some(release),
                Event::LauncherUpdated(outcome) => self.launcher_update = Some(outcome),
                Event::ModSearchResults(hits) => {
                    self.mod_search_results = hits;
                    self.mod_search_loaded = true;
                }
                Event::Receipt(receipt) => self.receipt = receipt,
                Event::Done(result) => {
                    self.busy = false;
                    self.login = None;
                    self.progress = None;
                    self.job_started = None;
                    if self.playing {
                        ctx.send_viewport_cmd(egui::ViewportCommand::Minimized(false));
                        self.playing = false;
                    }
                    match result {
                        Ok(message) => self.notice = message,
                        Err(error) => {
                            self.pending_account = None;
                            if self.logs.len() >= 500 {
                                self.logs.pop_front();
                            }
                            self.logs.push_back(error.clone());
                            self.error = Some(error);
                        }
                    }
                }
            }
            if index == 127 {
                ctx.request_repaint();
            }
        }
        for _ in 0..16 {
            let Ok(event) = self.profiles.events.try_recv() else {
                break;
            };
            match event {
                ProfileEvent::Head { uuid, rgba } => {
                    let image = egui::ColorImage::from_rgba_unmultiplied([8, 8], &rgba);
                    self.heads.insert(
                        uuid.clone(),
                        ctx.load_texture(
                            format!("profile-{uuid}"),
                            image,
                            egui::TextureOptions::NEAREST,
                        ),
                    );
                }
                ProfileEvent::Chosen { uuid, skin } => {
                    if let Some(editor) = &mut self.skin_editor
                        && editor.account.uuid == uuid
                    {
                        editor.choosing = false;
                        if let Some(skin) = skin {
                            editor.preview = Some(ctx.load_texture(
                                "skin-preview",
                                egui::ColorImage::from_rgba_unmultiplied([8, 8], &skin.head),
                                egui::TextureOptions::NEAREST,
                            ));
                            editor.skin = Some(skin);
                        }
                    }
                }
                ProfileEvent::Uploaded { uuid } => {
                    if self
                        .skin_editor
                        .as_ref()
                        .is_some_and(|e| e.account.uuid == uuid)
                    {
                        self.skin_editor = None;
                    }
                    self.notice = "Minecraft skin updated. New game sessions will use it.".into();
                    if !self.busy {
                        self.start(Action::Refresh);
                    }
                }
                ProfileEvent::Failed { message } => {
                    if let Some(editor) = &mut self.skin_editor {
                        editor.choosing = false;
                        editor.uploading = false;
                    }
                    self.error = Some(message);
                }
            }
        }
        for index in 0..64 {
            let Ok(event) = self.updater.events.try_recv() else {
                break;
            };
            match event {
                Event::Output(Output::Log(line)) => {
                    if self.logs.len() == 500 {
                        self.logs.pop_front();
                    }
                    self.logs.push_back(line);
                }
                Event::Output(Output::Stage(stage)) => {
                    self.bg_stage = stage;
                    self.bg_progress = None;
                }
                Event::Output(Output::Progress(progress)) => {
                    self.bg_progress = Some(progress);
                }
                Event::Snapshot(snapshot) => {
                    let mut accounts = snapshot.accounts.clone();
                    accounts.sort_by_key(|account| !account.selected);
                    let _ = self
                        .profiles
                        .send(ProfileCommand::Load(accounts, self.settings.offline_mode));
                    self.snapshot = snapshot;
                }
                Event::Catalog(catalog) => {
                    self.update_unavailable = None;
                    self.catalog = Some(*catalog);
                    self.catalog_channel = self.settings.channel;
                    self.checked_at = Some(SystemTime::now());
                    self.last_check = Instant::now();
                }
                Event::UpdateUnavailable(message) => self.update_unavailable = Some(message),
                Event::LauncherRelease(release) => self.launcher_release = Some(release),
                Event::LauncherUpdated(outcome) => self.launcher_update = Some(outcome),
                Event::Receipt(receipt) => self.receipt = receipt,
                Event::Done(result) => {
                    self.bg_jobs = self.bg_jobs.saturating_sub(1);
                    if self.bg_jobs == 0 {
                        self.bg_stage.clear();
                        self.bg_progress = None;
                        self.bg_started = None;
                    }
                    match result {
                        Ok(message) if !message.is_empty() => self.notice = message,
                        Ok(_) => {}
                        Err(error) => {
                            if self.logs.len() >= 500 {
                                self.logs.pop_front();
                            }
                            self.logs.push_back(format!("Background update: {error}"));
                        }
                    }
                }
                _ => {}
            }
            if index == 63 {
                ctx.request_repaint();
            }
        }
        if (!self.busy || self.playing)
            && self.bg_jobs == 0
            && !self.settings.offline_mode
            && self.settings.auto_check
            && (self.pending_check
                || self
                    .settings
                    .automatic_update_interval()
                    .is_some_and(|interval| self.last_check.elapsed() >= interval))
        {
            self.pending_check = false;
            self.last_check = Instant::now();
            self.start_background(BackgroundTask::CheckHorizon {
                auto_install: self.settings.update_before_play,
            });
        }
        if self.settings.auto_update_launcher
            && !updater::is_flatpak()
            && !self.settings.offline_mode
            && self.launcher_update.is_none()
        {
            let remaining = self
                .last_launcher_check
                .map(|last| Duration::from_secs(3600).saturating_sub(last.elapsed()))
                .unwrap_or_default();
            if (!self.busy || self.playing) && self.bg_jobs == 0 && remaining.is_zero() {
                self.last_launcher_check = Some(Instant::now());
                self.start_background(BackgroundTask::CheckLauncher);
            }
            ctx.request_repaint_after(remaining.max(Duration::from_secs(1)));
        }
        if let Some(interval) = self.settings.automatic_update_interval() {
            ctx.request_repaint_after(
                interval
                    .saturating_sub(self.last_check.elapsed())
                    .max(Duration::from_secs(1)),
            );
        }
    }

    fn save(&mut self) {
        if let Err(error) = self.paths.save_settings(&self.settings) {
            self.error = Some(format!("Could not save settings: {error:#}"));
        }
    }

    fn open(&mut self, target: impl AsRef<std::ffi::OsStr>) {
        if let Err(error) = open::that(target) {
            self.error = Some(format!("Could not open: {error}"));
        }
    }

    fn engine_ready(&self) -> bool {
        !self.receipt.executable_sha256.is_empty()
    }

    fn has_update(&self) -> bool {
        self.catalog.as_ref().is_some_and(|c| {
            c.game_version().ok().as_deref() != Some(self.receipt.game_tag.as_str())
                || engine::game_fingerprint(c) != self.receipt.game_digest
                || c.engine.tag_name != self.receipt.tag
                || c.engine_asset.digest.as_deref() != Some(self.receipt.digest.as_str())
        })
    }

    fn has_launcher_update(&self) -> bool {
        self.launcher_update.is_some()
            || self.launcher_release.as_ref().is_some_and(|release| {
                release
                    .newer_than(env!("CARGO_PKG_VERSION"))
                    .unwrap_or(false)
            })
    }

    fn sidebar(&mut self, ctx: &egui::Context) {
        let updates_dot = self.has_update() || self.has_launcher_update();
        if ctx.content_rect().width() < 760. {
            egui::TopBottomPanel::top("compact_navigation")
                .show_separator_line(true)
                .frame(
                    Frame::new()
                        .fill(PANEL)
                        .inner_margin(Margin::symmetric(12, 8)),
                )
                .show(ctx, |ui| {
                    ui.spacing_mut().item_spacing.x = 6.;
                    ui.horizontal_wrapped(|ui| {
                        let (rect, _) =
                            ui.allocate_exact_size(egui::vec2(20., 22.), egui::Sense::hover());
                        cube(
                            ui.painter(),
                            rect.center() - egui::vec2(0., 3.5),
                            8.,
                            ACCENT,
                        );
                        ui.label(RichText::new("MCRS").size(15.).strong());
                        ui.add_space(6.);
                        for page in Page::ALL {
                            let mut label = page.label().to_string();
                            if page == Page::Updates && updates_dot {
                                label.push_str(" •");
                            }
                            if ui.selectable_label(self.page == page, label).clicked() {
                                self.page = page;
                            }
                        }
                    });
                });
            return;
        }
        egui::SidePanel::left("navigation")
            .exact_width(168.)
            .resizable(false)
            .show_separator_line(true)
            .frame(
                Frame::new()
                    .fill(PANEL)
                    .inner_margin(Margin::symmetric(12, 18)),
            )
            .show(ctx, |ui| {
                ui.horizontal(|ui| {
                    ui.add_space(4.);
                    let (r, _) = ui.allocate_exact_size(Vec2::splat(22.), egui::Sense::hover());
                    cube(ui.painter(), r.center() - egui::vec2(0., 3.5), 9.5, ACCENT);
                    ui.label(RichText::new("MCRS").size(18.).strong().color(TEXT));
                });
                ui.add_space(18.);
                for page in Page::ALL {
                    let dot_indicator = page == Page::Updates && updates_dot;
                    if navigation_item(ui, page, self.page == page, dot_indicator).clicked() {
                        self.page = page;
                    }
                    ui.add_space(2.);
                }
                if ui.available_height() >= 48. {
                    ui.with_layout(Layout::bottom_up(Align::LEFT), |ui| {
                        ui.horizontal(|ui| {
                            ui.add_space(6.);
                            ui.label(
                                RichText::new(concat!("v", env!("CARGO_PKG_VERSION")))
                                    .size(11.)
                                    .color(MUTED),
                            );
                            ui.label(RichText::new("·").size(11.).color(LINE));
                            if ui
                                .link(RichText::new("GitHub ↗").size(11.).color(MUTED))
                                .clicked()
                            {
                                self.open(github::repository_url(
                                    &self.resolved_horizon_repository(),
                                ));
                            }
                        });
                    });
                }
            });
    }

    fn footer(&mut self, ctx: &egui::Context) {
        let fg_working = self.busy && !self.playing;
        let bg_working = self.bg_jobs > 0;
        let show_bar = fg_working || (!self.busy && bg_working && self.bg_progress.is_some());
        egui::TopBottomPanel::bottom("status")
            .exact_height(if show_bar { 78. } else { 36. })
            .show_separator_line(true)
            .frame(
                Frame::new()
                    .fill(PANEL)
                    .inner_margin(Margin::symmetric(14, 7)),
            )
            .show(ctx, |ui| {
                ui.horizontal(|ui| {
                    dot(
                        ui,
                        if self.busy || bg_working {
                            ACCENT
                        } else {
                            GREEN
                        },
                    );
                    let status_text: String = if self.playing && bg_working {
                        let bg = if self.bg_stage.is_empty() {
                            "Updating in background…"
                        } else {
                            self.bg_stage.as_str()
                        };
                        format!("Horizon is running · {bg}")
                    } else if self.busy {
                        self.stage.clone()
                    } else if bg_working {
                        if self.bg_stage.is_empty() {
                            "Checking for updates…".into()
                        } else {
                            self.bg_stage.clone()
                        }
                    } else if !self.notice.is_empty() {
                        self.notice.clone()
                    } else {
                        "Ready".into()
                    };
                    let show_cancel = self.busy || bg_working;
                    let controls_width = if show_cancel { 150. } else { 78. };
                    let text_width = (ui.available_width() - controls_width).max(40.);
                    ui.allocate_ui_with_layout(
                        egui::vec2(text_width, 18.),
                        Layout::left_to_right(Align::Center),
                        |ui| {
                            ui.set_max_width(text_width);
                            ui.add(
                                egui::Label::new(
                                    RichText::new(&status_text).size(11.).color(MUTED),
                                )
                                .truncate(),
                            );
                        },
                    );
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        if ui
                            .small_button(if self.show_logs { "Hide logs" } else { "Logs" })
                            .clicked()
                        {
                            self.show_logs = !self.show_logs;
                        }
                        if self.busy {
                            if ui
                                .small_button(if self.playing { "Stop" } else { "Cancel" })
                                .clicked()
                            {
                                self.worker.cancel();
                            }
                        } else if bg_working && ui.small_button("Cancel").clicked() {
                            self.updater.cancel();
                        }
                    });
                });
                if show_bar {
                    let active_progress = if fg_working {
                        self.progress.as_ref()
                    } else {
                        self.bg_progress.as_ref()
                    };
                    let active_started = if fg_working {
                        self.job_started
                    } else {
                        self.bg_started
                    };
                    ui.add_space(4.);
                    if let Some(progress) = active_progress {
                        ui.add(
                            egui::ProgressBar::new(progress.fraction())
                                .fill(ACCENT)
                                .desired_height(8.),
                        );
                    } else {
                        let (rect, _) = ui.allocate_exact_size(
                            egui::vec2(ui.available_width().max(20.), 6.),
                            egui::Sense::hover(),
                        );
                        ui.painter().rect_filled(rect, 3., LINE);
                        let elapsed = active_started
                            .map(|t| t.elapsed().as_secs_f32())
                            .unwrap_or_default();
                        let width = rect.width() * 0.22;
                        let x = rect.left()
                            + (rect.width() - width) * (elapsed * 1.5).sin().mul_add(0.5, 0.5);
                        ui.painter().rect_filled(
                            egui::Rect::from_min_size(
                                egui::pos2(x, rect.top()),
                                egui::vec2(width, rect.height()),
                            ),
                            3.,
                            ACCENT,
                        );
                        if ui.is_rect_visible(rect)
                            && !ctx.input(|i| i.viewport().minimized.unwrap_or(false))
                        {
                            ctx.request_repaint_after(Duration::from_secs_f64(1. / 60.));
                        }
                    }
                    let elapsed =
                        format_duration(active_started.map(|t| t.elapsed()).unwrap_or_default());
                    let detail = active_progress
                        .map(TransferProgress::description)
                        .unwrap_or_else(|| {
                            if fg_working && !self.last_activity.is_empty() {
                                self.last_activity.clone()
                            } else {
                                "Working…".into()
                            }
                        });
                    ui.add(
                        egui::Label::new(
                            RichText::new(format!("{detail} · {elapsed}"))
                                .size(11.)
                                .color(MUTED),
                        )
                        .truncate(),
                    );
                    ctx.request_repaint_after(Duration::from_secs(1));
                }
            });
    }

    fn play(&mut self, ui: &mut egui::Ui) {
        let show_update_pill = self.has_update() || self.has_launcher_update();
        let mut go_updates = false;
        header_row(ui, "Play", show_update_pill, 320., |ui| {
            if ui
                .add(
                    egui::Button::new(RichText::new("Update available →").size(11.).color(ACCENT))
                        .fill(ACCENT.gamma_multiply(0.12))
                        .stroke(Stroke::new(1_f32, ACCENT.gamma_multiply(0.35)))
                        .corner_radius(6),
                )
                .clicked()
            {
                go_updates = true;
            }
        });
        if go_updates {
            self.page = Page::Updates;
        }
        ui.add_space(14.);
        two_column(
            self,
            ui,
            680.,
            14.,
            0.55,
            |app, ui, w| app.game_card(ui, w),
            |app, ui, w| app.account_card(ui, w),
        );
    }

    fn game_card(&mut self, ui: &mut egui::Ui, width: f32) {
        boxed_card(ui, width, |ui| {
            ui.horizontal_wrapped(|ui| {
                ui.label(RichText::new("Horizon").size(18.).strong());
                badge(ui, self.settings.channel.label(), ACCENT);
                if self.snapshot.native_build {
                    badge(ui, "MODDED", GREEN);
                }
            });
            ui.add_space(10.);
            let version = self
                .snapshot
                .selected_version
                .as_deref()
                .unwrap_or("Not installed");
            update_detail(ui, "Build", version);
            let (state_text, state_color) =
                if !self.engine_ready() || !self.snapshot.resources_ready {
                    ("Setup required", ACCENT)
                } else if self.receipt.mods_dirty {
                    ("Mods need rebuild", ACCENT)
                } else if self.settings.offline_mode || !self.snapshot.owner {
                    ("Offline ready", GREEN)
                } else if self.has_update() {
                    ("Update available", ACCENT)
                } else {
                    ("Ready", GREEN)
                };
            update_detail_colored(ui, "Status", state_text, state_color);
            ui.add_space(14.);
            self.play_button(ui);
            ui.add_space(10.);
            ui.horizontal_wrapped(|ui| {
                if ui
                    .link(RichText::new("Game folder ↗").size(12.).color(MUTED))
                    .clicked()
                {
                    self.open(self.game_folder());
                }
                ui.label(RichText::new("·").size(12.).color(LINE));
                let total_mods = self.snapshot.total_mods();
                let mods_label = if total_mods == 0 {
                    "Mods".to_string()
                } else {
                    format!("Mods ({total_mods})")
                };
                if ui
                    .link(RichText::new(mods_label).size(12.).color(MUTED))
                    .clicked()
                {
                    self.page = Page::Mods;
                }
                if self.has_update()
                    && !self.settings.offline_mode
                    && self.update_unavailable.is_none()
                {
                    ui.label(RichText::new("·").size(12.).color(LINE));
                    if ui
                        .add_enabled(
                            !self.busy,
                            egui::Link::new(
                                RichText::new("Install update").size(12.).color(ACCENT),
                            ),
                        )
                        .clicked()
                    {
                        self.start(Action::InstallGame);
                    }
                }
            });
        });
    }

    fn play_button(&mut self, ui: &mut egui::Ui) {
        let ready =
            self.engine_ready() && self.snapshot.resources_ready && !self.receipt.mods_dirty;
        let (label, action) = if !self.engine_ready() || !self.snapshot.resources_ready {
            ("Download & set up Horizon", Action::Setup)
        } else if self.receipt.mods_dirty {
            ("Build & play", Action::Play)
        } else if self.settings.offline_mode || !self.snapshot.owner {
            ("Play offline", Action::PlayNow)
        } else {
            ("Play Horizon", Action::PlayNow)
        };
        if primary(ui, label, !self.busy).clicked() {
            let launch_bg_update = ready
                && !self.settings.offline_mode
                && self.settings.update_before_play
                && self.bg_jobs == 0;
            self.start(action);
            if launch_bg_update {
                self.start_background(BackgroundTask::CheckHorizon { auto_install: true });
            }
        }
    }

    fn save_account_settings(&mut self, settings: Settings) -> bool {
        match self.paths.save_settings(&settings) {
            Ok(()) => {
                self.settings = settings;
                self.pending_check = false;
                true
            }
            Err(error) => {
                self.error = Some(format!("Could not save accounts: {error:#}"));
                false
            }
        }
    }

    fn choose_account(&mut self, choice: AccountChoice) {
        if self.busy {
            return;
        }
        let mut settings = self.settings.clone();
        match choice {
            AccountChoice::Guest | AccountChoice::Offline(_) => {
                let name = match &choice {
                    AccountChoice::Offline(name) => Some(name.as_str()),
                    _ => None,
                };
                match settings.select_offline_account(name) {
                    Ok(()) => {
                        self.save_account_settings(settings);
                    }
                    Err(error) => self.error = Some(error.to_string()),
                }
            }
            AccountChoice::Microsoft(uuid) => {
                let selected = self
                    .snapshot
                    .accounts
                    .iter()
                    .find(|account| account.selected)
                    .or(self.snapshot.accounts.first());
                if selected.is_some_and(|account| account.uuid == uuid) {
                    settings.offline_mode = false;
                    self.save_account_settings(settings);
                } else {
                    self.start(Action::SelectAccount(uuid.clone()));
                    if self.busy {
                        self.pending_account = Some(uuid);
                    }
                }
            }
        }
    }

    fn account_menu(&mut self, ui: &mut egui::Ui, id: &str) {
        let active = if self.settings.offline_mode || !self.snapshot.owner {
            self.settings
                .selected_offline_account
                .clone()
                .map(AccountChoice::Offline)
                .unwrap_or(AccountChoice::Guest)
        } else {
            self.snapshot
                .accounts
                .iter()
                .find(|account| account.selected)
                .or(self.snapshot.accounts.first())
                .map(|account| AccountChoice::Microsoft(account.uuid.clone()))
                .unwrap_or(AccountChoice::Guest)
        };
        let label = match &active {
            AccountChoice::Guest => "Guest · no account".into(),
            AccountChoice::Offline(name) => format!("{name} · offline"),
            AccountChoice::Microsoft(uuid) => self
                .snapshot
                .accounts
                .iter()
                .find(|account| &account.uuid == uuid)
                .map(|account| format!("{} · Microsoft", account.name))
                .unwrap_or_default(),
        };
        let mut choice = None;
        let combo_w = ui.available_width().max(120.);
        ui.add_enabled_ui(!self.busy, |ui| {
            egui::ComboBox::from_id_salt(id)
                .selected_text(label)
                .width(combo_w)
                .show_ui(ui, |ui| {
                    if ui
                        .selectable_label(active == AccountChoice::Guest, "Guest · no account")
                        .clicked()
                    {
                        choice = Some(AccountChoice::Guest);
                    }
                    for name in &self.settings.offline_accounts {
                        let account = AccountChoice::Offline(name.clone());
                        if ui
                            .selectable_label(active == account, format!("{name} · offline"))
                            .clicked()
                        {
                            choice = Some(account);
                        }
                    }
                    if !self.snapshot.accounts.is_empty() {
                        ui.separator();
                    }
                    for account in &self.snapshot.accounts {
                        let item = AccountChoice::Microsoft(account.uuid.clone());
                        if ui
                            .selectable_label(
                                active == item,
                                format!("{} · Microsoft", account.name),
                            )
                            .clicked()
                        {
                            choice = Some(item);
                        }
                    }
                });
            ui.horizontal_wrapped(|ui| {
                if ui.button("+ Offline").clicked() {
                    self.new_offline_account = true;
                    self.offline_account_error = None;
                }
                if ui.button("Sign in").clicked() {
                    let mut settings = self.settings.clone();
                    settings.offline_mode = false;
                    if self.save_account_settings(settings) {
                        self.start(Action::SignIn);
                    }
                }
            });
        });
        if let Some(choice) = choice {
            self.choose_account(choice);
        }
    }

    fn account_card(&mut self, ui: &mut egui::Ui, width: f32) {
        boxed_card(ui, width, |ui| {
            ui.horizontal(|ui| {
                ui.label(RichText::new("Account").size(15.).strong());
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    if ui
                        .add_enabled(
                            !self.busy,
                            egui::Checkbox::new(&mut self.settings.offline_mode, "Offline"),
                        )
                        .on_hover_text("Play locally without sign-in or update checks.")
                        .changed()
                    {
                        self.pending_check = false;
                        self.save();
                    }
                });
            });
            ui.add_space(8.);
            if self.settings.offline_mode || !self.snapshot.owner {
                let name = self
                    .settings
                    .selected_offline_account
                    .as_deref()
                    .unwrap_or("Guest");
                let role = if self.settings.selected_offline_account.is_some() {
                    "Offline"
                } else {
                    "Guest"
                };
                ui.horizontal(|ui| {
                    let (rect, _) = ui.allocate_exact_size(Vec2::splat(34.), egui::Sense::hover());
                    ui.painter()
                        .rect_filled(rect, 7., Color32::from_rgb(38, 48, 42));
                    cube(ui.painter(), rect.center() - egui::vec2(0., 4.), 9.5, GREEN);
                    ui.vertical(|ui| {
                        ui.add(egui::Label::new(RichText::new(name).size(15.).strong()).truncate());
                        ui.label(RichText::new(role).size(11.).color(MUTED));
                    });
                });
            } else if let Some(account) = self
                .snapshot
                .accounts
                .iter()
                .find(|a| a.selected)
                .or(self.snapshot.accounts.first())
                .cloned()
            {
                ui.horizontal(|ui| {
                    self.profile_avatar(ui, &account, 36.);
                    let name_w = (ui.available_width() - 62.).max(60.);
                    ui.allocate_ui_with_layout(
                        egui::vec2(name_w, 36.),
                        Layout::top_down(Align::LEFT),
                        |ui| {
                            ui.set_max_width(name_w);
                            ui.add(
                                egui::Label::new(RichText::new(&account.name).size(15.).strong())
                                    .truncate(),
                            );
                            ui.label(RichText::new("Microsoft").size(11.).color(GREEN));
                        },
                    );
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        if ui
                            .add_enabled(!self.settings.offline_mode, egui::Button::new("Skin"))
                            .clicked()
                        {
                            self.edit_skin(account);
                        }
                    });
                });
            }
            ui.add_space(10.);
            self.account_menu(ui, "play_account");
        });
    }

    fn trigger_mod_search(&mut self) {
        if self.busy || self.settings.offline_mode || !self.engine_ready() {
            return;
        }
        let kind = if self.mod_search_source == ModSource::Modrinth
            && self.mod_search_kind == ModKind::Shader
        {
            self.mod_search_kind = ModKind::Mod;
            ModKind::Mod
        } else {
            self.mod_search_kind
        };
        self.start(Action::SearchMods {
            query: self.mod_search_query.clone(),
            source: self.mod_search_source,
            kind,
            include_all: self.mod_search_all,
        });
    }

    fn mods(&mut self, ui: &mut egui::Ui) {
        let total_mods = self.snapshot.total_mods();
        let installed_label = if total_mods == 0 {
            "Installed".to_string()
        } else {
            format!("Installed ({total_mods})")
        };
        let mut next_tab = self.mods_tab;
        let tabs = [
            (ModsTab::Installed, installed_label.as_str()),
            (ModsTab::Browse, "Browse"),
            (ModsTab::GitHub, "GitHub"),
        ];
        header_row(ui, "Mods", true, 420., |ui| {
            let rtl = ui.layout().main_dir() == egui::Direction::RightToLeft;
            let iter: Vec<_> = if rtl {
                tabs.into_iter().rev().collect()
            } else {
                tabs.into_iter().collect()
            };
            for (tab, label) in iter {
                let selected = self.mods_tab == tab;
                let button = if selected {
                    egui::Button::new(RichText::new(label).size(12.).strong().color(ACCENT))
                        .fill(ACCENT.gamma_multiply(0.14))
                        .stroke(Stroke::new(1_f32, ACCENT.gamma_multiply(0.35)))
                } else {
                    egui::Button::new(RichText::new(label).size(12.).color(MUTED))
                        .fill(Color32::TRANSPARENT)
                        .stroke(Stroke::new(1_f32, LINE))
                };
                if ui.add(button.corner_radius(6)).clicked() {
                    next_tab = tab;
                }
            }
        });
        if next_tab != self.mods_tab {
            self.mods_tab = next_tab;
        }
        if self.mods_tab == ModsTab::Browse
            && !self.mod_search_loaded
            && !self.busy
            && !self.settings.offline_mode
            && self.engine_ready()
        {
            self.mod_search_loaded = true;
            self.trigger_mod_search();
        }
        ui.add_space(12.);
        if self.receipt.mods_dirty {
            ui.label(
                RichText::new("Pending native mod changes need a build before playing.")
                    .size(12.)
                    .color(ACCENT),
            );
            ui.add_space(8.);
        }
        match self.mods_tab {
            ModsTab::Installed => self.mods_installed(ui),
            ModsTab::Browse => self.mods_browse(ui),
            ModsTab::GitHub => self.mods_github(ui),
        }
    }

    fn mods_installed(&mut self, ui: &mut egui::Ui) {
        let has_browser = !self.snapshot.browser_mods.is_empty();
        let has_native = !self.snapshot.mods.is_empty();
        if has_browser || has_native {
            ui.horizontal_wrapped(|ui| {
                if has_browser {
                    if ui
                        .add_enabled(
                            !self.busy && !self.settings.offline_mode,
                            egui::Button::new("Check updates"),
                        )
                        .clicked()
                    {
                        self.show_logs = true;
                        self.start(Action::CheckBrowserModUpdates);
                    }
                    if ui
                        .add_enabled(
                            !self.busy && !self.settings.offline_mode,
                            egui::Button::new("Update mods"),
                        )
                        .clicked()
                    {
                        self.start(Action::UpdateBrowserMods);
                    }
                }
                if has_native {
                    if ui
                        .add_enabled(!self.busy, egui::Button::new("Rebuild native"))
                        .clicked()
                    {
                        self.start(Action::BuildMods);
                    }
                    if ui
                        .add_enabled(
                            !self.busy && !self.settings.offline_mode,
                            egui::Button::new("Update native"),
                        )
                        .clicked()
                    {
                        self.confirm = Some(Confirm::UpdateMods);
                    }
                }
            });
            ui.add_space(10.);
        }
        if !has_browser && !has_native {
            full_card(ui, |ui| {
                ui.horizontal_wrapped(|ui| {
                    ui.label(
                        RichText::new("No mods installed yet.")
                            .size(13.)
                            .color(MUTED),
                    );
                    if ui
                        .add_enabled(
                            !self.busy && !self.settings.offline_mode && self.engine_ready(),
                            egui::Button::new(
                                RichText::new("Browse mods →").size(12.).strong().color(BG),
                            )
                            .fill(ACCENT)
                            .corner_radius(6),
                        )
                        .clicked()
                    {
                        self.mods_tab = ModsTab::Browse;
                    }
                });
            });
            return;
        }
        for item in self.snapshot.browser_mods.clone() {
            full_card(ui, |ui| {
                ui.horizontal_wrapped(|ui| {
                    ui.label(RichText::new(&item.title).size(14.).strong());
                    let kind_label = match item.kind.as_str() {
                        "shader" => "SHADER",
                        "resource" => "RESOURCE",
                        "modpack" => "MODPACK",
                        _ => "MOD",
                    };
                    badge(ui, kind_label, ACCENT);
                    if item.dependency {
                        badge(ui, "DEP", MUTED);
                    }
                });
                ui.label(
                    RichText::new(format!("{} · {}", item.version, item.source))
                        .size(11.)
                        .color(MUTED),
                );
                ui.add_space(6.);
                ui.horizontal_wrapped(|ui| {
                    let toggle_label = if item.enabled { "Enabled" } else { "Disabled" };
                    let toggle_btn = if item.enabled {
                        egui::Button::new(RichText::new(toggle_label).size(12.).color(GREEN))
                            .fill(GREEN.gamma_multiply(0.14))
                            .stroke(Stroke::new(1_f32, GREEN.gamma_multiply(0.35)))
                    } else {
                        egui::Button::new(RichText::new(toggle_label).size(12.).color(MUTED))
                    };
                    if ui.add_enabled(!self.busy, toggle_btn).clicked() {
                        self.start(Action::ToggleBrowserMod {
                            project: item.project.clone(),
                            kind: item.kind.clone(),
                            file: item.file.clone(),
                            enable: !item.enabled,
                        });
                    }
                    if ui
                        .add_enabled(!self.busy, egui::Button::new("Remove"))
                        .clicked()
                    {
                        self.start(Action::RemoveBrowserMod(item.project.clone()));
                    }
                    if !item.page.is_empty()
                        && ui
                            .link(RichText::new("Page ↗").size(12.).color(MUTED))
                            .clicked()
                    {
                        self.open(&item.page);
                    }
                });
            });
            ui.add_space(8.);
        }
        for item in self.snapshot.mods.clone() {
            full_card(ui, |ui| {
                ui.horizontal_wrapped(|ui| {
                    ui.label(RichText::new(&item.id).size(14.).strong());
                    badge(ui, "NATIVE", GREEN);
                });
                ui.label(
                    RichText::new(format!("{} · {}", item.repository, item.version))
                        .size(11.)
                        .color(MUTED),
                );
                ui.add_space(6.);
                ui.horizontal_wrapped(|ui| {
                    if ui
                        .add_enabled(!self.busy, egui::Button::new("Remove"))
                        .clicked()
                    {
                        self.confirm = Some(Confirm::Remove(item.id.clone()));
                    }
                    if ui
                        .link(RichText::new("Source ↗").size(12.).color(MUTED))
                        .clicked()
                    {
                        self.open(&item.source_url);
                    }
                });
            });
            ui.add_space(8.);
        }
    }

    fn mods_browse(&mut self, ui: &mut egui::Ui) {
        if !self.engine_ready() {
            full_card(ui, |ui| {
                ui.label(
                    RichText::new("Set up Horizon on the Play page before browsing mods.")
                        .size(12.)
                        .color(MUTED),
                );
            });
            return;
        }
        if self.settings.offline_mode {
            full_card(ui, |ui| {
                ui.label(
                    RichText::new("Turn off Offline mode to browse and install mods.")
                        .size(12.)
                        .color(MUTED),
                );
            });
            return;
        }
        let mut should_search = false;
        full_card(ui, |ui| {
            let before = (
                self.mod_search_source,
                self.mod_search_kind,
                self.mod_search_all,
            );
            ui.horizontal_wrapped(|ui| {
                egui::ComboBox::from_id_salt("mod_source")
                    .width(96.)
                    .selected_text(self.mod_search_source.label())
                    .show_ui(ui, |ui| {
                        ui.selectable_value(
                            &mut self.mod_search_source,
                            ModSource::Horizon,
                            ModSource::Horizon.label(),
                        );
                        ui.selectable_value(
                            &mut self.mod_search_source,
                            ModSource::Modrinth,
                            ModSource::Modrinth.label(),
                        );
                    });
                if self.mod_search_source == ModSource::Modrinth
                    && self.mod_search_kind == ModKind::Shader
                {
                    self.mod_search_kind = ModKind::Mod;
                }
                egui::ComboBox::from_id_salt("mod_kind")
                    .width(126.)
                    .selected_text(self.mod_search_kind.label())
                    .show_ui(ui, |ui| {
                        ui.selectable_value(
                            &mut self.mod_search_kind,
                            ModKind::Mod,
                            ModKind::Mod.label(),
                        );
                        if self.mod_search_source == ModSource::Horizon {
                            ui.selectable_value(
                                &mut self.mod_search_kind,
                                ModKind::Shader,
                                ModKind::Shader.label(),
                            );
                        }
                        ui.selectable_value(
                            &mut self.mod_search_kind,
                            ModKind::Resource,
                            ModKind::Resource.label(),
                        );
                    });
                if self.mod_search_source == ModSource::Modrinth {
                    ui.checkbox(&mut self.mod_search_all, "All versions")
                        .on_hover_text("Include mods built for other Minecraft versions.");
                }
            });
            if before
                != (
                    self.mod_search_source,
                    self.mod_search_kind,
                    self.mod_search_all,
                )
            {
                should_search = true;
            }
            ui.add_space(6.);
            let input_w = (ui.available_width() - 82.).max(120.);
            ui.horizontal_wrapped(|ui| {
                let response = ui.add_enabled(
                    !self.busy,
                    egui::TextEdit::singleline(&mut self.mod_search_query)
                        .hint_text("Search mods, shaders, resource packs…")
                        .desired_width(input_w)
                        .margin(egui::vec2(10., 7.)),
                );
                if response.lost_focus()
                    && ui.ctx().input(|i| i.key_pressed(egui::Key::Enter))
                    && !self.busy
                {
                    should_search = true;
                }
                if ui
                    .add_enabled(
                        !self.busy,
                        egui::Button::new(RichText::new("Search").strong().color(BG))
                            .fill(ACCENT)
                            .corner_radius(6),
                    )
                    .clicked()
                {
                    should_search = true;
                }
            });
        });
        if should_search {
            self.trigger_mod_search();
        }
        ui.add_space(10.);
        if self.mod_search_results.is_empty() {
            ui.label(
                RichText::new(if self.busy {
                    "Searching…"
                } else {
                    "No results. Try another query or switch between Horizon and Modrinth."
                })
                .size(12.)
                .color(MUTED),
            );
            return;
        }
        for hit in self.mod_search_results.clone() {
            let installed = self.snapshot.browser_mods.iter().any(|m| {
                m.project.eq_ignore_ascii_case(&hit.id)
                    || (!hit.slug.is_empty() && m.slug.eq_ignore_ascii_case(&hit.slug))
            });
            full_card(ui, |ui| {
                ui.horizontal_wrapped(|ui| {
                    ui.label(RichText::new(&hit.title).size(14.).strong());
                    if !hit.support.is_empty() {
                        let color = match hit.support.as_str() {
                            "Works" => GREEN,
                            "Partly" => ACCENT,
                            _ => MUTED,
                        };
                        let resp = badge(ui, &hit.support, color);
                        if let Some(reason) = &hit.reason {
                            resp.on_hover_text(reason);
                        }
                    }
                    if installed {
                        badge(ui, "INSTALLED", GREEN);
                    }
                });
                let meta = if hit.author.is_empty() {
                    format!("{} downloads", format_downloads(hit.downloads))
                } else {
                    format!(
                        "by {} · {} downloads",
                        hit.author,
                        format_downloads(hit.downloads)
                    )
                };
                ui.label(RichText::new(meta).size(11.).color(MUTED));
                if !hit.summary.trim().is_empty() {
                    ui.add_space(4.);
                    ui.label(
                        RichText::new(hit.summary.trim())
                            .size(12.)
                            .color(TEXT.gamma_multiply(0.85)),
                    );
                }
                ui.add_space(8.);
                ui.horizontal_wrapped(|ui| {
                    if !installed {
                        let project = if !hit.slug.is_empty() {
                            hit.slug.clone()
                        } else {
                            hit.id.clone()
                        };
                        let compatible = hit.support != "Doesn't run";
                        if update_action(ui, "Install", !self.busy && compatible, true).clicked() {
                            self.start(Action::InstallBrowserMod {
                                project,
                                title: hit.title.clone(),
                                source: hit.source,
                                include_all: self.mod_search_all,
                            });
                        }
                    }
                    if !hit.page.is_empty()
                        && ui
                            .link(RichText::new("Page ↗").size(12.).color(MUTED))
                            .clicked()
                    {
                        self.open(&hit.page);
                    }
                });
            });
            ui.add_space(8.);
        }
    }

    fn mods_github(&mut self, ui: &mut egui::Ui) {
        full_card(ui, |ui| {
            ui.label(
                RichText::new("Import native Rust mod from GitHub")
                    .size(14.)
                    .strong(),
            );
            ui.add_space(8.);
            ui.add(
                egui::TextEdit::singleline(&mut self.mod_url)
                    .hint_text("https://github.com/owner/horizon-mod")
                    .desired_width(f32::INFINITY)
                    .margin(egui::vec2(10., 8.)),
            );
            let valid = github::validate_mod_url(&self.mod_url);
            if !self.mod_url.trim().is_empty()
                && let Err(error) = &valid
            {
                ui.add_space(4.);
                ui.label(RichText::new(error.to_string()).size(11.).color(ACCENT));
            }
            ui.add_space(8.);
            ui.horizontal_wrapped(|ui| {
                ui.checkbox(&mut self.trust_mod, "Trust native code");
                if ui
                    .add_enabled(
                        !self.busy && self.trust_mod && valid.is_ok(),
                        egui::Button::new(RichText::new("Import & build").strong().color(BG))
                            .fill(ACCENT)
                            .corner_radius(6),
                    )
                    .clicked()
                {
                    self.trust_mod = false;
                    self.start(Action::ImportMod(self.mod_url.trim().to_string()));
                }
            });
        });
        if !self.snapshot.mods.is_empty() {
            ui.add_space(10.);
            ui.horizontal_wrapped(|ui| {
                if ui
                    .add_enabled(!self.busy, egui::Button::new("Rebuild"))
                    .clicked()
                {
                    self.start(Action::BuildMods);
                }
                if ui
                    .add_enabled(
                        !self.busy && !self.settings.offline_mode,
                        egui::Button::new("Check updates"),
                    )
                    .clicked()
                {
                    self.show_logs = true;
                    self.start(Action::CheckModUpdates);
                }
                if ui
                    .add_enabled(
                        !self.busy && !self.settings.offline_mode,
                        egui::Button::new("Update & build"),
                    )
                    .clicked()
                {
                    self.confirm = Some(Confirm::UpdateMods);
                }
            });
        }
    }

    fn updates(&mut self, ui: &mut egui::Ui) {
        let schedule = if self.settings.offline_mode {
            "Offline".to_string()
        } else if self.settings.auto_check {
            self.settings.update_check_interval.label().to_string()
        } else {
            "Manual".to_string()
        };
        let mut go_settings = false;
        header_row(ui, "Updates", true, 420., |ui| {
            let rtl = ui.layout().main_dir() == egui::Direction::RightToLeft;
            if rtl {
                if ui
                    .link(RichText::new("Settings").size(12.).color(MUTED))
                    .clicked()
                {
                    go_settings = true;
                }
                ui.label(RichText::new("·").size(12.).color(LINE));
                ui.label(RichText::new(&schedule).size(12.).color(MUTED));
            } else {
                ui.label(RichText::new(&schedule).size(12.).color(MUTED));
                ui.label(RichText::new("·").size(12.).color(LINE));
                if ui
                    .link(RichText::new("Settings").size(12.).color(MUTED))
                    .clicked()
                {
                    go_settings = true;
                }
            }
        });
        if go_settings {
            self.page = Page::Settings;
        }
        ui.add_space(14.);
        two_column(
            self,
            ui,
            700.,
            14.,
            0.5,
            |app, ui, w| app.horizon_updates(ui, w),
            |app, ui, w| app.launcher_updates(ui, w),
        );
        let game_notes = self
            .catalog
            .as_ref()
            .filter(|_| self.catalog_channel == self.settings.channel)
            .map(|catalog| catalog.game.body.clone())
            .unwrap_or_default();
        let launcher_notes = self
            .launcher_release
            .as_ref()
            .map(|release| release.notes.clone())
            .unwrap_or_default();
        if !game_notes.trim().is_empty() || !launcher_notes.trim().is_empty() {
            ui.add_space(12.);
            full_card(ui, |ui| {
                if !game_notes.trim().is_empty() {
                    ui.collapsing("Horizon release notes", |ui| {
                        release_notes(ui, "horizon_release_notes", &game_notes);
                        if let Some(catalog) = &self.catalog {
                            let url = format!(
                                "{}/releases/tag/{}",
                                github::repository_url(&catalog.repository),
                                catalog.game.tag_name
                            );
                            if ui.link("Read on GitHub ↗").clicked() {
                                self.open(url);
                            }
                        }
                    });
                }
                if !launcher_notes.trim().is_empty() {
                    ui.collapsing("Launcher release notes", |ui| {
                        release_notes(ui, "launcher_release_notes", &launcher_notes);
                    });
                }
            });
        }
    }

    fn horizon_updates(&mut self, ui: &mut egui::Ui, width: f32) {
        boxed_card(ui, width, |ui| {
            ui.horizontal(|ui| {
                ui.label(RichText::new("Horizon").size(16.).strong());
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    let before = self.settings.channel;
                    egui::ComboBox::from_id_salt("update_channel")
                        .width(88.)
                        .selected_text(self.settings.channel.label())
                        .show_ui(ui, |ui| {
                            ui.selectable_value(
                                &mut self.settings.channel,
                                Channel::Nightly,
                                "Nightly",
                            );
                            ui.selectable_value(
                                &mut self.settings.channel,
                                Channel::Stable,
                                "Stable",
                            );
                        });
                    if before != self.settings.channel {
                        self.catalog = None;
                        self.checked_at = None;
                        self.update_unavailable = None;
                        self.save();
                        self.pending_check =
                            self.settings.auto_check && !self.settings.offline_mode;
                    }
                });
            });
            ui.add_space(6.);
            let catalog = self
                .catalog
                .clone()
                .filter(|_| self.catalog_channel == self.settings.channel);
            let installed = self.snapshot.selected_version.is_some();
            let stale_catalog = self.update_unavailable.is_some() || self.settings.offline_mode;
            let (status, color) = if self.settings.offline_mode {
                ("Offline", MUTED)
            } else if self.update_unavailable.is_some() {
                ("Unavailable", ACCENT)
            } else if catalog.is_none() {
                ("Not checked", MUTED)
            } else if !installed {
                ("Ready to install", ACCENT)
            } else if self.has_update() {
                ("Update available", ACCENT)
            } else {
                ("Up to date", GREEN)
            };
            update_status(ui, status, color);
            ui.add_space(10.);
            update_detail(
                ui,
                "Installed",
                self.snapshot
                    .selected_version
                    .as_deref()
                    .unwrap_or("Not installed"),
            );
            update_detail(
                ui,
                if stale_catalog {
                    "Last known"
                } else {
                    "Latest"
                },
                catalog
                    .as_ref()
                    .map(|c| c.game.name.as_str())
                    .unwrap_or("—"),
            );
            let source_repo = catalog
                .as_ref()
                .map(|c| c.repository.clone())
                .unwrap_or_else(|| self.resolved_horizon_repository());
            if source_repo != github::DEFAULT_REPOSITORY {
                update_detail(ui, "Source", &source_repo);
            }
            if let Some(catalog) = &catalog {
                update_detail(ui, "Engine", &catalog.engine.tag_name);
                let published = catalog
                    .game_asset
                    .updated_at
                    .split('T')
                    .next()
                    .unwrap_or_default();
                if !published.is_empty() {
                    update_detail(ui, "Published", published);
                }
            }
            ui.add_space(12.);
            let enabled = !self.busy && !self.settings.offline_mode;
            ui.horizontal_wrapped(|ui| {
                if catalog.is_some() && !stale_catalog {
                    let label = if !installed {
                        "Install Horizon"
                    } else if self.has_update() {
                        "Install update"
                    } else {
                        "Verify"
                    };
                    if update_action(ui, label, enabled, self.has_update()).clicked() {
                        self.start(Action::InstallGame);
                    }
                }
                if ui
                    .add_enabled(enabled, egui::Button::new("Check now"))
                    .clicked()
                {
                    self.start(Action::CheckUpdates);
                }
            });
            if let Some(message) = &self.update_unavailable {
                ui.add_space(6.);
                ui.label(RichText::new(message).size(11.).color(MUTED));
            } else if let Some(elapsed) = self.checked_at.and_then(|at| at.elapsed().ok()) {
                ui.add_space(6.);
                let checked = if elapsed.as_secs() < 60 {
                    "Checked just now".into()
                } else if elapsed.as_secs() < 3600 {
                    format!("Checked {}m ago", elapsed.as_secs() / 60)
                } else {
                    format!("Checked {}h ago", elapsed.as_secs() / 3600)
                };
                ui.label(RichText::new(checked).size(11.).color(MUTED));
            }
        });
    }

    fn launcher_updates(&mut self, ui: &mut egui::Ui, width: f32) {
        boxed_card(ui, width, |ui| {
            let flatpak = updater::is_flatpak();
            ui.horizontal_wrapped(|ui| {
                ui.label(RichText::new("MCRS Launcher").size(16.).strong());
                if flatpak {
                    badge(ui, "Flatpak", GREEN);
                }
            });
            ui.add_space(6.);
            let newer = self.launcher_release.as_ref().is_some_and(|release| {
                release
                    .newer_than(env!("CARGO_PKG_VERSION"))
                    .unwrap_or(false)
            });
            let (status, color) = match &self.launcher_update {
                Some(UpdateOutcome::Installed(_) | UpdateOutcome::PendingRestart { .. }) => {
                    ("Restart to finish", GREEN)
                }
                Some(UpdateOutcome::Downloaded { .. }) => ("Ready to install", GREEN),
                None if self.settings.offline_mode => ("Offline", MUTED),
                None if newer => ("Update available", ACCENT),
                None if self.launcher_release.is_some() => ("Up to date", GREEN),
                None => ("Not checked", MUTED),
            };
            update_status(ui, status, color);
            ui.add_space(10.);
            update_detail(ui, "Installed", env!("CARGO_PKG_VERSION"));
            update_detail(
                ui,
                "Latest",
                self.launcher_release
                    .as_ref()
                    .map(|release| release.tag.as_str())
                    .unwrap_or("—"),
            );
            ui.add_space(12.);
            let enabled = !self.busy && !self.settings.offline_mode;
            ui.horizontal_wrapped(|ui| {
                if let Some(
                    outcome @ (UpdateOutcome::Installed(_) | UpdateOutcome::PendingRestart { .. }),
                ) = self.launcher_update.clone()
                {
                    if update_action(ui, "Restart to update", !self.busy, true).clicked() {
                        match updater::restart(&outcome) {
                            Ok(()) => ui.ctx().send_viewport_cmd(egui::ViewportCommand::Close),
                            Err(error) => {
                                self.error = Some(format!("Could not restart MCRS: {error:#}"))
                            }
                        }
                    }
                } else if let Some(UpdateOutcome::Downloaded { binary, .. }) =
                    self.launcher_update.clone()
                {
                    if ui.button("Open folder").clicked()
                        && let Some(folder) = binary.parent()
                    {
                        self.open(folder);
                    }
                } else if flatpak {
                    if update_action(ui, "Software updater", enabled, newer).clicked() {
                        self.open(format!("appstream://{}", updater::FLATPAK_ID));
                    }
                } else if newer
                    && let Some(release) = self.launcher_release.clone()
                    && update_action(
                        ui,
                        "Install update",
                        enabled && release.asset.is_some(),
                        true,
                    )
                    .clicked()
                {
                    self.start(Action::InstallLauncherUpdate(Box::new(release)));
                }
                if ui
                    .add_enabled(enabled, egui::Button::new("Check now"))
                    .clicked()
                {
                    self.start(Action::CheckLauncherUpdate);
                }
            });
            ui.add_space(6.);
            ui.horizontal_wrapped(|ui| {
                if ui
                    .add_enabled(
                        !self.settings.offline_mode,
                        egui::Link::new(RichText::new("Releases ↗").size(11.).color(MUTED)),
                    )
                    .clicked()
                {
                    self.open(updater::RELEASES_URL);
                }
                if flatpak {
                    ui.label(RichText::new("·").size(11.).color(LINE));
                    if ui
                        .link(RichText::new("Copy update command").size(11.).color(MUTED))
                        .clicked()
                    {
                        ui.ctx().copy_text(updater::FLATPAK_UPDATE_COMMAND.into());
                        self.notice = "Flatpak update command copied".into();
                    }
                }
            });
            if matches!(self.launcher_update, Some(UpdateOutcome::Downloaded { .. })) {
                ui.add_space(4.);
                ui.label(
                    RichText::new("Close MCRS and replace its executable with the download.")
                        .size(11.)
                        .color(MUTED),
                );
            } else if !flatpak
                && newer
                && self
                    .launcher_release
                    .as_ref()
                    .is_some_and(|release| release.asset.is_none())
            {
                ui.add_space(4.);
                ui.label(
                    RichText::new("Download a package for your platform from Releases.")
                        .size(11.)
                        .color(MUTED),
                );
            }
        });
    }

    fn settings(&mut self, ui: &mut egui::Ui) {
        ui.label(RichText::new("Settings").size(22.).strong());
        ui.add_space(14.);
        let before = serde_json::to_string(&self.settings).unwrap_or_default();
        let previous_update_checks = (
            self.settings.auto_check,
            self.settings.update_check_interval,
        );
        let previous_repo = self.settings.horizon_repository.clone();
        full_card(ui, |ui| {
            ui.label(RichText::new("General").size(14.).strong());
            ui.add_space(8.);
            ui.add_enabled(
                !self.busy,
                egui::Checkbox::new(&mut self.settings.offline_mode, "Offline mode"),
            );
            ui.checkbox(
                &mut self.settings.minimize_on_play,
                "Minimize while playing",
            );
        });
        ui.add_space(12.);
        full_card(ui, |ui| {
            ui.label(RichText::new("Updates").size(14.).strong());
            ui.add_space(8.);
            ui.add_enabled_ui(!self.settings.offline_mode, |ui| {
                let combo_w = ui.available_width().min(220.);
                ui.horizontal_wrapped(|ui| {
                    ui.label("Automatic checks");
                    egui::ComboBox::from_id_salt("automatic_update_checks")
                        .width(combo_w)
                        .selected_text(if self.settings.auto_check {
                            self.settings.update_check_interval.label()
                        } else {
                            "Never"
                        })
                        .show_ui(ui, |ui| {
                            if ui
                                .selectable_label(!self.settings.auto_check, "Never")
                                .clicked()
                            {
                                self.settings.auto_check = false;
                                self.settings.update_before_play = false;
                            }
                            for interval in [
                                UpdateCheckInterval::StartupOnly,
                                UpdateCheckInterval::Every15Minutes,
                                UpdateCheckInterval::Every30Minutes,
                                UpdateCheckInterval::EveryHour,
                            ] {
                                if ui
                                    .selectable_label(
                                        self.settings.auto_check
                                            && self.settings.update_check_interval == interval,
                                        interval.label(),
                                    )
                                    .clicked()
                                {
                                    self.settings.auto_check = true;
                                    self.settings.update_check_interval = interval;
                                }
                            }
                        });
                });
                ui.checkbox(
                    &mut self.settings.update_before_play,
                    "Auto-update Horizon in background",
                )
                .on_hover_text(
                    "Downloads and prepares Horizon updates in the background without blocking Play.",
                );
                if !updater::is_flatpak()
                    && ui
                        .checkbox(
                            &mut self.settings.auto_update_launcher,
                            "Automatically download MCRS Launcher updates",
                        )
                        .changed()
                {
                    self.last_launcher_check = None;
                }
                ui.add_space(4.);
                egui::CollapsingHeader::new(
                    RichText::new("Custom Horizon repository")
                        .size(12.)
                        .color(MUTED),
                )
                .default_open(!self.settings.horizon_repository.is_empty())
                .show(ui, |ui| {
                    let parsed_repo = github::parse_horizon_repository(&self.horizon_repo_input);
                    let normalized_repo = parsed_repo.as_ref().ok().map(|repo| {
                        if repo == github::DEFAULT_REPOSITORY {
                            String::new()
                        } else {
                            repo.clone()
                        }
                    });
                    let repo_changed = normalized_repo
                        .as_ref()
                        .is_some_and(|next| next != &self.settings.horizon_repository);
                    let mut apply_repo = false;
                    let input_w = ui.available_width().min(260.);
                    ui.horizontal_wrapped(|ui| {
                        let response = ui.add_enabled(
                            !self.busy,
                            egui::TextEdit::singleline(&mut self.horizon_repo_input)
                                .hint_text(github::DEFAULT_REPOSITORY)
                                .desired_width(input_w)
                                .margin(egui::vec2(8., 6.)),
                        );
                        if response.lost_focus() && repo_changed {
                            apply_repo = true;
                        }
                        if ui
                            .add_enabled(!self.busy && repo_changed, egui::Button::new("Apply"))
                            .clicked()
                        {
                            apply_repo = true;
                        }
                        if ui
                            .add_enabled(
                                !self.busy
                                    && (!self.settings.horizon_repository.is_empty()
                                        || !self.horizon_repo_input.trim().is_empty()),
                                egui::Button::new("Reset"),
                            )
                            .clicked()
                        {
                            self.horizon_repo_input.clear();
                            self.settings.horizon_repository.clear();
                        }
                    });
                    if apply_repo && let Some(next) = normalized_repo {
                        self.horizon_repo_input = next.clone();
                        self.settings.horizon_repository = next;
                    }
                    if let Err(error) = &parsed_repo {
                        ui.label(RichText::new(error.to_string()).size(11.).color(ACCENT));
                    }
                });
            });
        });
        ui.add_space(12.);
        full_card(ui, |ui| {
            let combo_w = ui.available_width().min(200.);
            ui.horizontal_wrapped(|ui| {
                ui.label(RichText::new("Native mod profile").size(14.).strong());
                egui::ComboBox::from_id_salt("build_profile")
                    .width(combo_w)
                    .selected_text(match self.settings.build_profile {
                        BuildProfile::Performance => "Performance",
                        BuildProfile::Release => "Release",
                        BuildProfile::Dev => "Development",
                    })
                    .show_ui(ui, |ui| {
                        ui.selectable_value(
                            &mut self.settings.build_profile,
                            BuildProfile::Performance,
                            "Performance · fast rebuilds",
                        );
                        ui.selectable_value(
                            &mut self.settings.build_profile,
                            BuildProfile::Release,
                            "Release · thin LTO",
                        );
                        ui.selectable_value(
                            &mut self.settings.build_profile,
                            BuildProfile::Dev,
                            "Development · quickest build",
                        );
                    });
            });
        });
        if before != serde_json::to_string(&self.settings).unwrap_or_default() {
            if previous_repo != self.settings.horizon_repository {
                self.catalog = None;
                self.checked_at = None;
                self.update_unavailable = None;
                self.pending_check = self.settings.auto_check && !self.settings.offline_mode;
            } else {
                self.pending_check = false;
            }
            if previous_update_checks
                != (
                    self.settings.auto_check,
                    self.settings.update_check_interval,
                )
            {
                self.last_check = Instant::now();
            }
            self.save();
        }
        ui.add_space(12.);
        full_card(ui, |ui| {
            ui.horizontal_wrapped(|ui| {
                ui.label(RichText::new("Accounts").size(14.).strong());
                ui.add_space(8.);
                if ui
                    .add_enabled(!self.busy, egui::Button::new("+ Offline"))
                    .clicked()
                {
                    self.new_offline_account = true;
                    self.offline_account_error = None;
                }
                if ui
                    .add_enabled(!self.busy, egui::Button::new("Sign in"))
                    .clicked()
                {
                    let mut settings = self.settings.clone();
                    settings.offline_mode = false;
                    if self.save_account_settings(settings) {
                        self.start(Action::SignIn);
                    }
                }
            });
            if !self.settings.offline_accounts.is_empty() || !self.snapshot.accounts.is_empty() {
                ui.add_space(8.);
            }
            for name in self.settings.offline_accounts.clone() {
                let active = self.settings.selected_offline_account.as_deref()
                    == Some(name.as_str())
                    && (self.settings.offline_mode || !self.snapshot.owner);
                ui.horizontal_wrapped(|ui| {
                    ui.label(&name);
                    ui.label(RichText::new("offline").size(11.).color(MUTED));
                    if active {
                        badge(ui, "ACTIVE", GREEN);
                    }
                    if !active
                        && ui
                            .add_enabled(!self.busy, egui::Button::new("Use"))
                            .clicked()
                    {
                        self.choose_account(AccountChoice::Offline(name.clone()));
                    }
                    if ui
                        .add_enabled(!self.busy, egui::Button::new("Remove"))
                        .clicked()
                    {
                        let mut settings = self.settings.clone();
                        match settings.remove_offline_account(&name) {
                            Ok(()) => {
                                self.save_account_settings(settings);
                            }
                            Err(error) => self.error = Some(error.to_string()),
                        }
                    }
                });
            }
            for account in self.snapshot.accounts.clone() {
                let active = account.selected && !self.settings.offline_mode;
                ui.horizontal_wrapped(|ui| {
                    self.profile_avatar(ui, &account, 24.);
                    ui.label(RichText::new(&account.name).strong());
                    if active {
                        badge(ui, "ACTIVE", GREEN);
                    }
                    if !active
                        && ui
                            .add_enabled(!self.busy, egui::Button::new("Use"))
                            .clicked()
                    {
                        self.choose_account(AccountChoice::Microsoft(account.uuid.clone()));
                    }
                    if ui
                        .add_enabled(!self.settings.offline_mode, egui::Button::new("Skin"))
                        .clicked()
                    {
                        self.edit_skin(account.clone());
                    }
                    if ui
                        .add_enabled(!self.busy, egui::Button::new("Sign out"))
                        .clicked()
                    {
                        self.start(Action::SignOut(account.uuid.clone()));
                    }
                });
            }
            if self.settings.offline_accounts.is_empty() && self.snapshot.accounts.is_empty() {
                ui.add_space(6.);
                ui.label(
                    RichText::new("Playing as Guest. Sign in or add an offline profile.")
                        .size(12.)
                        .color(MUTED),
                );
            }
            if self.engine_ready() && !self.snapshot.sign_in_configured {
                ui.add_space(6.);
                ui.label(
                    RichText::new("This engine has no Microsoft application ID configured.")
                        .size(11.)
                        .color(ACCENT),
                );
            }
        });
        ui.add_space(12.);
        full_card(ui, |ui| {
            ui.label(RichText::new("Storage").size(14.).strong());
            ui.add_space(6.);
            ui.label(
                RichText::new(self.paths.root.display().to_string())
                    .size(11.)
                    .color(MUTED),
            );
            ui.add_space(8.);
            ui.horizontal_wrapped(|ui| {
                if ui.button("Game folder").clicked() {
                    self.open(self.game_folder());
                }
                if ui.button("Data folder").clicked() {
                    self.open(self.paths.root.clone());
                }
                if ui
                    .add_enabled(!self.busy, egui::Button::new("Refresh"))
                    .clicked()
                {
                    self.start(Action::Refresh);
                }
                if ui
                    .add_enabled(!self.busy, egui::Button::new("Restore engine"))
                    .clicked()
                {
                    self.start(Action::RepairEngine);
                }
            });
        });
    }

    fn dialogs(&mut self, ctx: &egui::Context) {
        if self.new_offline_account {
            let mut open = true;
            egui::Window::new("Create offline account").open(&mut open).collapsible(false)
                .resizable(true).anchor(egui::Align2::CENTER_CENTER, [0., 0.]).default_width(360.)
                .min_width(260.).max_width((ctx.content_rect().width() - 32.).max(260.))
                .max_height((ctx.content_rect().height() - 32.).max(180.)).vscroll(true)
                .show(ctx, |ui| {
                    ui.label("Choose a local player name. No Microsoft sign-in is needed.");
                    let name = ui.add(egui::TextEdit::singleline(&mut self.offline_account_name).hint_text("Player name").desired_width(f32::INFINITY));
                    if name.changed() { self.offline_account_error = None; }
                    ui.label(RichText::new("3–16 letters, digits, or underscores. Offline profiles play single-player and offline-mode servers.").size(11.).color(MUTED));
                    if let Some(error) = &self.offline_account_error { ui.colored_label(ACCENT, error); }
                    let create = ui.add_enabled(!self.busy, egui::Button::new("Create & select")).clicked()
                        || (name.lost_focus() && ctx.input(|input| input.key_pressed(egui::Key::Enter)) && !self.busy);
                    if create {
                        let mut settings = self.settings.clone();
                        match settings.create_offline_account(&self.offline_account_name) {
                            Ok(()) => {
                                if self.save_account_settings(settings) {
                                    self.new_offline_account = false;
                                    self.offline_account_name.clear();
                                    self.offline_account_error = None;
                                    self.notice = "Offline account created and selected".into();
                                }
                            }
                            Err(error) => self.offline_account_error = Some(error.to_string()),
                        }
                    }
                });
            self.new_offline_account &= open;
        }
        if let Some((url, code)) = self.login.clone() {
            egui::Window::new("Connect your Minecraft account")
                .collapsible(false)
                .resizable(true)
                .anchor(egui::Align2::CENTER_CENTER, [0., 0.])
                .default_width(390.)
                .min_width(260.)
                .max_width((ctx.content_rect().width() - 32.).max(260.))
                .max_height((ctx.content_rect().height() - 32.).max(180.))
                .vscroll(true)
                .show(ctx, |ui| {
                    ui.add_space(8.);
                    ui.label("Your browser is ready. Enter this code at Microsoft to sign in:");
                    ui.add_space(16.);
                    ui.horizontal(|ui| {
                        ui.label(RichText::new(&code).monospace().size(30.).color(ACCENT));
                        if ui.button("Copy code").clicked() {
                            ctx.copy_text(code.clone());
                        }
                    });
                    ui.add_space(14.);
                    if ui.link(&url).clicked() {
                        self.open(&url);
                    }
                    ui.add_space(10.);
                    ui.label(
                        RichText::new("Waiting for Microsoft… This window closes after sign-in.")
                            .size(12.)
                            .color(MUTED),
                    );
                    if ui.button("Cancel sign-in").clicked() {
                        self.worker.cancel();
                    }
                });
        }
        if self.confirm.is_some() {
            egui::Window::new("Native mod changes").collapsible(false).resizable(true)
                .anchor(egui::Align2::CENTER_CENTER, [0., 0.]).default_width(390.)
                .min_width(260.).max_width((ctx.content_rect().width() - 32.).max(260.))
                .max_height((ctx.content_rect().height() - 32.).max(180.)).vscroll(true).show(ctx, |ui| {
                    let removing = matches!(self.confirm, Some(Confirm::Remove(_)));
                    ui.label(if removing { "Remove this mod and rebuild the game with the remaining mods?" }
                        else { "Updating imports new source code from GitHub. Review the changes before trusting them to run on your computer." });
                    ui.add_space(12.);
                    ui.horizontal_wrapped(|ui| {
                        if ui.button("Cancel").clicked() { self.confirm = None; }
                        if ui.add(egui::Button::new(if removing { "Remove & rebuild" } else { "Trust, update & build" }).fill(ACCENT)).clicked()
                            && let Some(confirm) = self.confirm.take() {
                            self.start(match confirm { Confirm::Remove(id) => Action::RemoveMod(id), Confirm::UpdateMods => Action::UpdateMods });
                        }
                    });
                });
        }
    }
}

impl Launcher {
    fn game_folder(&self) -> std::path::PathBuf {
        if self.snapshot.game_home.as_os_str().is_empty() {
            self.paths.game_home()
        } else {
            self.snapshot.game_home.clone()
        }
    }

    fn profile_avatar(&self, ui: &mut egui::Ui, account: &Account, size: f32) {
        if let Some(head) = self.heads.get(&account.uuid) {
            ui.add(egui::Image::new((head.id(), egui::vec2(size, size))).corner_radius(4.));
        } else {
            let (rect, _) = ui.allocate_exact_size(egui::vec2(size, size), egui::Sense::hover());
            ui.painter().rect_filled(rect, 5., LINE);
            let initial = account
                .name
                .chars()
                .next()
                .unwrap_or('?')
                .to_ascii_uppercase()
                .to_string();
            ui.painter().text(
                rect.center(),
                egui::Align2::CENTER_CENTER,
                initial,
                FontId::proportional(size * 0.5),
                MUTED,
            );
        }
    }

    fn edit_skin(&mut self, account: Account) {
        if self.skin_editor.is_some() {
            return;
        }
        let model = if account
            .skin
            .as_ref()
            .is_some_and(|(_, model)| model == "slim")
        {
            SkinModel::Slim
        } else {
            SkinModel::Classic
        };
        self.skin_editor = Some(SkinEditor {
            account,
            model,
            skin: None,
            preview: None,
            choosing: false,
            uploading: false,
        });
    }

    fn skin_dialog(&mut self, ctx: &egui::Context) {
        let Some(mut editor) = self.skin_editor.take() else {
            return;
        };
        let mut open = true;
        egui::Window::new("Change Minecraft skin")
            .open(&mut open)
            .collapsible(false)
            .resizable(true)
            .anchor(egui::Align2::CENTER_CENTER, [0., 0.])
            .default_width(390.)
            .min_width(260.)
            .max_width((ctx.content_rect().width() - 32.).max(260.))
            .max_height((ctx.content_rect().height() - 32.).max(180.))
            .vscroll(true)
            .show(ctx, |ui| {
                ui.horizontal(|ui| {
                    if let Some(preview) = &editor.preview {
                        ui.add(
                            egui::Image::new((preview.id(), egui::vec2(64., 64.)))
                                .corner_radius(5.),
                        );
                    } else {
                        self.profile_avatar(ui, &editor.account, 64.);
                    }
                    ui.vertical(|ui| {
                        ui.label(RichText::new(&editor.account.name).size(18.).strong());
                        ui.label(RichText::new("Minecraft: Java Edition").color(MUTED));
                    });
                });
                ui.add_space(12.);
                ui.label(
                    "Choose a 64×64 or 64×32 PNG skin. Applying it updates this Minecraft account.",
                );
                ui.add_space(8.);
                if ui
                    .add_enabled(
                        !editor.choosing && !editor.uploading,
                        egui::Button::new("Choose skin PNG…"),
                    )
                    .clicked()
                {
                    match self.profiles.send(ProfileCommand::Choose {
                        uuid: editor.account.uuid.clone(),
                    }) {
                        Ok(()) => editor.choosing = true,
                        Err(error) => self.error = Some(error.to_string()),
                    }
                }
                if let Some(skin) = &editor.skin {
                    ui.label(RichText::new(&skin.name).color(GREEN));
                }
                if editor.choosing {
                    ui.label("Waiting for file selection…");
                }
                ui.add_enabled_ui(!editor.uploading, |ui| {
                    ui.horizontal_wrapped(|ui| {
                        ui.radio_value(
                            &mut editor.model,
                            SkinModel::Classic,
                            "Classic (wide arms)",
                        );
                        ui.radio_value(&mut editor.model, SkinModel::Slim, "Slim arms");
                    });
                });
                ui.add_space(12.);
                if primary(
                    ui,
                    if editor.uploading {
                        "Applying skin…"
                    } else {
                        "Apply skin"
                    },
                    editor.skin.is_some()
                        && !editor.uploading
                        && !editor.choosing
                        && !self.settings.offline_mode,
                )
                .clicked()
                    && let Some(skin) = editor.skin.clone()
                {
                    match self.profiles.send(ProfileCommand::Upload {
                        account: editor.account.clone(),
                        model: editor.model,
                        skin,
                    }) {
                        Ok(()) => editor.uploading = true,
                        Err(error) => self.error = Some(error.to_string()),
                    }
                }
                ui.label(
                    RichText::new("Your new skin appears in new game sessions.")
                        .size(11.)
                        .color(MUTED),
                );
            });
        if open {
            self.skin_editor = Some(editor);
        }
    }
}

impl eframe::App for Launcher {
    fn update(&mut self, ctx: &egui::Context, _: &mut eframe::Frame) {
        for (key, page) in [
            (egui::Key::Num1, Page::Play),
            (egui::Key::Num2, Page::Mods),
            (egui::Key::Num3, Page::Updates),
            (egui::Key::Num4, Page::Settings),
        ] {
            if ctx.input_mut(|i| i.consume_key(egui::Modifiers::CTRL, key)) {
                self.page = page;
            }
        }
        self.receive(ctx);
        self.sidebar(ctx);
        self.footer(ctx);
        if self.show_logs {
            egui::TopBottomPanel::bottom("activity")
                .default_height(150.)
                .min_height(70.)
                .max_height((ctx.content_rect().height() * 0.35).max(70.))
                .resizable(true)
                .frame(
                    Frame::new()
                        .fill(Color32::from_rgb(15, 18, 19))
                        .inner_margin(14),
                )
                .show(ctx, |ui| {
                    ui.horizontal(|ui| {
                        ui.label(RichText::new("ACTIVITY").size(10.).color(ACCENT));
                        if ui.small_button("Copy").clicked() {
                            ctx.copy_text(self.logs.iter().cloned().collect::<Vec<_>>().join("\n"));
                        }
                        if ui.small_button("Clear").clicked() {
                            self.logs.clear();
                        }
                    });
                    egui::ScrollArea::vertical()
                        .stick_to_bottom(true)
                        .show(ui, |ui| {
                            for line in &self.logs {
                                ui.label(RichText::new(line).monospace().size(10.).color(MUTED));
                            }
                        });
                });
        }
        egui::CentralPanel::default()
            .frame(
                Frame::new()
                    .fill(BG)
                    .inner_margin(if ctx.content_rect().width() < 760. {
                        Margin::symmetric(14, 14)
                    } else {
                        Margin::symmetric(24, 20)
                    }),
            )
            .show(ctx, |ui| {
                egui::ScrollArea::vertical()
                    .id_salt(match self.page {
                        Page::Play => "play",
                        Page::Mods => "mods",
                        Page::Updates => "updates",
                        Page::Settings => "settings",
                    })
                    .auto_shrink([false; 2])
                    .show(ui, |ui| {
                        // Reserve a few pixels for the scrollbar so cards never clip on resize.
                        let content_w = (ui.available_width() - 6.).clamp(180., 860.);
                        ui.allocate_ui_with_layout(
                            egui::vec2(content_w, 0.),
                            Layout::top_down(Align::LEFT),
                            |ui| {
                                ui.set_width(content_w);
                                ui.set_max_width(content_w);
                                if let Some(error) = self.error.clone() {
                                    let frame = Frame::new()
                                        .fill(Color32::from_rgb(56, 30, 27))
                                        .stroke(Stroke::new(1_f32, Color32::from_rgb(120, 62, 54)))
                                        .inner_margin(10)
                                        .corner_radius(8);
                                    let inner_w =
                                        (content_w - frame.total_margin().sum().x - 2.).max(100.);
                                    frame.show(ui, |ui| {
                                        ui.set_width(inner_w);
                                        ui.set_max_width(inner_w);
                                        ui.add(
                                            egui::Label::new(
                                                RichText::new(error)
                                                    .size(12.)
                                                    .color(Color32::from_rgb(247, 177, 154)),
                                            )
                                            .wrap(),
                                        );
                                        ui.add_space(6.);
                                        if ui.small_button("Dismiss").clicked() {
                                            self.error = None;
                                        }
                                    });
                                    ui.add_space(12.);
                                }
                                match self.page {
                                    Page::Play => self.play(ui),
                                    Page::Mods => self.mods(ui),
                                    Page::Updates => self.updates(ui),
                                    Page::Settings => self.settings(ui),
                                }
                            },
                        );
                    });
            });
        self.dialogs(ctx);
        self.skin_dialog(ctx);
    }
}

fn boxed_card(ui: &mut egui::Ui, outer_width: f32, body: impl FnOnce(&mut egui::Ui)) {
    let frame = card();
    let inner_w = (outer_width - frame.total_margin().sum().x - 2.).max(120.);
    frame.show(ui, |ui| {
        ui.set_width(inner_w);
        ui.set_max_width(inner_w);
        ui.vertical(body);
    });
}

fn full_card(ui: &mut egui::Ui, body: impl FnOnce(&mut egui::Ui)) {
    boxed_card(ui, ui.available_width(), body);
}

fn two_column<T>(
    state: &mut T,
    ui: &mut egui::Ui,
    min_width: f32,
    gap: f32,
    left_ratio: f32,
    left: impl FnOnce(&mut T, &mut egui::Ui, f32),
    right: impl FnOnce(&mut T, &mut egui::Ui, f32),
) {
    let total = ui.available_width();
    if total >= min_width {
        let left_w = ((total - gap) * left_ratio).floor();
        let right_w = (total - gap - left_w).max(120.);
        ui.horizontal_top(|ui| {
            ui.spacing_mut().item_spacing.x = gap;
            ui.allocate_ui_with_layout(
                egui::vec2(left_w, 0.),
                Layout::top_down(Align::LEFT),
                |ui| {
                    ui.set_width(left_w);
                    ui.set_max_width(left_w);
                    left(state, ui, left_w);
                },
            );
            ui.allocate_ui_with_layout(
                egui::vec2(right_w, 0.),
                Layout::top_down(Align::LEFT),
                |ui| {
                    ui.set_width(right_w);
                    ui.set_max_width(right_w);
                    right(state, ui, right_w);
                },
            );
        });
    } else {
        left(state, ui, total);
        ui.add_space(gap);
        right(state, ui, total);
    }
}

fn header_row(
    ui: &mut egui::Ui,
    heading: &str,
    has_actions: bool,
    min_inline_width: f32,
    actions: impl FnOnce(&mut egui::Ui),
) {
    if !has_actions {
        ui.label(RichText::new(heading).size(22.).strong());
        return;
    }
    if ui.available_width() >= min_inline_width {
        ui.horizontal(|ui| {
            ui.label(RichText::new(heading).size(22.).strong());
            ui.with_layout(Layout::right_to_left(Align::Center), actions);
        });
    } else {
        ui.label(RichText::new(heading).size(22.).strong());
        ui.add_space(6.);
        ui.horizontal_wrapped(actions);
    }
}

fn update_detail(ui: &mut egui::Ui, label: &str, value: &str) {
    ui.horizontal(|ui| {
        ui.label(RichText::new(label).size(12.).color(MUTED));
        let value_w = (ui.available_width() - 8.).max(40.);
        ui.allocate_ui_with_layout(
            egui::vec2(value_w, 18.),
            Layout::right_to_left(Align::Center),
            |ui| {
                ui.set_max_width(value_w);
                ui.add(egui::Label::new(RichText::new(value).size(12.)).truncate())
                    .on_hover_text(value);
            },
        );
    });
}

fn update_detail_colored(ui: &mut egui::Ui, label: &str, value: &str, color: Color32) {
    ui.horizontal(|ui| {
        ui.label(RichText::new(label).size(12.).color(MUTED));
        let value_w = (ui.available_width() - 8.).max(40.);
        ui.allocate_ui_with_layout(
            egui::vec2(value_w, 18.),
            Layout::right_to_left(Align::Center),
            |ui| {
                ui.set_max_width(value_w);
                ui.add(egui::Label::new(RichText::new(value).size(12.).color(color)).truncate());
                dot(ui, color);
            },
        );
    });
}

fn format_downloads(count: u64) -> String {
    if count >= 1_000_000 {
        format!("{:.1}M", count as f64 / 1_000_000.)
    } else if count >= 1_000 {
        format!("{:.1}k", count as f64 / 1_000.)
    } else {
        count.to_string()
    }
}

fn update_status(ui: &mut egui::Ui, text: &str, color: Color32) {
    ui.horizontal(|ui| {
        dot(ui, color);
        ui.label(RichText::new(text).size(13.).color(color));
    });
}

fn update_action(
    ui: &mut egui::Ui,
    text: &str,
    enabled: bool,
    highlighted: bool,
) -> egui::Response {
    let mut button = egui::Button::new(text);
    if highlighted {
        button = egui::Button::new(RichText::new(text).strong().color(BG)).fill(ACCENT);
    }
    ui.add_enabled(enabled, button)
}

fn release_notes(ui: &mut egui::Ui, id: &str, notes: &str) {
    egui::ScrollArea::vertical()
        .id_salt(id)
        .max_height(240.)
        .show(ui, |ui| {
            ui.label(
                RichText::new(release_notes_text(notes))
                    .size(12.)
                    .color(MUTED),
            );
        });
}

/// Release bodies may contain HTML. Show readable text in the compact preview;
/// the GitHub link retains access to the full formatted release.
fn release_notes_text(notes: &str) -> String {
    if !notes.contains("</") && !notes.contains("<br") {
        return notes.chars().take(16000).collect();
    }
    let mut output = String::new();
    let mut tag = None::<String>;
    for character in notes.chars().take(16000) {
        if let Some(current) = &mut tag {
            if character == '>' {
                let name = current
                    .split_whitespace()
                    .next()
                    .unwrap_or_default()
                    .to_ascii_lowercase();
                if matches!(
                    name.as_str(),
                    "p" | "/p"
                        | "h1"
                        | "/h1"
                        | "h2"
                        | "/h2"
                        | "h3"
                        | "/h3"
                        | "br"
                        | "br/"
                        | "/li"
                        | "div"
                        | "/div"
                ) {
                    output.push('\n');
                } else if name == "li" {
                    output.push_str("\n- ");
                }
                tag = None;
            } else {
                current.push(character);
            }
        } else if character == '<' {
            tag = Some(String::new());
        } else {
            output.push(character);
        }
    }
    if let Some(unfinished) = tag {
        output.push('<');
        output.push_str(&unfinished);
    }
    for (entity, value) in [
        ("&nbsp;", " "),
        ("&lt;", "<"),
        ("&gt;", ">"),
        ("&quot;", "\""),
        ("&#39;", "'"),
        ("&amp;", "&"),
    ] {
        output = output.replace(entity, value);
    }
    output
        .lines()
        .map(str::trim)
        .filter(|line| !line.is_empty())
        .collect::<Vec<_>>()
        .join("\n\n")
}

fn configure(ctx: &egui::Context) {
    let mut visuals = egui::Visuals::dark();
    visuals.override_text_color = Some(TEXT);
    visuals.panel_fill = BG;
    visuals.window_fill = PANEL;
    visuals.extreme_bg_color = BG;
    visuals.faint_bg_color = PANEL;
    visuals.selection.bg_fill = Color32::from_rgb(95, 66, 43);
    visuals.selection.stroke = Stroke::new(1_f32, ACCENT);
    visuals.hyperlink_color = ACCENT;
    visuals.widgets.inactive.bg_fill = Color32::from_rgb(36, 43, 41);
    visuals.widgets.inactive.weak_bg_fill = Color32::from_rgb(36, 43, 41);
    visuals.widgets.inactive.bg_stroke = Stroke::new(1_f32, LINE);
    visuals.widgets.hovered.bg_fill = Color32::from_rgb(48, 57, 51);
    visuals.widgets.hovered.weak_bg_fill = Color32::from_rgb(48, 57, 51);
    visuals.widgets.hovered.bg_stroke = Stroke::new(1_f32, MUTED);
    visuals.widgets.active.bg_fill = Color32::from_rgb(58, 67, 58);
    visuals.widgets.active.weak_bg_fill = Color32::from_rgb(58, 67, 58);
    visuals.widgets.active.bg_stroke = Stroke::new(1_f32, ACCENT);
    visuals.widgets.noninteractive.bg_stroke = Stroke::new(1_f32, LINE);
    for widget in [
        &mut visuals.widgets.inactive,
        &mut visuals.widgets.hovered,
        &mut visuals.widgets.active,
    ] {
        widget.corner_radius = CornerRadius::same(6);
    }
    ctx.set_visuals(visuals);
    ctx.style_mut(|s| {
        s.wrap_mode = Some(egui::TextWrapMode::Wrap);
        s.spacing.item_spacing = egui::vec2(8., 7.);
        s.spacing.button_padding = egui::vec2(10., 6.);
        s.spacing.interact_size.y = 24.;
        s.spacing.combo_width = 200.;
        s.text_styles
            .insert(egui::TextStyle::Body, FontId::proportional(13.));
        s.text_styles
            .insert(egui::TextStyle::Button, FontId::proportional(12.));
    });
}

fn navigation_item(ui: &mut egui::Ui, page: Page, active: bool, indicator: bool) -> egui::Response {
    let response = ui.add_sized(
        [ui.available_width(), 38.],
        egui::Button::new("")
            .fill(if active {
                Color32::from_rgb(44, 39, 34)
            } else {
                Color32::TRANSPARENT
            })
            .stroke(Stroke::NONE)
            .corner_radius(7),
    );
    response.widget_info(|| {
        egui::WidgetInfo::labeled(egui::WidgetType::Button, ui.is_enabled(), page.label())
    });
    let color = if active {
        ACCENT
    } else if response.hovered() || response.has_focus() {
        TEXT
    } else {
        MUTED
    };
    let painter = ui.painter();
    if active {
        painter.rect_filled(
            egui::Rect::from_min_max(
                response.rect.left_top() + egui::vec2(0., 8.),
                response.rect.left_bottom() + egui::vec2(2.5, -8.),
            ),
            2.,
            ACCENT,
        );
    }
    let center = response.rect.left_center() + egui::vec2(20., 0.);
    let stroke = Stroke::new(1.5_f32, color);
    match page {
        Page::Play => {
            painter.add(egui::Shape::convex_polygon(
                vec![
                    center + egui::vec2(-4.5, -6.),
                    center + egui::vec2(6., 0.),
                    center + egui::vec2(-4.5, 6.),
                ],
                color,
                Stroke::NONE,
            ));
        }
        Page::Mods => cube(painter, center - egui::vec2(0., 3.5), 7., color),
        Page::Updates => {
            painter.circle_stroke(center, 6.5, stroke);
            painter.line_segment(
                [center + egui::vec2(0., 3.5), center + egui::vec2(0., -3.5)],
                stroke,
            );
            painter.line_segment(
                [
                    center + egui::vec2(-2.5, -1.),
                    center + egui::vec2(0., -3.5),
                ],
                stroke,
            );
            painter.line_segment(
                [center + egui::vec2(2.5, -1.), center + egui::vec2(0., -3.5)],
                stroke,
            );
        }
        Page::Settings => {
            for (y, offset) in [(-5., 2.5), (0., -2.5), (5., 1.)] {
                painter.line_segment(
                    [center + egui::vec2(-7., y), center + egui::vec2(7., y)],
                    stroke,
                );
                painter.circle_filled(center + egui::vec2(offset, y), 2., color);
            }
        }
    }
    painter.text(
        response.rect.left_center() + egui::vec2(38., 0.),
        egui::Align2::LEFT_CENTER,
        page.label(),
        FontId::proportional(13.),
        color,
    );
    if indicator {
        painter.circle_filled(
            response.rect.right_center() + egui::vec2(-12., 0.),
            3.,
            ACCENT,
        );
    }
    response
}

fn card() -> Frame {
    Frame::new()
        .fill(CARD)
        .stroke(Stroke::new(1_f32, LINE))
        .corner_radius(10)
        .inner_margin(16)
}

fn primary(ui: &mut egui::Ui, text: &str, enabled: bool) -> egui::Response {
    ui.add_enabled(
        enabled,
        egui::Button::new(RichText::new(text).size(14.).strong().color(BG))
            .fill(ACCENT)
            .corner_radius(7)
            .min_size(egui::vec2(ui.available_width(), 42.)),
    )
}

fn badge(ui: &mut egui::Ui, text: &str, color: Color32) -> egui::Response {
    Frame::new()
        .fill(color.gamma_multiply(0.13))
        .corner_radius(5)
        .inner_margin(Margin::symmetric(6, 3))
        .show(ui, |ui| {
            ui.label(RichText::new(text).size(10.).strong().color(color));
        })
        .response
}

fn dot(ui: &mut egui::Ui, color: Color32) {
    let (rect, _) = ui.allocate_exact_size(egui::vec2(10., 12.), egui::Sense::hover());
    ui.painter().circle_filled(rect.center(), 3., color);
}

fn cube(p: &egui::Painter, center: egui::Pos2, size: f32, color: Color32) {
    let top = center - egui::vec2(0., size * 0.5);
    let right = center + egui::vec2(size, 0.);
    let bottom = center + egui::vec2(0., size * 0.5);
    let left = center - egui::vec2(size, 0.);
    let depth = egui::vec2(0., size);
    p.add(egui::Shape::convex_polygon(
        vec![top, right, bottom, left],
        color,
        Stroke::NONE,
    ));
    p.add(egui::Shape::convex_polygon(
        vec![left, bottom, bottom + depth, left + depth],
        color.gamma_multiply(0.65),
        Stroke::NONE,
    ));
    p.add(egui::Shape::convex_polygon(
        vec![bottom, right, right + depth, bottom + depth],
        color.gamma_multiply(0.82),
        Stroke::NONE,
    ));
}

#[cfg(test)]
mod tests {
    use super::release_notes_text;

    #[test]
    fn release_preview_displays_html_as_readable_text() {
        assert_eq!(
            release_notes_text(
                "<h1>New build</h1><p>Faster &amp; smoother.</p><ul><li>Fix startup</li><li>Improve mods</li></ul>"
            ),
            "New build\n\nFaster & smoother.\n\n- Fix startup\n\n- Improve mods"
        );
    }

    #[test]
    fn release_preview_preserves_plain_text_and_limits_large_bodies() {
        let plain = "Use Vec<T> when x < 5.\n\n## Improvements";
        assert_eq!(release_notes_text(plain), plain);
        assert_eq!(release_notes_text(&"a".repeat(20000)).len(), 16000);
    }
}
