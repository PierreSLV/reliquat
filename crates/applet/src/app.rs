// SPDX-License-Identifier: GPL-3.0-or-later

use std::borrow::Cow;
use std::collections::BTreeMap;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use chrono::{DateTime, Utc};
use collector::{
    ClaudeUsage, Collector, GpuMemory, InstalledModel, ModelUsage, OllamaStatus, ProviderId,
    ProviderStatus, QuotaWindow, Snapshot, WindowKind, codex_usage,
};
use cosmic::cosmic_config::{self, CosmicConfigEntry};
use cosmic::iced::alignment::Horizontal;
use cosmic::iced::core::text::Wrapping;
use cosmic::iced::platform_specific::shell::wayland::commands::popup::{destroy_popup, get_popup};
use cosmic::iced::{Alignment, Color, Length, Limits, Subscription, window::Id};
use cosmic::prelude::*;
use cosmic::widget;

use crate::config::{Config, Fold};
use crate::hold::{HoldState, Outcome};
use crate::ollama_control::{self, Action, Failure, ModelRow, RowState};
use crate::provider_icons::{self, IconId, IconSource};
use crate::summary::{self, Level};
use crate::{
    alerts::{self, Alerts, PanelQuotas, Pin, Settings},
    fl, fmt,
};
mod arrange;
mod button_style;
mod controls;
mod diagnostic_ui;
mod discovery_ui;
mod drag_list;
mod extra_ui;
mod history_ui;
mod home;
use crate::arrangement::HomeItem;
use home::popup_content;
mod model_ui;
mod preferences_ui;
mod remote_ui;
use collector::extra::Source as ExtraSource;
use collector::ollama::{Architecture, Retention};
type Sensors = BTreeMap<String, collector::gpu::Sensors>;
use crate::history;
pub(crate) use controls::period as window_label;
use controls::{CodexCheck, Page, SettingsFold, period, selected_gpu};

/// Time between two readings of the sources.
const REFRESH_INTERVAL: Duration = Duration::from_secs(5);

// Use one Wayland surface geometry for every route, including history.
const POPUP_SIZE: (u32, u32) = (360, 660);
const BODY: &str = "usage-page-body";
/// Icon shown in the panel, embedded so that it works without installation.
const PANEL_ICON: &[u8] = include_bytes!("../resources/icon-symbolic.svg");

/// Opacity of the muted text.
const LEGEND_ALPHA: f32 = 0.7;

/// Column widths of a popup line.
const LABEL_WIDTH: f32 = 96.0;
const RESET_WIDTH: f32 = 64.0;
const VRAM_WIDTH: f32 = 120.0;
const MODEL_VRAM_WIDTH: f32 = 72.0;

/// Indent of one level: a line that details the line or the title above it.
const INDENT: f32 = 12.0;
/// Bars of the panel, relative to the icon size suggested by the panel:
/// width, thickness of one bar, space between the two.
const PANEL_BAR_WIDTH: f32 = 1.5;
const PANEL_BAR_GIRTH: f32 = 0.25;
const PANEL_BAR_SPACING: f32 = 0.19;
/// Opacity of the unfilled part of a panel bar.
const PANEL_TRACK_ALPHA: f32 = 0.25;

/// Size of the optional icon before a provider name.
const PROVIDER_ICON_SIZE: u16 = 16;
/// Size of the chevron of a collapsible part.
const CHEVRON_SIZE: u16 = 16;

#[derive(Clone, Copy)]
enum RefreshState {
    Pending,
    Done(bool),
}

fn catalog_due(age: Option<Duration>, expanded: bool) -> bool {
    age.is_none_or(|d| d >= Duration::from_secs(if expanded { 15 } else { 60 }))
}

#[derive(Default)]
pub struct AppModel {
    core: cosmic::Core,
    page: Page,
    history: history_ui::State,
    gpu_details: bool,
    local_open: Option<bool>,
    sensors: Sensors,
    model: model_ui::State,
    remote: remote_ui::State,
    extra_sources: [extra_ui::State; 4],
    discovery: Option<Box<collector::discovery::Report>>,
    discovery_pending: bool,
    discovery_failed: bool,
    settings_fold: Option<SettingsFold>,
    detail_back: Option<Page>,
    inventory_open: bool,
    lm_inventory_open: bool,
    /// Entry of the home page being moved with the arrow keys.
    grabbed: Option<HomeItem>,
    expanded_status: Option<controls::StatusItem>,
    rules_open: bool,
    sources: collector::Config,
    preferences: Settings,
    alerts: Alerts,
    generation: u64,
    local_generation: u64,
    first_settings: bool,
    config_error: Option<String>,
    save_error: bool,
    codex_check: CodexCheck,
    ollama_busy: bool,
    last_ollama: Option<(OllamaStatus, DateTime<Utc>)>,
    last_ok: Option<DateTime<Utc>>,
    popup: Option<Id>,
    config: Config,
    /// Handle used to save the configuration. `None` if it could not be opened.
    config_handler: Option<cosmic_config::Config>,
    /// Shared with the blocking task that reads the sources. It keeps the
    /// incremental state of the Claude Code log reader between readings.
    collector: Arc<Mutex<Collector>>,
    /// Latest reading. `None` until the first one completes.
    snapshot: Option<Snapshot>,
    rolling: Vec<ModelUsage>,
    /// A reading is in progress: ticks are skipped meanwhile.
    refreshing: bool,
    collection_failed: bool,
    /// Models installed in Ollama. `None` until the first listing succeeds;
    /// the last known list is kept when Ollama stops answering.
    installed: Option<Vec<InstalledModel>>,
    /// A listing is in progress.
    listing: bool,
    listed_at: Option<Instant>,
    settings_stamp: Option<controls::SettingsStamp>,
    cache_times: [Option<DateTime<Utc>>; 2],
    manual_refresh: Option<RefreshState>,
    refresh_again: bool,
    /// Load or unload in progress, by model name.
    pending: BTreeMap<String, Action>,
    /// Last failed action: model name and reason.
    ollama_failure: Option<(String, Failure, Instant)>,
    /// "Hold to unload" gesture in progress.
    hold: HoldState,
    enter_released: bool,
    /// Provider icons (user's files or embedded ones), read at start and
    /// when the popup opens.
    provider_icons: Vec<(IconId, widget::icon::Handle)>,
}

#[derive(Debug, Clone)]
pub enum Message {
    TogglePopup,
    NotificationDone(u64, Option<alerts::AlertResult>),
    PopupClosed(Id),
    Tick,
    Refreshed(
        u64,
        Option<Box<Snapshot>>,
        Vec<ModelUsage>,
        Sensors,
        [Option<DateTime<Utc>>; 2],
        bool,
    ),
    CodexPolled(u64, Option<(String, bool)>, Option<DateTime<Utc>>),
    Local(u64, OllamaStatus),
    RemoteRead(u64, remote_ui::Reading),
    RemoteName(String),
    RemoteUrl(String),
    RemoteEnabled,
    RemoteSave,
    ExtraRead(u64, ExtraSource, Option<collector::extra::PollReport>),
    RetryExtra(ExtraSource),
    Discover,
    FoldSettings(SettingsFold),
    Discovered(Option<Box<collector::discovery::Report>>),
    Surface(cosmic::surface::Action<Message>),
    Show(Page),
    History(history::Action),
    HistoryDone(Result<Box<history::View>, history::Failure>, bool),
    Export(history::export::Format),
    ExportDone(Result<std::path::PathBuf, history::Failure>),
    HistoryFilter(history::Query),
    HistoryModel(String),
    HistoryDetails((String, u32)),
    HistoryConfirm(Option<history::Action>),
    GpuDetails,
    LocalDetails,
    /// New order of the entries listed on the edit page.
    Reorder(Vec<HomeItem>),
    Grab(HomeItem),
    MoveGrabbed(isize),
    OpenUsage(ProviderId),
    InspectModel(String),
    Metadata(u64, String, Option<Architecture>),
    Context(Option<u32>),
    Retain(Retention),
    ApplyModel(bool),
    Inventory,
    LmInventory,
    Status(controls::StatusItem),
    Rules,
    ClaudeHelp,
    CopyClaudeSetup,
    Sources(collector::Config),
    Preferences(Settings),
    Rule(String, bool, bool),
    Retry,
    UpdateConfig(Config),
    ToggleFold(Fold),
    InstalledListed(u64, Option<Vec<InstalledModel>>),
    OllamaAction(String, Action),
    DismissOllamaFailure,
    OllamaActionDone(u64, String, Action, Result<(), Failure>),
    HoldDown(String),
    HoldActivate(String),
    HoldLeave,
    HoldTick,
    EnterReleased(Id),
}

impl AppModel {
    fn view_now(&self) -> DateTime<Utc> {
        #[cfg(test)]
        if let Some(snapshot) = &self.snapshot {
            return snapshot.taken_at;
        }
        Utc::now()
    }

    /// The panel shows the most constrained fresh quota or a local reading.
    fn panel_view(&self, theme: &cosmic::Theme) -> Element<'_, Message> {
        let applet = &self.core.applet;
        let mut handle = widget::icon::from_svg_bytes(PANEL_ICON);
        handle.symbolic = true;
        let Some(s) = self.snapshot.as_ref() else {
            return applet
                .icon_button_from_handle(handle)
                .on_press(Message::TogglePopup)
                .into();
        };
        self.panel(s, handle, theme)
    }

    fn apply_preferences(&mut self, settings: Settings) {
        // Laying out the home page must not interrupt a sustained alert.
        if !self.preferences.same_behavior(settings) {
            self.alerts.pause();
        }
        self.preferences = settings;
    }
    /// The popup.
    fn popup_view(&self, theme: &cosmic::Theme) -> Element<'_, Message> {
        let (width, height) = (POPUP_SIZE.0 as f32, POPUP_SIZE.1 as f32);
        let body = self.page_view(theme);
        let content = widget::scrollable(widget::container(body).width(Length::Fill).padding(
            cosmic::iced::Padding {
                left: CLICKABLE_ROW_INSET,
                right: 16.,
                ..Default::default()
            },
        ))
        .id(BODY)
        .height(Length::Shrink);
        // A short menu leaves transparent space in the fixed surface.
        // Clicks there dismiss the popup, clicks inside stay with the page.
        let popup = self
            .core
            .applet
            .popup_container(cosmic::iced::widget::opaque(
                widget::container(
                    widget::Column::new()
                        .spacing(10)
                        .push(
                            widget::container(self.nav_header()).padding(cosmic::iced::Padding {
                                left: CLICKABLE_ROW_INSET,
                                right: 10.,
                                ..Default::default()
                            }),
                        )
                        .push_maybe(
                            self.page
                                .settings()
                                .then(|| popup_inset(self.settings_tabs())),
                        )
                        .push(popup_inset(widget::divider::horizontal::default().into()))
                        .push(content),
                )
                .width(Length::Fixed(width))
                .max_height(height)
                .padding(cosmic::iced::Padding {
                    top: 10.,
                    bottom: 12.,
                    left: 16. - CLICKABLE_ROW_INSET,
                    right: 6.,
                }),
            ))
            .limits(
                Limits::NONE
                    .min_width(width)
                    .max_width(width)
                    .min_height(height)
                    .max_height(height),
            );
        widget::mouse_area(popup)
            .on_press(Message::TogglePopup)
            .into()
    }

    /// Reads every source on a blocking thread: the Ollama request and the
    /// file reads must not stall the interface.
    fn refresh(&mut self, notify: bool) -> Task<cosmic::Action<Message>> {
        if self.refreshing {
            return Task::none();
        }
        self.refreshing = true;
        let diagnostics = self.page == Page::Health && self.sources.providers.claude;
        let collector = Arc::clone(&self.collector);
        let config = self.sources.clone();
        let epoch = self.generation;
        cosmic::task::future(async move {
            let reading = tokio::task::spawn_blocking(move || {
                let times = if diagnostics {
                    use collector::rate_limits::{default_api_file, default_cache_file};
                    [default_cache_file(), default_api_file()].map(|path| {
                        path.and_then(|p| std::fs::metadata(p).ok()?.modified().ok())
                            .map(DateTime::<Utc>::from)
                    })
                } else {
                    [None; 2]
                };
                let mut c = collector.lock().unwrap_or_else(|e| {
                    let mut guard = e.into_inner();
                    *guard = Collector::new();
                    collector.clear_poison();
                    guard
                });
                c.set_config(config);
                let snapshot = c.snapshot_without_ollama();
                let models = c.rolling_models(snapshot.taken_at);
                drop(c);
                let snapshot = Some(Box::new(snapshot));
                let sensors = snapshot
                    .iter()
                    .flat_map(|s| &s.gpus)
                    .map(|g| {
                        (
                            g.card.clone(),
                            collector::gpu::sensors(
                                std::path::Path::new(collector::gpu::DEFAULT_SYSFS_DRM),
                                &g.card,
                            ),
                        )
                    })
                    .collect();
                (snapshot, models, sensors, times)
            })
            .await;
            let (snapshot, models, sensors, times) = reading.unwrap_or_default();
            Message::Refreshed(epoch, snapshot, models, sensors, times, notify)
        })
    }

    fn poll_usage(&mut self) -> Task<cosmic::Action<Message>> {
        let d = &mut self.codex_check;
        if d.pending
            || !self.sources.online(ProviderId::Codex)
            || d.next.is_some_and(|t| t > Utc::now())
        {
            return Task::none();
        }
        d.pending = true;
        let codex = Arc::clone(&d.poller);
        let epoch = d.generation;
        cosmic::task::future(async move {
            let (out, next) = tokio::task::spawn_blocking(move || controls::poll(codex))
                .await
                .unwrap_or_else(|_| (Some((fl!("poll-failed"), false)), None));
            Message::CodexPolled(epoch, out, next)
        })
    }

    fn local_task(&mut self) -> Task<cosmic::Action<Message>> {
        if self.ollama_busy || self.listing || !self.sources.local.ollama {
            return Task::none();
        }
        self.ollama_busy = true;
        let epoch = self.local_generation;
        cosmic::task::future(async move {
            let value = tokio::task::spawn_blocking(|| {
                collector::ollama::fetch(collector::ollama::DEFAULT_BASE_URL)
            })
            .await
            .unwrap_or(OllamaStatus::Unreachable);
            Message::Local(epoch, value)
        })
    }

    fn cycle(&mut self, notify: bool) -> Task<cosmic::Action<Message>> {
        self.reload(notify);
        Task::batch([
            self.refresh(notify),
            self.poll_usage(),
            self.local_task(),
            self.remote_task(false),
            self.extra_tasks(false),
        ])
    }

    fn list_installed(&mut self) -> Task<cosmic::Action<Message>> {
        if self.listing
            || self.ollama_busy
            || !self.sources.local.ollama
            || !catalog_due(self.listed_at.map(|t| t.elapsed()), self.inventory_open)
        {
            return Task::none();
        }
        self.listing = true;
        let epoch = self.local_generation;
        cosmic::task::future(async move {
            let result = tokio::task::spawn_blocking(|| {
                collector::ollama::list_installed(collector::ollama::DEFAULT_BASE_URL)
            })
            .await;
            Message::InstalledListed(epoch, result.ok().and_then(Result::ok))
        })
    }

    /// Loads or unloads a model on a blocking thread (a load can take
    /// minutes).
    fn ollama_action(&mut self, name: String, action: Action) -> Task<cosmic::Action<Message>> {
        let unreachable = matches!(
            self.snapshot.as_ref().map(|s| &s.ollama),
            Some(OllamaStatus::Unreachable)
        );
        if !self.sources.control() || self.pending.contains_key(&name) || unreachable {
            return Task::none();
        }
        let epoch = self.local_generation;
        if action == Action::Unload
            && let Some(s) = &self.snapshot
            && let Some(g) = selected_gpu(s, &self.sources).filter(|g| valid_memory(g))
            && (0..=10).contains(&(Utc::now() - s.taken_at).num_seconds())
        {
            self.history
                .buffer
                .before(name.clone(), s.taken_at.timestamp(), g);
        }
        let (context, keep) = if self.page == Page::Model && self.model.name == name {
            (self.model.context, self.model.keep)
        } else {
            (None, Retention::Server)
        };
        self.pending.insert(name.clone(), action);
        self.ollama_failure = None;
        cosmic::task::future(async move {
            let target = name.clone();
            let joined = tokio::task::spawn_blocking(move || match action {
                Action::Load => collector::ollama::preload(
                    collector::ollama::DEFAULT_BASE_URL,
                    &target,
                    context,
                    keep,
                ),
                Action::Unload => {
                    collector::ollama::unload(collector::ollama::DEFAULT_BASE_URL, &target)
                }
            })
            .await;
            let result = match joined {
                Ok(result) => result.map_err(|e| Failure::from(&e)),
                Err(e) => Err(Failure::Other(e.to_string())),
            };
            Message::OllamaActionDone(epoch, name, action, result)
        })
    }

    /// Section icons: the user's file first, then the embedded icon, then
    /// the neutral icon of the theme. A missing or unusable file gives no
    /// message. Every section gets a handle: when the theme lacks the
    /// neutral icon, libcosmic gives an empty drawing, which still takes
    /// the width of an icon once sized, so the titles stay aligned.
    fn load_provider_icons(&mut self) {
        let dir = provider_icons::icons_dir();
        self.provider_icons = IconId::ALL
            .into_iter()
            .map(|id| {
                let handle =
                    match provider_icons::source(dir.as_deref(), id, provider_icons::EMBEDDED) {
                        IconSource::Svg(icon) => {
                            let mut handle = widget::icon::from_svg_bytes(icon.bytes);
                            // A single-color drawing takes the theme color.
                            handle.symbolic = icon.symbolic;
                            handle
                        }
                        // No fallback on another name: a missing icon must
                        // leave an empty slot, not a colored look-alike.
                        IconSource::Theme(name) => widget::icon::from_name(name)
                            .size(PROVIDER_ICON_SIZE)
                            .fallback(None)
                            .handle(),
                    };
                (id, handle)
            })
            .collect();
    }

    /// Icon loaded for a section, if any.
    fn section_icon(&self, id: IconId) -> Option<widget::icon::Handle> {
        self.provider_icons
            .iter()
            .find(|(icon_id, _)| *icon_id == id)
            .map(|(_, handle)| handle.clone())
    }

    fn back_page(&self) -> Option<Page> {
        if matches!(
            self.page,
            Page::Remote | Page::ExtraDetail(_) | Page::ProviderDetail(_)
        ) {
            self.detail_back.or_else(|| self.page.parent())
        } else {
            self.page.parent()
        }
    }

    fn dismiss_popup(&mut self) {
        self.settings_fold = None;
        self.grabbed = None;
        self.detail_back = None;
        self.history.data = None;
        self.model = Default::default();
        self.history.queued = None;
        self.history.confirm = None;
        self.history.model.clear();
        self.hold.clear();
        self.page = Page::Main;
        self.expanded_status = None;
        self.manual_refresh = None;
    }

    fn save_config(&self) {
        if let Some(handler) = &self.config_handler {
            // A failed save only loses the preference at next start.
            let _ = self.config.write_entry(handler);
        }
    }
}

impl cosmic::Application for AppModel {
    type Executor = cosmic::executor::Default;
    type Flags = ();
    type Message = Message;

    const APP_ID: &'static str = "io.github.PierreSLV.Reliquat";

    fn core(&self) -> &cosmic::Core {
        &self.core
    }

    fn core_mut(&mut self) -> &mut cosmic::Core {
        &mut self.core
    }

    fn init(
        core: cosmic::Core,
        _flags: Self::Flags,
    ) -> (Self, Task<cosmic::Action<Self::Message>>) {
        let config_handler = cosmic_config::Config::new(Self::APP_ID, Config::VERSION).ok();
        let config = config_handler
            .as_ref()
            .map(|handler| match Config::get_entry(handler) {
                Ok(config) | Err((_, config)) => config,
            })
            .unwrap_or_default();
        let mut app = AppModel {
            core,
            config,
            config_handler,
            ..Default::default()
        };
        app.load_provider_icons();
        app.first_settings =
            collector::config::default_config_file().is_some_and(|path| !path.exists());
        app.preferences = Settings::load();
        app.sources = collector::Config::suspended();
        let first_reading = app.cycle(true);
        (app, first_reading)
    }

    fn on_close_requested(&self, id: Id) -> Option<Message> {
        Some(Message::PopupClosed(id))
    }

    fn view(&self) -> Element<'_, Self::Message> {
        self.panel_view(&cosmic::theme::active())
    }

    fn view_window(&self, _id: Id) -> Element<'_, Self::Message> {
        self.popup_view(&cosmic::theme::active())
    }

    fn on_escape(&mut self) -> Task<cosmic::Action<Self::Message>> {
        if self.popup.is_none() {
            return Task::none();
        }
        if self.grabbed.take().is_some() {
            return Task::none();
        }
        if self.history.confirm.take().is_some() || self.hold.needs_ticks() {
            self.hold.clear();
            return Task::none();
        }
        let message = self.back_page().map_or(Message::TogglePopup, Message::Show);
        self.update(message)
    }

    fn subscription(&self) -> Subscription<Self::Message> {
        let mut subscriptions = vec![
            cosmic::iced::time::every(Duration::from_secs(60))
                .map(|_| Message::History(history::Action::Sample)),
            cosmic::iced::time::every(REFRESH_INTERVAL).map(|_| Message::Tick),
            self.core()
                .watch_config::<Config>(Self::APP_ID)
                .map(|update| Message::UpdateConfig(update.config)),
        ];
        if self.popup.is_some() && self.sources.control() {
            use cosmic::iced::{Event, keyboard};
            subscriptions.push(cosmic::iced::event::listen_with(
                |event, _, id| match event {
                    Event::Keyboard(keyboard::Event::KeyReleased {
                        key: keyboard::Key::Named(keyboard::key::Named::Enter),
                        ..
                    }) => Some(Message::EnterReleased(id)),
                    _ => None,
                },
            ));
        }
        if self.popup.is_some() && self.grabbed.is_some() {
            use cosmic::iced::{Event, keyboard};
            subscriptions.push(cosmic::iced::event::listen_with(
                |event, _, _| match event {
                    Event::Keyboard(keyboard::Event::KeyPressed {
                        key: keyboard::Key::Named(key),
                        ..
                    }) => match key {
                        keyboard::key::Named::ArrowUp => Some(Message::MoveGrabbed(-1)),
                        keyboard::key::Named::ArrowDown => Some(Message::MoveGrabbed(1)),
                        _ => None,
                    },
                    _ => None,
                },
            ));
        }
        if self.hold.needs_ticks() {
            subscriptions.push(
                cosmic::iced::time::every(Duration::from_millis(33)).map(|_| Message::HoldTick),
            );
        }
        Subscription::batch(subscriptions)
    }

    fn update(&mut self, message: Self::Message) -> Task<cosmic::Action<Self::Message>> {
        match message {
            Message::Tick => {
                if self
                    .ollama_failure
                    .as_ref()
                    .is_some_and(|(_, _, shown)| shown.elapsed() >= Duration::from_secs(30))
                {
                    self.ollama_failure = None;
                }
                return self.cycle(true);
            }
            Message::Retry => {
                if self.page == Page::Health && self.config_error.is_none() {
                    self.refresh_again = self.refreshing;
                    self.manual_refresh = Some(RefreshState::Pending);
                    self.reload(false);
                    return Task::batch([
                        self.refresh(false),
                        self.local_task(),
                        self.remote_task(true),
                        self.extra_tasks(true),
                    ]);
                }
                return self.cycle(false);
            }
            Message::History(action) => return self.history_task(action),
            Message::HistoryDetails(key) => {
                self.history.details = if self.history.details.as_ref() == Some(&key) {
                    None
                } else {
                    Some(key)
                };
            }
            Message::HistoryFilter(query) => {
                if self.history.busy {
                    self.history.queued = Some(query);
                } else {
                    self.history.query = query;
                    self.history.model.clear();
                    return self.history_task(history::Action::Sample);
                }
            }
            Message::HistoryModel(name) => self.history.model = name,
            Message::HistoryConfirm(action) => self.history.confirm = action,
            Message::Export(format) => return self.export_task(format),
            Message::ExportDone(result) => {
                self.history.export = match result {
                    Ok(path) => history_ui::ExportState::Saved(path),
                    Err(e) => history_ui::ExportState::Failed(e),
                };
            }
            Message::HistoryDone(view, visible) => {
                self.history.error = view.as_ref().err().copied();
                let mut view = view.ok();
                self.history.forecasts = view
                    .as_mut()
                    .map(|v| std::mem::take(&mut v.forecasts))
                    .unwrap_or_default();
                self.alerts.forecasts = if self.alerts.wants_forecasts(self.preferences) {
                    self.history.forecasts.clone()
                } else {
                    Vec::new()
                };
                self.history.busy = false;
                let queued = self.history.queued.take();
                if let Some(v) = &view {
                    self.history.buffer.configure(v.prefs);
                }
                if self.popup.is_some() && self.history_visible() {
                    if self.page == Page::History
                        && let Some(query) = queued
                    {
                        self.history.query = query;
                        self.history.model.clear();
                        return self.history_task(history::Action::Sample);
                    }
                    if self.page == Page::HistoryExport
                        && self
                            .history
                            .data
                            .as_ref()
                            .zip(view.as_ref())
                            .is_some_and(|(a, b)| a.prefs == b.prefs && b.exportable())
                    {
                        return Task::none();
                    }
                    if !visible {
                        return self.history_task(history::Action::Sample);
                    }
                    if view
                        .as_ref()
                        .is_some_and(|v| self.history.query.days > v.prefs.days)
                    {
                        self.history.query.days = 7;
                        return self.history_task(history::Action::Sample);
                    }
                    if view
                        .as_ref()
                        .is_none_or(|v| !v.tokens.contains_key(&self.history.model))
                    {
                        self.history.model.clear();
                    }
                    self.history.data = view;
                }
            }
            Message::InspectModel(name) => return self.inspect_model(name),
            Message::Metadata(epoch, name, meta) => {
                if self.page == Page::Model
                    && self.local_generation == epoch
                    && self.model.name == name
                {
                    self.model.meta = meta;
                    self.model.waiting = false;
                }
            }
            Message::Context(ctx) => {
                if ctx != self.model.context {
                    self.model.applied = false;
                    self.model.context = ctx;
                }
            }
            Message::Retain(keep) => {
                if keep != self.model.keep {
                    self.model.applied = false;
                    self.model.keep = keep;
                }
            }
            Message::ApplyModel(loaded) => return self.apply_model(loaded),
            Message::GpuDetails => self.gpu_details = !self.gpu_details,
            Message::LocalDetails => {
                if let Some(snapshot) = &self.snapshot {
                    self.local_open = Some(!self.local_expanded(snapshot));
                }
            }
            Message::Reorder(items) => return self.reorder(&items),
            Message::Grab(item) => {
                self.grabbed = (self.grabbed != Some(item)).then_some(item);
            }
            Message::MoveGrabbed(step) => return self.move_grabbed(step),
            Message::LmInventory => self.lm_inventory_open = !self.lm_inventory_open,
            Message::OpenUsage(id) => {
                tokio::task::spawn_blocking(move || {
                    let _ = std::process::Command::new("/usr/bin/xdg-open")
                        .arg(home::official_usage(id))
                        .status();
                });
            }
            Message::Inventory => {
                self.hold.clear();
                self.inventory_open = !self.inventory_open;
                if self.inventory_open {
                    self.listed_at = None;
                    return self.list_installed();
                }
            }
            Message::Status(i) => {
                self.expanded_status = (self.expanded_status != Some(i)).then_some(i)
            }
            Message::Rules => self.rules_open = !self.rules_open,
            Message::ClaudeHelp => {
                let task = self.update(Message::Show(Page::Health));
                self.expanded_status = Some(controls::StatusItem::Provider(ProviderId::Claude));
                return task;
            }
            Message::CopyClaudeSetup => {
                return cosmic::iced::clipboard::write(format!(
                    "{} --setup",
                    collector::host::statusline_command()
                ));
            }
            Message::FoldSettings(fold) => {
                if self.page != fold.page() {
                    return Task::none();
                }
                if self.settings_fold == Some(fold) {
                    self.settings_fold = None;
                } else {
                    self.settings_fold = Some(fold);
                    if fold == SettingsFold::Preferences {
                        self.remote.draft = self.sources.ollama_remote.clone();
                    }
                    if fold == SettingsFold::Discovery {
                        return self.discovery_task();
                    }
                }
            }
            Message::Discover => return self.discovery_task(),
            Message::Discovered(report) => {
                self.discovery_failed = report.is_none();
                self.discovery = report;
                self.discovery_pending = false;
            }
            Message::ExtraRead(epoch, source, report) => {
                let state = &mut self.extra_sources[source.index()];
                if epoch == state.epoch {
                    state.pending = false;
                    if let Some(report) = report {
                        state.observe(report);
                    }
                }
            }
            Message::RetryExtra(source) => {
                if self.extra_sources[source.index()].last_error.is_some() {
                    return self.extra_task(source, true);
                }
            }
            Message::RemoteRead(epoch, reading) => {
                if epoch == self.remote.epoch {
                    self.remote.pending = false;
                    self.remote.reading = Some((Utc::now(), reading));
                }
            }
            Message::RemoteName(name) => self.remote.draft.name = name,
            Message::RemoteUrl(url) => self.remote.draft.url = url,
            Message::RemoteEnabled => {
                if self.config_error.is_some() {
                    return Task::none();
                }
                let mut next = self.sources.clone();
                let saved = &mut next.ollama_remote;
                if saved.enabled || remote_ui::valid_unchanged_server(saved, &self.remote.draft) {
                    saved.enabled = !saved.enabled;
                    self.remote.draft.enabled = saved.enabled;
                    return self.update(Message::Sources(next));
                }
                self.remote.draft.enabled = !self.remote.draft.enabled;
            }
            Message::RemoteSave => {
                if self.page != Page::Preferences
                    || self.settings_fold != Some(SettingsFold::Preferences)
                    || self.config_error.is_some()
                {
                    return Task::none();
                }
                let mut next = self.sources.clone();
                let mut remote = self.remote.draft.clone();
                if let Some(origin) = collector::ollama::remote_origin(&remote.url) {
                    remote.url = origin;
                } else if remote.enabled {
                    return Task::none();
                }
                remote.name = remote.name.trim().to_owned();
                self.remote.draft = remote.clone();
                next.ollama_remote = remote;
                return self.update(Message::Sources(next));
            }
            Message::Show(page) => {
                if page == Page::HistoryExport && self.history.busy {
                    return Task::none();
                }
                if page != Page::History {
                    self.history.queued = None;
                }
                self.hold.clear();
                self.grabbed = None;
                self.manual_refresh = None;
                if page != Page::Model {
                    self.model = Default::default();
                }
                if page.settings() && page == self.page {
                    return Task::none();
                }
                if matches!(
                    page,
                    Page::Remote | Page::ExtraDetail(_) | Page::ProviderDetail(_)
                ) && self.page.settings()
                {
                    self.detail_back = Some(self.page);
                } else {
                    if self.detail_back != Some(page) {
                        self.settings_fold = None;
                    }
                    self.detail_back = None;
                }
                self.page = page;
                if page == Page::HistoryExport
                    && !matches!(self.history.export, history_ui::ExportState::Writing)
                {
                    self.history.export = Default::default();
                }

                use cosmic::iced::widget::operation::{RelativeOffset, snap_to};
                let top = snap_to(BODY, RelativeOffset::START);
                self.history.confirm = None;
                if self.history_visible() {
                    if page == Page::HistoryExport && self.history.data.is_some() {
                        return top;
                    }
                    if self.history.data.is_none()
                        && !self.sources.providers.codex
                        && !self.sources.providers.claude
                    {
                        self.history.query.local = true;
                    }
                    if self.history.data.is_none()
                        && !self.sources.providers.codex
                        && self.sources.providers.claude
                    {
                        self.history.query.source = ProviderId::Claude;
                    }
                    return Task::batch([top, self.history_task(history::Action::Sample)]);
                }
                self.history.data = None;
                if page == Page::Health {
                    self.refresh_again = self.refreshing;
                    return Task::batch([top, self.refresh(false)]);
                }
                if page == Page::Remote {
                    return Task::batch([top, self.remote_task(true)]);
                }
                if page == Page::Main {
                    return Task::batch([top, self.list_installed()]);
                }
                return top;
            }
            Message::Surface(a) => return cosmic::task::message(cosmic::Action::Surface(a)),
            Message::Sources(cfg) => {
                if self.config_error.is_some() {
                    return Task::none();
                }
                self.save_error = collector::config::default_config_file()
                    .is_none_or(|p| cfg.save(&p, &self.sources).is_err());
                if !self.save_error {
                    return self.cycle(false);
                }
            }
            Message::Rule(key, thresholds, renew) => {
                let result = alerts::commit_rule(&self.alerts.rules, key, (thresholds, renew));
                self.save_error = result.is_none();
                if let Some(rules) = result {
                    self.alerts.rules = rules;
                    self.alerts.pause();
                }
            }
            Message::Preferences(settings) => {
                let result = self.preferences.commit(settings);
                self.save_error = result.is_none();
                if let Some(latest) = result {
                    self.apply_preferences(latest);
                }
            }
            Message::Local(epoch, status) => {
                self.ollama_busy = false;
                if epoch == self.local_generation {
                    self.history.buffer.observe(Utc::now().timestamp(), &status);
                    if matches!(status, OllamaStatus::Running { .. }) {
                        self.last_ok = Some(Utc::now());
                    }
                    if let Some(s) = &mut self.snapshot {
                        s.ollama = status.clone();
                    }
                    let running = matches!(status, OllamaStatus::Running { .. });
                    if !running {
                        self.listed_at = None;
                    }
                    self.last_ollama = Some((status, Utc::now()));
                    if running && self.popup.is_some() && self.page == Page::Main {
                        return self.list_installed();
                    }
                }
            }
            Message::CodexPolled(epoch, result, next) => {
                let d = &mut self.codex_check;
                d.pending = false;
                if epoch == d.generation {
                    d.next = next;
                    if let Some((msg, ok)) = result {
                        d.result = msg;
                        d.last = Some(Utc::now());
                        if ok {
                            d.success = d.last;
                            return self.refresh(false);
                        }
                    }
                }
            }
            Message::InstalledListed(epoch, list) => {
                self.listing = false;
                if epoch == self.local_generation
                    && let Some(list) = list
                {
                    self.listed_at = Some(Instant::now());
                    self.installed = Some(list);
                }
            }
            Message::DismissOllamaFailure => self.ollama_failure = None,
            Message::OllamaAction(name, action) => {
                // After a successful hold the button is still pressed: its
                // release must not reload the model.
                if action == Action::Load && self.hold.swallow_click() {
                    return Task::none();
                }
                return self.ollama_action(name, action);
            }
            Message::HoldDown(name) => {
                let unreachable = matches!(
                    self.snapshot.as_ref().map(|s| &s.ollama),
                    Some(OllamaStatus::Unreachable)
                );
                if !self.pending.contains_key(&name) && !unreachable {
                    self.hold.press_down(&name, Instant::now());
                }
            }
            Message::EnterReleased(id) => {
                if self.popup == Some(id) {
                    self.enter_released = true;
                }
            }
            Message::HoldActivate(name) => {
                // A held Enter key generates repeated presses. Require a release
                // between the two deliberate keyboard activations.
                if self.hold.is_confirming(&name, Instant::now()) && !self.enter_released {
                    return Task::none();
                }
                self.enter_released = false;
                if !self.sources.control() || self.pending.contains_key(&name) {
                    self.hold.clear();
                } else if let Outcome::Unload(n) = self.hold.activate(&name, Instant::now()) {
                    return self.ollama_action(n, Action::Unload);
                }
            }
            Message::HoldTick => {
                if let Outcome::Unload(n) = self.hold.tick(Instant::now()) {
                    return self.ollama_action(n, Action::Unload);
                }
            }
            Message::HoldLeave => self.hold.leave(),
            Message::OllamaActionDone(epoch, name, _action, result) => {
                self.pending.remove(&name);
                if epoch != self.local_generation {
                    return Task::none();
                }
                self.history
                    .buffer
                    .finish(&name, Utc::now().timestamp(), result.is_ok());
                self.listed_at = None;
                if let Err(failure) = result {
                    self.ollama_failure = Some((name, failure, Instant::now()));
                } else if self.page == Page::Model && self.model.name == name {
                    self.model.applied = true;
                    self.model.context = None;
                    self.model.keep = Retention::Server;
                }
                return Task::batch([self.refresh(false), self.local_task()]);
            }
            Message::Refreshed(epoch, reading, models, sensors, times, notify) => {
                self.refreshing = false;
                let queued = std::mem::take(&mut self.refresh_again);
                if epoch != self.generation || queued {
                    return self.refresh(false);
                }
                self.collection_failed = reading.is_none();
                self.sensors = sensors;
                self.cache_times = times;
                if matches!(self.manual_refresh, Some(RefreshState::Pending)) {
                    self.manual_refresh = Some(RefreshState::Done(reading.is_some()));
                }
                if let Some(mut s) = reading {
                    if self.sources.local.ollama {
                        s.ollama = self
                            .last_ollama
                            .as_ref()
                            .map(|(status, _)| status.clone())
                            .unwrap_or(OllamaStatus::Disabled);
                    }
                    // Rendering and manual reads never advance alert state.
                    let notification = if notify {
                        self.alerts
                            .update(&s, self.preferences, selected_gpu(&s, &self.sources))
                    } else {
                        None
                    };
                    if self.sources.local.gpu {
                        let cards = if self.sources.local.all_gpus {
                            s.gpus.as_slice()
                        } else {
                            selected_gpu(&s, &self.sources).map_or(&[][..], std::slice::from_ref)
                        };
                        for g in cards.iter().filter(|g| valid_memory(g)) {
                            let label = if s
                                .gpus
                                .iter()
                                .filter(|other| other.label() == g.label())
                                .count()
                                > 1
                            {
                                format!("{} · {}", short_gpu_name(g), g.card)
                            } else {
                                short_gpu_name(g).to_owned()
                            };
                            self.history.buffer.gpu(s.taken_at.timestamp(), g, label);
                        }
                    }
                    let first = self.snapshot.is_none();
                    self.rolling = models;
                    self.snapshot = Some(*s);
                    let history = if first {
                        self.history_task(history::Action::Sample)
                    } else {
                        Task::none()
                    };
                    let notify = notification.map_or_else(Task::none, |notification| {
                        cosmic::task::future(async move {
                            let outcome = tokio::task::spawn_blocking(move || notification.run())
                                .await
                                .ok();
                            Message::NotificationDone(epoch, outcome)
                        })
                    });
                    return Task::batch([history, notify]);
                }
            }
            Message::UpdateConfig(config) => self.config = config,
            Message::ToggleFold(fold) => {
                self.config.toggle(fold);
                self.save_config();
            }
            Message::NotificationDone(epoch, result) => {
                let open = result.as_ref().is_some_and(|r| r.open);
                self.alerts.finish(result);
                if open && self.generation == epoch {
                    return self.update(if self.popup.is_some() {
                        Message::Show(Page::Main)
                    } else {
                        Message::TogglePopup
                    });
                }
            }
            Message::TogglePopup => {
                return if let Some(p) = self.popup.take() {
                    self.dismiss_popup();
                    destroy_popup(p)
                } else {
                    let Some(parent) = self.core.main_window_id() else {
                        return Task::none();
                    };
                    let new_id = Id::unique();
                    self.popup.replace(new_id);
                    self.manual_refresh = None;
                    self.page = if std::mem::take(&mut self.first_settings) {
                        Page::Preferences
                    } else {
                        Page::Main
                    };
                    self.history.data = None;
                    self.inventory_open = false;
                    self.lm_inventory_open = false;
                    self.gpu_details = false;
                    self.local_open = None;
                    self.expanded_status = None;
                    self.rules_open = false;
                    self.history.details = None;
                    let mut popup_settings = self.core.applet.get_popup_settings(
                        parent,
                        new_id,
                        Some(POPUP_SIZE),
                        None,
                        None,
                    );
                    let (w, h) = (POPUP_SIZE.0 as f32, POPUP_SIZE.1 as f32);
                    popup_settings.positioner.size_limits = Limits::NONE
                        .min_width(w)
                        .max_width(w)
                        .min_height(h)
                        .max_height(h);
                    self.load_provider_icons();
                    let discovery = if self.discovery.is_none() {
                        self.discovery_task()
                    } else {
                        Task::none()
                    };
                    Task::batch([get_popup(popup_settings), self.cycle(false), discovery])
                };
            }
            Message::PopupClosed(id) => {
                if self.popup.as_ref() == Some(&id) {
                    self.dismiss_popup();
                    self.popup = None;
                }
            }
        }
        Task::none()
    }

    fn style(&self) -> Option<cosmic::iced::theme::Style> {
        Some(cosmic::applet::style())
    }
}

type Rows<'a> = Vec<Element<'a, Message>>;
type Text<'a> = widget::Text<'a, cosmic::Theme>;

/// Muted text: the theme text color at reduced opacity.
fn legend_style(theme: &cosmic::Theme) -> cosmic::iced::widget::text::Style {
    let mut color: Color = theme.cosmic().on_bg_color().into();
    color.a = LEGEND_ALPHA;
    cosmic::iced::widget::text::Style {
        color: Some(color),
        ..Default::default()
    }
}

/// One bar of the panel: theme color, orange or red from the thresholds,
/// over a track of the same color at reduced opacity.
fn panel_bar<'a>(
    percent: f32,
    width: f32,
    girth: f32,
    remaining: bool,
    level: Level,
    theme: &cosmic::Theme,
) -> Element<'a, Message> {
    let color = level_color(theme, level).unwrap_or_else(|| theme.cosmic().on_bg_color().into());
    let track = Color {
        a: color.a * PANEL_TRACK_ALPHA,
        ..color
    };
    widget::progress_bar::determinate_linear(
        ((if remaining { 100. - percent } else { percent }) / 100.0).clamp(0.0, 1.0),
    )
    .width(Length::Fixed(width))
    .girth(Length::Fixed(girth))
    .bar_color(color)
    .track_color(track)
    .into()
}

/// Third text level: caption, muted.
fn legend<'a>(text: impl Into<Cow<'a, str>> + 'a) -> Text<'a> {
    widget::text::caption(text).class(cosmic::theme::Text::Custom(legend_style))
}

/// Color imposed by a severity level; `None` keeps the theme color.
fn level_color(theme: &cosmic::Theme, level: Level) -> Option<Color> {
    match level {
        Level::Normal => None,
        Level::Warning => Some(theme.cosmic().warning_color().into()),
        Level::Critical => Some(theme.cosmic().destructive_color().into()),
    }
}

/// A percentage, spaced as the language does.
pub(crate) fn percent(value: f32) -> String {
    fl!("panel-percent", percent = value.round().to_string())
}

fn gpu_icon() -> widget::icon::Handle {
    let mut icon = widget::icon::from_svg_bytes(include_bytes!("../resources/gpu-symbolic.svg"));
    icon.symbolic = true;
    icon
}

fn quota_level_icon(level: Level) -> Option<widget::icon::Icon> {
    let name = match level {
        Level::Normal => return None,
        Level::Warning => "dialog-warning-symbolic",
        Level::Critical => "dialog-error-symbolic",
    };
    Some(widget::icon::from_name(name).symbolic(true).size(14).icon())
}

/// A text cell of a line: fixed width, never wrapped.
fn cell(text: Text<'_>, width: f32) -> Text<'_> {
    text.width(Length::Fixed(width)).wrapping(Wrapping::None)
}

/// A fixed-width cell aligned on the right.
fn cell_right(text: Text<'_>, width: f32) -> Text<'_> {
    cell(text, width).align_x(Horizontal::Right)
}

fn line<'a>() -> widget::Row<'a, Message, cosmic::Theme> {
    widget::Row::new().spacing(8).align_y(Alignment::Center)
}

/// Label on the left, value on the right.
fn key_value<'a>(label: String, value: String) -> Element<'a, Message> {
    line()
        .push(
            widget::text::body(label)
                .width(Length::Fill)
                .wrapping(Wrapping::WordOrGlyph),
        )
        .push(widget::text::body(value).align_x(Horizontal::Right))
        .into()
}

/// A line indented by one level.
fn sub_line<'a>() -> widget::Row<'a, Message, cosmic::Theme> {
    line().padding(cosmic::iced::Padding {
        top: 0.0,
        right: 0.0,
        bottom: 0.0,
        left: INDENT,
    })
}

/// A `key_value` line indented under the one it details.
fn sub_key_value<'a>(label: String, value: String) -> Element<'a, Message> {
    sub_line()
        .push(
            widget::text::body(label)
                .width(Length::Fill)
                .wrapping(Wrapping::WordOrGlyph),
        )
        .push(widget::text::body(value).align_x(Horizontal::Right))
        .into()
}

/// A muted line, indented under the previous one.
fn note<'a>(text: String) -> Element<'a, Message> {
    legend(text).wrapping(Wrapping::WordOrGlyph).into()
}

fn valid_memory(gpu: &GpuMemory) -> bool {
    gpu.vram_total_bytes > 0 && gpu.vram_used_bytes <= gpu.vram_total_bytes
}

fn short_gpu_name(gpu: &GpuMemory) -> &str {
    let name = gpu.label();
    name.strip_prefix("AMD Radeon ")
        .filter(|s| s.starts_with("RX "))
        .or_else(|| name.strip_prefix("AMD "))
        .or_else(|| name.strip_prefix("NVIDIA GeForce "))
        .unwrap_or(name)
}

fn gpu_rows<'a>(gpu: &GpuMemory, details: bool) -> Rows<'a> {
    if !valid_memory(gpu) {
        return vec![note(fl!("gpu-missing"))];
    }
    let sep = decimal();
    let fraction = f32::from(fmt::percent(gpu.vram_used_bytes, gpu.vram_total_bytes)) / 100.0;
    let usage = fl!(
        "gpu-usage",
        used = fmt::gib(gpu.vram_used_bytes, &sep),
        total = fmt::gib(gpu.vram_total_bytes, &sep)
    );
    let mut rows: Rows = vec![
        line()
            .push(
                widget::text::body(short_gpu_name(gpu).to_owned())
                    .width(Length::Fixed(LABEL_WIDTH))
                    .wrapping(Wrapping::WordOrGlyph),
            )
            .push(widget::progress_bar::determinate_linear(fraction).width(Length::Fill))
            .push(cell_right(widget::text::body(usage), VRAM_WIDTH))
            .into(),
    ];
    if details {
        let free = format!(
            "{} {}",
            fmt::gib(gpu.vram_total_bytes - gpu.vram_used_bytes, &sep),
            fl!("free-gib")
        );
        rows.push(
            line()
                .push(widget::space::horizontal())
                .push(legend(free))
                .into(),
        );
    }
    rows
}

/// Ollama section with the controls: loaded and installed models, each with
/// a load or unload button.
fn ollama_control_rows<'a>(
    snapshot: &Snapshot,
    app: &'a AppModel,
    theme: &cosmic::Theme,
    available: &mut usize,
) -> Rows<'a> {
    let now = app.view_now();
    let tick_now = Instant::now();
    let sep = decimal();
    let unreachable = matches!(snapshot.ollama, OllamaStatus::Unreachable);
    let cards = selected_gpu(snapshot, &app.sources).map_or(&[][..], std::slice::from_ref);
    let model_rows = ollama_control::rows(
        app.installed.as_deref(),
        &snapshot.ollama,
        &app.pending,
        cards,
    );
    let mut out: Rows<'a> = Vec::new();
    if matches!(snapshot.ollama, OllamaStatus::Disabled) {
        return vec![note(fl!("loading"))];
    }
    if unreachable {
        out.push(note(fl!("ollama-stopped")));
    } else if model_rows.is_empty() {
        // Before the first listing answers, nothing is known yet.
        out.push(note(if app.installed.is_some() {
            fl!("ollama-none-installed")
        } else {
            fl!("loading")
        }));
    }
    let idle = model_rows
        .iter()
        .filter(|m| matches!(m.state, RowState::Installed { .. }))
        .count();
    *available = idle;
    let mut listed =
        matches!(&snapshot.ollama,OllamaStatus::Running{models,..} if !models.is_empty());
    let free = ollama_control::free_vram(cards);
    for row in model_rows {
        if matches!(row.state, RowState::Installed { .. }) {
            if !listed {
                listed = true;
                out.push(disclosure(
                    line().push(widget::text::body(fl!(
                        "idle-models",
                        count = idle.to_string()
                    ))),
                    app.inventory_open,
                    Message::Inventory,
                ));
            }
            if !app.inventory_open {
                continue;
            }
        }
        let ModelRow {
            name,
            state,
            pending,
        } = row;
        let (size, expiry, estimate) = match &state {
            RowState::Loaded {
                vram_bytes,
                expires_at,
            } => {
                let expiry = match expires_at {
                    None => fl!("reset-none"),
                    Some(at) => model_ui::expiry(*at, now),
                };
                (
                    fl!("ollama-vram", size = fmt::gib(*vram_bytes, &sep)),
                    expiry,
                    None,
                )
            }
            RowState::Installed {
                size_bytes,
                exceeds_free_vram,
            } => (
                fl!("disk-size", size = fmt::gib(*size_bytes, &sep)),
                String::new(),
                exceeds_free_vram.then(|| ollama_control::estimated_vram(*size_bytes)),
            ),
        };
        let loaded = matches!(state, RowState::Loaded { .. });
        let enabled = pending.is_none() && !unreachable && app.sources.control();
        // Always three children (name, status, button) so that the pressed
        // state of the button survives the changes of the status cell.
        let status: Element<'a, Message> = if let Some(pending) = pending {
            let text = match pending {
                Action::Load => fl!("ollama-loading"),
                Action::Unload => fl!("ollama-unloading"),
            };
            legend(text).into()
        } else if let Some(progress) = app.hold.progress(&name, tick_now) {
            line()
                .push(legend(fl!("ollama-hold")))
                .push(widget::progress_bar::determinate_circular(progress).size(16.0))
                .into()
        } else if app.hold.is_confirming(&name, tick_now) {
            let mut text = legend(fl!("ollama-confirm")).wrapping(Wrapping::None);
            if let Some(color) = level_color(theme, Level::Warning) {
                text = text.class(cosmic::theme::Text::Color(color));
            }
            text.into()
        } else if !loaded {
            legend(size).into()
        } else {
            line()
                .push(cell_right(widget::text::body(size), MODEL_VRAM_WIDTH))
                .push(cell_right(legend(expiry), RESET_WIDTH))
                .into()
        };
        let button: Element<'a, Message> = if !app.sources.control() {
            widget::space::horizontal().width(Length::Fixed(0.)).into()
        } else if loaded {
            unload_button(&name, enabled)
        } else {
            let press = enabled.then(|| Message::OllamaAction(name.clone(), Action::Load));
            widget::button::icon(widget::icon::from_name("media-playback-start-symbolic"))
                .extra_small()
                .tooltip(format!("{} · {name}", fl!("ollama-load")))
                .on_press_maybe(press)
                .into()
        };
        let model_line = line()
            .push(header_button(
                line()
                    .spacing(3)
                    .push(widget::text::body(name.clone()).wrapping(Wrapping::WordOrGlyph))
                    .push(widget::icon::from_name("go-next-symbolic").size(12)),
                Message::InspectModel(name.clone()),
            ))
            .push(
                widget::container(status)
                    .width(Length::Fixed(if !loaded && pending.is_none() {
                        115.
                    } else {
                        MODEL_VRAM_WIDTH + 8.0 + RESET_WIDTH
                    }))
                    .align_x(Horizontal::Right),
            )
            .push(widget::mouse_area(button).on_exit(Message::HoldLeave));
        out.push(model_line.into());
        if let Some(estimate) = estimate
            && pending.is_none()
            && let Some(free) = free
        {
            let mut warning = legend(fl!(
                "ollama-vram-warning",
                estimate = fmt::gib(estimate, &sep),
                free = fmt::gib(free, &sep),
                margin = ollama_control::VRAM_MARGIN_PERCENT.to_string()
            ));
            if let Some(color) = level_color(theme, Level::Warning) {
                warning = warning.class(cosmic::theme::Text::Color(color));
            }
            out.push(warning.into());
        }
    }
    if let Some((name, _, _)) = &app.ollama_failure {
        out.push(app.ollama_error(name, theme));
    }
    out
}

impl AppModel {
    fn ollama_error(&self, name: &str, theme: &cosmic::Theme) -> Element<'static, Message> {
        let Some((_, error, _)) = self
            .ollama_failure
            .as_ref()
            .filter(|(target, _, _)| target == name)
        else {
            return widget::space::vertical().height(0).into();
        };
        let reason = match error {
            Failure::Unreachable => fl!("ollama-failure-unreachable"),
            Failure::Timeout => fl!("ollama-failure-timeout"),
            Failure::Other(text) => text.clone(),
        };
        let mut text =
            legend(fl!("ollama-failure", name = name, reason = reason)).width(Length::Fill);
        if let Some(color) = level_color(theme, Level::Critical) {
            text = text.class(cosmic::theme::Text::Color(color));
        }
        line()
            .push(text)
            .push(
                widget::button::icon(widget::icon::from_name("window-close-symbolic"))
                    .extra_small()
                    .tooltip(fl!("dismiss"))
                    .on_press(Message::DismissOllamaFailure),
            )
            .into()
    }
}

/// Unload button: it acts on a long press (or two Enter presses), never on
/// a simple click. It is the icon button of libcosmic rebuilt with
/// `button::custom`, because the icon builder has no `on_press_down`.
fn unload_button<'a>(name: &str, enabled: bool) -> Element<'a, Message> {
    let padding = cosmic::theme::spacing().space_xxs;
    let content = widget::icon::from_name("media-eject-symbolic").size(16);
    let mut button = widget::button::custom(
        widget::row::with_children(vec![content.into()])
            .padding(padding)
            .align_y(Alignment::Center),
    )
    .padding(0)
    .class(cosmic::theme::Button::Icon)
    .id(format!("unload-{name}").into())
    .name(format!("{} · {name}", fl!("unload-key")));
    if enabled {
        button = button
            .on_press_down(Message::HoldDown(name.to_string()))
            .on_press(Message::HoldActivate(name.to_string()));
    }
    widget::tooltip(
        button,
        widget::text(fl!("unload-key")).size(14),
        widget::tooltip::Position::Top,
    )
    .into()
}

/// Localized decimal separator.
fn decimal() -> String {
    fl!("decimal-separator")
}

/// Whole-row hit target. The arrow is always on the trailing edge.
fn disclosure<'a>(
    row: widget::Row<'a, Message, cosmic::Theme>,
    open: bool,
    msg: Message,
) -> Element<'a, Message> {
    let icon = if open {
        "go-up-symbolic"
    } else {
        "go-down-symbolic"
    };
    header_button(
        row.push(widget::space::horizontal())
            .push(widget::icon::from_name(icon).size(CHEVRON_SIZE)),
        msg,
    )
}

const CLICKABLE_ROW_INSET: f32 = 8.;

fn popup_inset(element: Element<'_, Message>) -> Element<'_, Message> {
    widget::container(element)
        .padding(cosmic::iced::Padding {
            left: CLICKABLE_ROW_INSET,
            ..Default::default()
        })
        .into()
}

fn header_button<'a>(
    row: widget::Row<'a, Message, cosmic::Theme>,
    msg: Message,
) -> Element<'a, Message> {
    let button = widget::button::custom(row)
        .class(button_style::row())
        .width(Length::Fill)
        .padding([2., CLICKABLE_ROW_INSET])
        .on_press(msg);
    // Let the hit target and its background reach into the gutters while
    // the text and chevrons keep the same alignment as the other rows.
    widget::container(button)
        .width(Length::Fill)
        .padding([0., -CLICKABLE_ROW_INSET])
        .into()
}

/// Details of one provider, shown under its quota bars.
fn provider_details_rows<'a>(snapshot: &Snapshot, id: ProviderId) -> Rows<'a> {
    let sep = decimal();
    let mut rows: Rows<'a> = Vec::new();

    if id == ProviderId::Claude {
        let claude: &ClaudeUsage = &snapshot.claude;
        if let Some(window) = &claude.current {
            rows.push(key_value(
                fl!("details-tokens"),
                fmt::tokens(window.tokens.input_output(), &sep),
            ));
            rows.push(key_value(
                fl!("details-responses"),
                window.message_count.to_string(),
            ));
            rows.push(key_value(
                fl!("details-cache"),
                fmt::tokens(window.tokens.cache(), &sep),
            ));
            rows.push(sub_key_value(
                fl!("details-cache-write"),
                fmt::tokens(window.tokens.cache_creation, &sep),
            ));
            rows.push(sub_key_value(
                fl!("details-cache-read"),
                fmt::tokens(window.tokens.cache_read, &sep),
            ));
        }
        if summary::show_today(claude) {
            rows.push(key_value(
                fl!("details-today"),
                fmt::tokens(claude.today.input_output(), &sep),
            ));
        }
    }

    rows
}

/// Given models: name, provider, input + output tokens (no cache),
/// indented under the section title.
fn model_rows<'a, 'b>(usages: impl Iterator<Item = &'b ModelUsage>) -> Rows<'a> {
    let sep = decimal();
    usages
        .map(|usage| {
            let name = if summary::model_is_unknown(usage) {
                fl!("model-unknown")
            } else {
                usage.model.clone()
            };
            sub_line()
                .push(
                    widget::text::body(name)
                        .width(Length::Fill)
                        .wrapping(Wrapping::WordOrGlyph),
                )
                .push(
                    legend(fl!(
                        "details-model-provider",
                        provider = usage.provider.display_name()
                    ))
                    .wrapping(Wrapping::None),
                )
                .push(
                    widget::text::body(fmt::tokens(usage.tokens.input_output(), &sep))
                        .wrapping(Wrapping::None),
                )
                .into()
        })
        .collect()
}

#[cfg(test)]
mod visual_tests;

#[cfg(test)]
#[test]
#[ignore = "scripts/idle.py runs in an isolated home for ten minutes"]
fn idle_profile() {
    use cosmic::Application;
    use cosmic::iced::futures::StreamExt;
    let home = std::env::var("HOME").unwrap();
    assert_eq!(std::env::var("COSMIC_IDLE_HOME").unwrap(), home);
    assert!(std::path::Path::new(&home).join(".idle-test").is_file());
    crate::i18n::init(&["en".parse().unwrap()]);
    let mut app = AppModel::default();
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_time()
        .build()
        .unwrap();
    runtime.block_on(async {
        let start = Instant::now();
        let ticks = if std::env::var_os("COSMIC_IDLE_SHORT").is_some() {
            14
        } else {
            120
        };
        for tick in 0..=ticks {
            tokio::time::sleep_until((start + Duration::from_secs(tick * 5)).into()).await;
            let mut queue = vec![Message::Tick];
            if tick > 0 && tick % 12 == 0 {
                queue.insert(0, Message::History(history::Action::Sample));
            }
            while let Some(msg) = queue.pop() {
                if let Some(mut actions) = iced_runtime::task::into_stream(app.update(msg)) {
                    while let Some(event) = actions.next().await {
                        if let iced_runtime::Action::Output(cosmic::Action::App(message)) = event {
                            if let Message::HistoryDone(view, _) = &message {
                                assert!(view.is_ok());
                            }
                            queue.push(message);
                        }
                    }
                }
            }
            assert!(app.snapshot.is_some());
        }
    });
}
