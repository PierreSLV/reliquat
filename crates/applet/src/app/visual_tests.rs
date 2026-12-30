// SPDX-License-Identifier: GPL-3.0-or-later
//! Offline popup regression tests. Run via just visual.
use super::controls::StatusItem;
use super::*;
use collector::{
    ClaudeUsage, DataSource, ModelWindow, OllamaModel, ProviderReport, ProviderUsage, TokenCounts,
};
use cosmic::Application;
use iced_runtime::{
    UserInterface,
    core::{
        Event, Pixels, Point, Rectangle, Size, clipboard, keyboard, mouse,
        renderer::{Headless, Style},
        widget::{
            Operation,
            operation::{Outcome, focusable},
        },
        window,
    },
    user_interface::Cache,
};
use std::{fs, path::Path};

const GIB: u64 = 1 << 30;
fn fixture_snapshot() -> Snapshot {
    let now = DateTime::from_timestamp(1_800_000_000, 0).unwrap();
    let ago = now - chrono::Duration::minutes(1);
    let providers = ProviderId::ALL
        .into_iter()
        .map(|id| {
            let windows = [(300, 37., 267), (10080, 21., 9720)]
                .into_iter()
                .map(|(minutes, used, left)| {
                    let claude = id == ProviderId::Claude;
                    let mut w = QuotaWindow::from_capture(
                        WindowKind::from_minutes(Some(minutes)),
                        Some(minutes),
                        used,
                        Some(now + chrono::Duration::minutes(if claude { -45 } else { left })),
                        if claude {
                            now - chrono::Duration::days(4)
                        } else {
                            ago
                        },
                        now,
                    );
                    w.origin = if claude { "statusline" } else { "session" };
                    w
                })
                .collect();
            ProviderReport {
                id,
                name: id.display_name(),
                source: DataSource::Local,
                status: ProviderStatus::Available(ProviderUsage {
                    plan: Some("plus".into()),
                    windows,
                }),
            }
        })
        .collect();
    Snapshot {
        taken_at: now,
        providers,
        ollama: OllamaStatus::Running {
            version: None,
            models: vec![],
        },
        gpus: [("card1", 16 * GIB, 3 * GIB / 2), ("card2", GIB / 2, 0)]
            .into_iter()
            .map(|(name, total, used)| GpuMemory {
                card: name.into(),
                driver: None,
                pci_id: None,
                display_name: Some(
                    if name == "card1" {
                        "AMD Radeon RX 9070 XT"
                    } else {
                        "Radeon 610M"
                    }
                    .into(),
                ),
                busy_percent: None,
                vram_used_bytes: used,
                vram_total_bytes: total,
            })
            .collect(),
        claude: ClaudeUsage {
            current: None,
            today: Default::default(),
        },
        model_window: ModelWindow {
            start: now - chrono::Duration::hours(5),
            end: now,
            estimated: true,
        },
        codex_models: [
            ("review", 513200),
            ("assistant-long-model-name-for-wrapping", 56500),
            ("mini", 3400),
        ]
        .into_iter()
        .map(|(n, input)| {
            (
                n.into(),
                TokenCounts {
                    input,
                    ..Default::default()
                },
            )
        })
        .collect(),
    }
}
fn fixture() -> AppModel {
    let s = fixture_snapshot();
    let now = s.taken_at;
    let ago = now - chrono::Duration::minutes(1);
    let mut app = AppModel {
        rolling: s.model_usage(),
        snapshot: Some(s),
        installed: Some(
            [
                ("atlas:20b", 13),
                ("embedding-long-name:4b", 2),
                ("atlas:14b", 8),
            ]
            .into_iter()
            .map(|(name, size)| InstalledModel {
                name: name.into(),
                size_bytes: size * GIB,
                parameter_size: None,
                quantization: None,
                modified_at: None,
            })
            .collect(),
        ),
        last_ok: Some(ago),
        ..Default::default()
    };
    app.load_provider_icons();
    app.sources.local.all_gpus = true;
    app.sources.codex.app_server_usage = true;
    app.codex_check.last = Some(ago);
    app.codex_check.next = Some(now + chrono::Duration::minutes(4));
    app.codex_check.success = app.codex_check.last;
    app.codex_check.result = fl!("poll-ok");
    app
}

const W: u32 = 360;
const H: u32 = 660;
struct Screen<'a> {
    out: &'a Path,
    theme: cosmic::Theme,
    scale: f32,
}
#[derive(Clone, Copy)]
enum Interaction {
    Hover,
    Focus,
}

#[derive(Clone, Copy)]
struct InteractiveCapture {
    state: Interaction,
    target: fn(&Message) -> bool,
}

type PopupUi<'a> = UserInterface<'a, Message, cosmic::Theme, cosmic::Renderer>;

fn press_enter() -> Event {
    use keyboard::key;
    let key = keyboard::Key::Named(key::Named::Enter);
    Event::Keyboard(keyboard::Event::KeyPressed {
        key: key.clone(),
        modified_key: key,
        physical_key: key::Physical::Code(key::Code::Enter),
        location: keyboard::Location::Standard,
        modifiers: keyboard::Modifiers::default(),
        text: None,
        repeat: false,
    })
}

fn focus_next(ui: &mut PopupUi<'_>, renderer: &cosmic::Renderer) {
    let mut op: Box<dyn Operation> = Box::new(focusable::focus_next());
    loop {
        ui.operate(renderer, op.as_mut());
        match op.finish() {
            Outcome::Chain(next) => op = next,
            _ => break,
        }
    }
}

fn focus_target(
    ui: &mut PopupUi<'_>,
    renderer: &mut cosmic::Renderer,
    matches: fn(&Message) -> bool,
) -> Option<Rectangle> {
    #[derive(Default)]
    struct FocusedBounds(Option<Rectangle>);

    impl Operation for FocusedBounds {
        fn focusable(
            &mut self,
            _: Option<&iced_runtime::core::widget::Id>,
            bounds: Rectangle,
            state: &mut dyn focusable::Focusable,
        ) {
            if state.is_focused() {
                self.0 = Some(bounds);
            }
        }

        fn traverse(&mut self, operate: &mut dyn FnMut(&mut dyn Operation)) {
            operate(self);
        }
    }

    let enter = [press_enter()];
    for _ in 0..32 {
        focus_next(ui, renderer);
        let mut messages = vec![];
        let _ = ui.update(
            &enter,
            mouse::Cursor::Unavailable,
            renderer,
            &mut clipboard::Null,
            &mut messages,
        );
        if messages.iter().any(matches) {
            let mut bounds = FocusedBounds::default();
            ui.operate(renderer, &mut bounds);
            return bounds.0;
        }
    }
    None
}

impl Screen<'_> {
    fn capture(
        &self,
        app: &AppModel,
        name: &str,
        scroll: bool,
        click: Option<(f32, f32)>,
    ) -> Vec<Message> {
        self.capture_with_state(app, name, scroll, click, None)
    }

    fn capture_with_state(
        &self,
        app: &AppModel,
        name: &str,
        scroll: bool,
        click: Option<(f32, f32)>,
        interaction: Option<InteractiveCapture>,
    ) -> Vec<Message> {
        let mut renderer =
            cosmic::iced::futures::executor::block_on(<cosmic::Renderer as Headless>::new(
                cosmic::font::default(),
                Pixels(14.),
                Some("tiny-skia"),
            ))
            .expect("tiny-skia");
        let panel = name.starts_with("panel-");
        let size = if !panel {
            Size::new(W as f32, H as f32)
        } else if app.core.applet.is_horizontal() {
            Size::new(260., 40.)
        } else {
            Size::new(40., 128.)
        };
        let element = if panel {
            app.panel_view(&self.theme)
        } else {
            app.popup_view(&self.theme)
        };
        let mut ui = UserInterface::build(element, size, Cache::default(), &mut renderer);
        let mut messages = vec![];
        if name == "settings-controls" {
            use iced_runtime::core::widget::operation::scrollable::{AbsoluteOffset, scroll_to};
            for offset in [0., 250., 500., 750., 1000.] {
                ui.operate(
                    &renderer,
                    &mut scroll_to(
                        BODY.into(),
                        AbsoluteOffset {
                            x: Some(0.),
                            y: Some(offset),
                        },
                    ),
                );
                for x in [32., 130., 200., 316.] {
                    for y in (105..H as i32 - 5).step_by(9) {
                        let position = Point::new(x, y as f32);
                        let events = [
                            Event::Mouse(mouse::Event::CursorMoved { position }),
                            Event::Mouse(mouse::Event::ButtonPressed(mouse::Button::Left)),
                            Event::Mouse(mouse::Event::ButtonReleased(mouse::Button::Left)),
                        ];
                        let _ = ui.update(
                            &events,
                            mouse::Cursor::Available(position),
                            &mut renderer,
                            &mut clipboard::Null,
                            &mut messages,
                        );
                    }
                }
            }
            return messages;
        }
        if scroll && click.is_some() {
            let _ = ui.update(
                &[Event::Mouse(mouse::Event::WheelScrolled {
                    delta: mouse::ScrollDelta::Lines { x: 0., y: -40. },
                })],
                mouse::Cursor::Available(Point::new(220., 200.)),
                &mut renderer,
                &mut clipboard::Null,
                &mut messages,
            );
        }
        let mut events = vec![];
        let cursor = if let Some(interaction) = interaction {
            let bounds = focus_target(&mut ui, &mut renderer, interaction.target)
                .unwrap_or_else(|| panic!("no keyboard target for {name}"));
            let position = Point::new(bounds.x + bounds.width / 2., bounds.y + bounds.height / 2.);
            assert!(
                position.x < size.width && position.y < size.height,
                "{name} target outside the popup"
            );
            match interaction.state {
                Interaction::Hover => {
                    ui.operate(&renderer, &mut focusable::unfocus());
                    // Enter locates the control and leaves it pressed. Clear
                    // that state before capturing a pointer-only hover.
                    events.push(Event::Mouse(mouse::Event::CursorLeft));
                    events.push(Event::Mouse(mouse::Event::CursorMoved { position }));
                    mouse::Cursor::Available(position)
                }
                Interaction::Focus => mouse::Cursor::Unavailable,
            }
        } else if name.starts_with("keyboard") {
            events.push(press_enter());
            if name == "keyboard-tab" {
                for _ in 0..12 {
                    focus_next(&mut ui, &renderer);
                    let _ = ui.update(
                        &events,
                        mouse::Cursor::Unavailable,
                        &mut renderer,
                        &mut clipboard::Null,
                        &mut messages,
                    );
                }
                return messages;
            }
            ui.operate(&renderer, &mut focusable::focus("unload-atlas:14b".into()));
            mouse::Cursor::Unavailable
        } else if let Some((x, y)) = click {
            let position = Point::new(x, y);
            for e in [
                mouse::Event::CursorMoved { position },
                mouse::Event::ButtonPressed(mouse::Button::Left),
                mouse::Event::ButtonReleased(mouse::Button::Left),
            ] {
                events.push(Event::Mouse(e));
            }
            mouse::Cursor::Available(position)
        } else if scroll {
            events.push(Event::Mouse(mouse::Event::WheelScrolled {
                delta: mouse::ScrollDelta::Lines { x: 0., y: -40. },
            }));
            mouse::Cursor::Available(Point::new(220., 200.))
        } else {
            mouse::Cursor::Unavailable
        };
        events.push(Event::Window(
            window::Event::RedrawRequested(Instant::now()),
        ));
        let _ = ui.update(
            &events,
            cursor,
            &mut renderer,
            &mut clipboard::Null,
            &mut messages,
        );
        if click.is_some() || name == "keyboard" {
            return messages;
        }
        let color = self.theme.cosmic().on_bg_color().into();
        let draw_style = Style {
            text_color: color,
            icon_color: color,
            scale_factor: self.scale.into(),
        };
        ui.draw(&mut renderer, &self.theme, &draw_style, cursor);
        let physical = Size::new(
            (size.width * self.scale).round() as u32,
            (size.height * self.scale).round() as u32,
        );
        let bytes = renderer.screenshot(
            physical,
            self.scale,
            if panel {
                self.theme.cosmic().background(false).base.into()
            } else {
                Color::TRANSPARENT
            },
        );
        assert!(
            bytes.as_chunks::<4>().0.iter().filter(|p| p[3] > 0).count() > 1500,
            "empty image {name}"
        );
        if interaction.is_some() {
            ui.operate(&renderer, &mut focusable::unfocus());
            ui.draw(
                &mut renderer,
                &self.theme,
                &draw_style,
                mouse::Cursor::Unavailable,
            );
            let neutral = renderer.screenshot(physical, self.scale, Color::TRANSPARENT);
            assert!(
                bytes != neutral,
                "interaction produces no visual feedback in {name}"
            );
        }
        let stride = physical.width as usize * 4;
        // Scroll the same widget tree and redraw with the cursor away. Compare
        // physical pixels, keeping the header independent from the body.
        if matches!(
            name,
            "01-main"
                | "24-mixed"
                | "75-home-normal"
                | "52-shared-age"
                | "20-fractional"
                | "09-alerts-on"
                | "34-history"
        ) {
            let _ = ui.update(
                &[Event::Mouse(mouse::Event::WheelScrolled {
                    delta: mouse::ScrollDelta::Lines { x: 0., y: -40. },
                })],
                mouse::Cursor::Available(Point::new(220., 200.)),
                &mut renderer,
                &mut clipboard::Null,
                &mut messages,
            );
            ui.draw(
                &mut renderer,
                &self.theme,
                &Style {
                    text_color: color,
                    icon_color: color,
                    scale_factor: self.scale.into(),
                },
                mouse::Cursor::Unavailable,
            );
            let after = renderer.screenshot(physical, self.scale, Color::TRANSPARENT);
            let header_height = if app.page.settings() { 95. } else { 50. };
            let header_end = (header_height * self.scale).floor() as usize * stride;
            assert!(
                bytes[..header_end] == after[..header_end],
                "header moved in {name}"
            );
            let moved = bytes[header_end..] != after[header_end..];
            assert_eq!(
                moved,
                matches!(name, "09-alerts-on" | "34-history"),
                "unexpected wheel behavior in {name}"
            );
        }
        if name == "45-codex-home" {
            // The embedded Blossom is rotationally symmetric. Its former fractional
            // viewport clipped the right lobe in the 16 px symbolic render.
            let balanced = (59..=77).any(|top| {
                let ink = |x: usize, y: usize| {
                    u32::from(
                        bytes[(top + y) * stride + (16 + x) * 4]
                            .abs_diff(bytes[(top + y) * stride + 12 * 4]),
                    )
                };
                let mut total = 0;
                let mut error = 0;
                for y in 0..16 {
                    for x in 0..16 {
                        total += ink(x, y);
                        error += ink(x, y).abs_diff(ink(15 - x, 15 - y));
                    }
                }
                total > 1000 && error * 5 < total
            });
            assert!(balanced, "clipped or unbalanced Codex symbol");
        }
        if panel {
            let bg = &bytes[..4];
            assert!(
                bytes.as_chunks::<4>().0.iter().any(|p| p != bg),
                "empty panel"
            );
            for row in bytes.chunks_exact(stride) {
                assert_eq!(&row[..4], bg, "left edge clipped in {name}");
                assert_eq!(&row[stride - 4..], bg, "right edge clipped in {name}");
            }
        }
        let height = bytes
            .chunks_exact(stride)
            .rposition(|line| line.as_chunks::<4>().0.iter().any(|p| p[3] > 0))
            .unwrap()
            + 1;
        if matches!(
            name,
            "01-main"
                | "20-fractional"
                | "24-mixed"
                | "75-home-normal"
                | "52-shared-age"
                | "44-online-home"
                | "45-codex-home"
                | "46-ollama-home"
                | "47-empty-home"
                | "15-local"
        ) {
            assert!(
                height < physical.height as usize,
                "No margin left before scrolling in {name}"
            );
        }
        let file = fs::File::create(self.out.join(format!("{name}.png"))).unwrap();
        let mut enc = png::Encoder::new(file, physical.width, height as u32);
        enc.set_color(png::ColorType::Rgba);
        enc.set_depth(png::BitDepth::Eight);
        enc.write_header()
            .unwrap()
            .write_image_data(&bytes[..height * stride])
            .unwrap();
        messages
    }
    /// One finger following `path`, then lifted.
    fn touch_drag(&self, app: &AppModel, path: &[Point]) -> Vec<Message> {
        use cosmic::iced::touch::{self, Finger};
        let mut renderer =
            cosmic::iced::futures::executor::block_on(<cosmic::Renderer as Headless>::new(
                cosmic::font::default(),
                Pixels(14.),
                Some("tiny-skia"),
            ))
            .expect("tiny-skia");
        let mut ui = UserInterface::build(
            app.popup_view(&self.theme),
            Size::new(W as f32, H as f32),
            Cache::default(),
            &mut renderer,
        );
        let id = Finger(1);
        let mut events: Vec<_> = path
            .iter()
            .enumerate()
            .map(|(i, &position)| {
                (
                    position,
                    if i == 0 {
                        touch::Event::FingerPressed { id, position }
                    } else {
                        touch::Event::FingerMoved { id, position }
                    },
                )
            })
            .collect();
        let position = *path.last().unwrap();
        // Another finger neither steals nor ends the move.
        let other = Finger(2);
        events.push((
            position,
            touch::Event::FingerLifted {
                id: other,
                position,
            },
        ));
        events.push((position, touch::Event::FingerLifted { id, position }));
        let mut messages = vec![];
        for (at, event) in events {
            let _ = ui.update(
                &[Event::Touch(event)],
                mouse::Cursor::Available(at),
                &mut renderer,
                &mut clipboard::Null,
                &mut messages,
            );
        }
        messages
    }
    /// Presses at `from`, moves to `to`, then releases there if asked to.
    /// With a name, saves the picture instead of checking the messages.
    fn drag(
        &self,
        app: &AppModel,
        name: Option<&str>,
        from: Point,
        to: Point,
        release: bool,
    ) -> Vec<Message> {
        let mut renderer =
            cosmic::iced::futures::executor::block_on(<cosmic::Renderer as Headless>::new(
                cosmic::font::default(),
                Pixels(14.),
                Some("tiny-skia"),
            ))
            .expect("tiny-skia");
        let size = Size::new(W as f32, H as f32);
        let mut ui = UserInterface::build(
            app.popup_view(&self.theme),
            size,
            Cache::default(),
            &mut renderer,
        );
        let mut messages = vec![];
        let mut steps = vec![
            (from, mouse::Event::CursorMoved { position: from }),
            (from, mouse::Event::ButtonPressed(mouse::Button::Left)),
            (to, mouse::Event::CursorMoved { position: to }),
        ];
        if release {
            steps.push((to, mouse::Event::ButtonReleased(mouse::Button::Left)));
        }
        for (at, event) in steps {
            let _ = ui.update(
                &[Event::Mouse(event)],
                mouse::Cursor::Available(at),
                &mut renderer,
                &mut clipboard::Null,
                &mut messages,
            );
        }
        if let Some(name) = name {
            let color = self.theme.cosmic().on_bg_color().into();
            ui.draw(
                &mut renderer,
                &self.theme,
                &Style {
                    text_color: color,
                    icon_color: color,
                    scale_factor: self.scale.into(),
                },
                mouse::Cursor::Available(to),
            );
            let bytes = renderer.screenshot(Size::new(W, H), 1., Color::TRANSPARENT);
            let file = fs::File::create(self.out.join(format!("{name}.png"))).unwrap();
            let mut encoder = png::Encoder::new(file, W, H);
            encoder.set_color(png::ColorType::Rgba);
            encoder.set_depth(png::BitDepth::Eight);
            encoder
                .write_header()
                .unwrap()
                .write_image_data(&bytes)
                .unwrap();
        }
        messages
    }
    fn show(&self, app: &AppModel, name: &str) {
        assert!(self.capture(app, name, false, None).is_empty());
    }
}

fn check_click(screen: &Screen<'_>, app: &AppModel, x: f32, y: f32) -> Message {
    let mut messages = screen.capture(app, "click", false, Some((x, y)));
    assert_eq!(messages.len(), 1, "click at {x},{y}: {messages:?}");
    messages.remove(0)
}

// Never dispatch a write, poll, popup creation or model command. Check the
// actual message emitted, then apply only in-memory navigation.
fn interactions(screen: &Screen<'_>) {
    assert_eq!(POPUP_SIZE, (W, H));
    let mut app = fixture();
    for (x, y, page) in [
        (328., 26., Page::Preferences),
        (180., 62., Page::Alerts),
        (290., 62., Page::Health),
        (70., 62., Page::Preferences),
    ] {
        let msg = check_click(screen, &app, x, y);
        assert!(
            matches!(msg,Message::Show(target) if target==page),
            "{msg:?}"
        );
        let _ = app.update(msg);
        assert_eq!(app.page, page);
    }
    assert!(finds_control(
        screen,
        &app,
        320.,
        110..=180,
        |msg| matches!(
            msg,
            Message::Sources(c) if !c.providers.claude && c.providers.codex
        )
    ));
    let _ = app.update(Message::Show(Page::Preferences));
    assert!(finds_control(screen, &app, 80., 300..=620, |msg| matches!(
        msg,
        Message::Show(Page::Arrange)
    )));
    assert!(finds_control(
        screen,
        &app,
        319.,
        300..=650,
        |msg| matches!(msg, Message::FoldSettings(SettingsFold::Preferences))
    ));
    let fold = Message::FoldSettings(SettingsFold::Preferences);
    let _ = app.update(fold);
    assert_eq!(app.settings_fold, Some(SettingsFold::Preferences));
    let _ = app.update(Message::Show(Page::Alerts));
    assert!(app.settings_fold.is_none());
    assert!(matches!(
        check_click(screen, &app, 319., 175.),
        Message::Preferences(Settings { codex: true, .. })
    ));
    let _ = app.update(check_click(screen, &app, 31., 25.));
    assert_eq!(app.page, Page::Main);
    assert!(finds_control(
        screen,
        &app,
        330.,
        190..=440,
        |msg| matches!(msg, Message::LocalDetails)
    ));
    app.local_open = Some(true);
    app.preferences.hidden_home[..2].fill(true);
    assert!(finds_control(
        screen,
        &app,
        330.,
        120..=350,
        |msg| matches!(msg, Message::Inventory)
    ));
}

fn extra_cases(screen: &Screen<'_>) {
    use collector::extra::{Budget, Data, Group, Limit, Model, Reading, Source};
    let mut app = fixture();
    let mut local_off = app.sources.clone();
    local_off.profile(false, false);
    app.apply_sources(local_off);
    app.rolling.clear();
    let at = app.snapshot.as_ref().unwrap().taken_at;
    let limit = |key: &str, window: &str, remaining_percent, hours| Limit {
        key: key.into(),
        window: window.into(),
        remaining_percent: Some(remaining_percent),
        unlimited: false,
        reset: Some(at + chrono::Duration::hours(hours)),
    };
    for (id, data) in [
        (
            Source::Copilot,
            Data::Quotas(vec![Group {
                name: String::new(),
                limits: vec![
                    limit("premium_interactions", "", 62., 72),
                    limit("chat", "", 80., 72),
                ],
            }]),
        ),
        (
            Source::Antigravity,
            Data::Quotas(vec![
                Group {
                    name: "Gemini".into(),
                    limits: vec![
                        limit("g-5h", "5h", 90., 2),
                        limit("g-week", "weekly", 47., 72),
                    ],
                },
                Group {
                    name: "Claude et GPT".into(),
                    limits: vec![
                        limit("cg-5h", "5h", 67., 3),
                        limit("cg-week", "weekly", 32., 120),
                    ],
                },
            ]),
        ),
        (
            Source::LmStudio,
            Data::Models(vec![Model {
                name: "atlas:14b".into(),
                quantization: Some("Q4_K_M".into()),
                size_bytes: Some(8 * GIB),
                contexts: vec![Some(8192)],
            }]),
        ),
        (
            Source::OpenRouter,
            Data::Budget(Budget {
                remaining: Some(7.5),
                limit: Some(10.),
                reset_period: Some("monthly".into()),
                spent: 16.5,
                daily: Some(0.7),
                weekly: Some(2.),
                monthly: Some(2.5),
            }),
        ),
    ] {
        id.set_enabled(&mut app.sources.extra, true);
        app.extra_sources[id.index()].reading = Some(Reading {
            at,
            result: Ok(data),
        });
    }
    app.sources.extra.antigravity_group = "Claude et GPT".into();
    screen.show(&app, "66-integrations-home");
    screen.show(&app, "82-home-integrations");
    app.page = Page::Health;
    screen.show(&app, "111-health-integrations");
    app.page = Page::Main;
    let mut clients = fixture();
    clients.sources.extra = app.sources.extra.clone();
    clients.local_open = Some(false);
    for id in Source::ALL {
        clients.extra_sources[id.index()].reading = app.extra_sources[id.index()].reading.clone();
    }
    if let OllamaStatus::Running { models, .. } = &mut clients.snapshot.as_mut().unwrap().ollama {
        models.clear();
    }
    screen.show(&clients, "112-local-clients");
    let mut open = fixture();
    open.sources = app.sources.clone();
    open.sources.extra.openrouter = false;
    open.preferences.folded = [false; 5];
    for id in Source::ALL {
        open.extra_sources[id.index()].reading = app.extra_sources[id.index()].reading.clone();
    }
    screen.show(&open, "105-integrations-open");
    arrange_scenes(screen, &open);
    let keys = screen.capture(&app, "keyboard-tab", false, None);
    for id in Source::ALL {
        assert!(
            keys.iter()
                .any(|m| matches!(m, Message::Show(Page::ExtraDetail(source)) if *source == id))
        );
    }
    app.page = Page::ExtraDetail(Source::Antigravity);
    screen.show(&app, "67-antigravity-groups");
    app.page = Page::ExtraDetail(Source::LmStudio);
    screen.show(&app, "68-lm-studio");
    app.page = Page::ExtraDetail(Source::OpenRouter);
    screen.show(&app, "69-openrouter-budget");
}

/// Every source turned on, on the page that orders them.
fn arrange_scenes(screen: &Screen<'_>, open: &AppModel) {
    let mut app = fixture();
    app.sources.extra = open.sources.extra.clone();
    app.sources.extra.openrouter = true;
    app.preferences = app.preferences.with_panel(Pin::Copilot);
    app.sources.extra.hidden[ExtraSource::Antigravity.index()] = true;
    for id in ExtraSource::ALL {
        app.extra_sources[id.index()].reading = open.extra_sources[id.index()].reading.clone();
    }
    let _ = app.update(Message::Show(Page::Arrange));
    screen.show(&app, "106-arrange");
    app.grabbed = Some(HomeItem::Codex);
    screen.show(&app, "107-arrange-keyboard");
    app.grabbed = None;

    let expected = |items: &[HomeItem], messages: &[Message]| {
        assert!(
            matches!(messages, [Message::Reorder(order)] if order == items),
            "{messages:?}"
        );
    };
    use HomeItem::*;
    // Row pitch is 32 px. Drop the first row on the third one.
    let handle = Point::new(30., 77.);
    let dropped = screen.drag(&app, None, handle, Point::new(200., 142.), true);
    expected(
        &[Codex, Copilot, Claude, Antigravity, OpenRouter, Local],
        &dropped,
    );
    // Far below the popup: last place, past the taller local group.
    let dropped = screen.drag(&app, None, handle, Point::new(30., 900.), true);
    expected(
        &[Codex, Copilot, Antigravity, OpenRouter, Local, Claude],
        &dropped,
    );
    // Too short to be a drag: the handle is a button.
    let clicked = screen.drag(&app, None, handle, Point::new(30., 79.), true);
    assert!(
        matches!(clicked[..], [Message::Grab(HomeItem::Claude)]),
        "{clicked:?}"
    );
    // Back to its place, or started on the name: nothing changes.
    for (from, to) in [
        (handle, Point::new(30., 84.)),
        (Point::new(120., 77.), Point::new(120., 200.)),
    ] {
        let messages = screen.drag(&app, None, from, to, true);
        assert!(messages.is_empty(), "{messages:?}");
    }
    let still = screen.drag(
        &app,
        Some("108-arrange-drag"),
        handle,
        Point::new(30., 130.),
        false,
    );
    assert!(still.is_empty());

    // Same route as a drop, in the disposable HOME of the gallery.
    let _ = app.update(Message::Reorder(vec![
        Local,
        Codex,
        Copilot,
        Antigravity,
        OpenRouter,
        Claude,
    ]));
    assert!(!app.save_error);
    assert_eq!(app.arranged_items()[0], Local);
    assert_eq!(Settings::load().order, app.preferences.order);
    let _ = app.update(Message::Grab(Local));
    let _ = app.update(Message::MoveGrabbed(-1));
    assert_eq!(app.arranged_items()[0], Local);
    let _ = app.update(Message::MoveGrabbed(1));
    assert_eq!(app.arranged_items()[..2], [Codex, Local]);
    app.popup = Some(Id::unique());
    let _ = app.on_escape();
    app.popup = None;
    assert!(app.grabbed.is_none());
    assert_eq!(app.page, Page::Arrange);
    let _ = app.update(Message::MoveGrabbed(1));
    assert_eq!(app.arranged_items()[..2], [Codex, Local]);
    let _ = app.update(Message::Preferences(Settings {
        order: Default::default(),
        ..app.preferences
    }));
    let keys = screen.capture(&app, "keyboard-tab", false, None);
    assert!(keys.iter().any(|m| matches!(m, Message::Grab(Claude))));
    assert!(
        keys.iter()
            .any(|m| matches!(m, Message::Preferences(p) if !p.home_visible(Pin::Claude)))
    );
    assert!(
        keys.iter()
            .any(|m| matches!(m, Message::Preferences(p) if p.panel() == Pin::Claude))
    );

    // A finger that first drifts sideways still moves the row.
    let touched = screen.touch_drag(&app, &[handle, Point::new(48., 78.), Point::new(48., 142.)]);
    expected(
        &[Codex, Copilot, Claude, Antigravity, OpenRouter, Local],
        &touched,
    );

    let mut long = fixture();
    long.sources.profile(true, false);
    long.preferences = long.preferences.toggle_fold(Codex).toggle_fold(Claude);
    let ProviderStatus::Available(usage) = &mut long.snapshot.as_mut().unwrap().providers[1].status
    else {
        unreachable!()
    };
    usage.windows[0].limit_id = "codex_a_very_long_model_limit_name".into();
    usage.windows[0].used_percent = 97.;
    screen.show(&long, "109-folded-long-limit");
    let keys = screen.capture(&long, "keyboard-tab", false, None);
    let unfold = long.preferences.toggle_fold(Codex);
    assert!(
        keys.iter()
            .any(|m| matches!(m, Message::Preferences(p) if *p == unfold))
    );
    assert!(finds_control(screen, &long, 330., 100..=140, |m| matches!(
        m,
        Message::Preferences(_)
    )));

    let mut stopped = fixture();
    stopped.sources.local.gpu = false;
    stopped.sources.providers.claude = false;
    integration_attempt(
        &mut stopped,
        ExtraSource::LmStudio,
        Err(collector::extra::Error::Unreachable),
    );
    screen.show(&stopped, "110-lm-studio-stopped");

    let mut panel = fixture();
    panel.sources.extra = app.sources.extra.clone();
    for id in ExtraSource::ALL {
        panel.extra_sources[id.index()].reading = open.extra_sources[id.index()].reading.clone();
    }
    for (pin, name) in [
        (Pin::Copilot, "panel-copilot"),
        (Pin::OpenRouter, "panel-openrouter"),
        (Pin::LmStudio, "panel-lm-studio"),
    ] {
        panel.preferences = panel.preferences.with_panel(pin);
        screen.show(&panel, name);
    }
}

fn finds_control(
    screen: &Screen<'_>,
    app: &AppModel,
    x: f32,
    ys: std::ops::RangeInclusive<u32>,
    expected: impl Fn(&Message) -> bool,
) -> bool {
    ys.step_by(8).any(|y| {
        screen
            .capture(app, "click", false, Some((x, y as f32)))
            .iter()
            .any(&expected)
    })
}

fn verify_retry_and_claude_controls(screen: &Screen<'_>, language: &str) {
    use collector::extra::{Error, Failure, PollReport};
    let mut discrepancies = Vec::new();
    let mut app = copilot_fixture();
    let source = ExtraSource::Copilot;
    let at = app.view_now();
    let retry_at = at + chrono::Duration::seconds(15);
    let epoch = app.extra_sources[source.index()].epoch;
    let report = PollReport {
        good: None,
        failure: Some(Failure {
            at,
            error: Error::Timeout,
        }),
        retry_at: Some(retry_at),
    };
    let _ = app.update(Message::ExtraRead(epoch, source, Some(report)));
    app.page = Page::ExtraDetail(source);
    let retry = |app: &AppModel| {
        finds_control(screen, app, 45., 110..=200, |msg| {
            matches!(msg, Message::RetryExtra(ExtraSource::Copilot))
        })
    };
    app.snapshot.as_mut().unwrap().taken_at = retry_at - chrono::Duration::seconds(1);
    if retry(&app) {
        discrepancies.push("Retry is active before the deadline");
    }
    app.snapshot.as_mut().unwrap().taken_at = retry_at;
    if !retry(&app) {
        discrepancies.push("Retry is still disabled at the deadline");
    }

    let mut app = fixture();
    app.page = Page::Health;
    app.expanded_status = Some(StatusItem::Provider(ProviderId::Claude));
    let copy = |app: &AppModel| {
        finds_control(screen, app, 100., 120..=390, |msg| {
            matches!(msg, Message::CopyClaudeSetup)
        })
    };
    if !copy(&app) {
        discrepancies.push("Copy is missing without a status line");
    }
    app.cache_times[0] = Some(app.view_now() - chrono::Duration::hours(1));
    if copy(&app) {
        discrepancies.push("Copy is visible with an old status line");
    }
    let snapshot = app.snapshot.as_mut().unwrap();
    let claude = snapshot
        .providers
        .iter_mut()
        .find(|r| r.id == ProviderId::Claude)
        .unwrap();
    let ProviderStatus::Available(usage) = &mut claude.status else {
        unreachable!()
    };
    for window in &mut usage.windows {
        window.captured_at = snapshot.taken_at;
        window.resets_at = Some(snapshot.taken_at + chrono::Duration::hours(1));
        window.expired = false;
    }
    app.cache_times[0] = Some(snapshot.taken_at);
    if copy(&app) {
        discrepancies.push("Copy is visible with a fresh status line");
    }

    let date = chrono::NaiveDate::from_ymd_opt(2027, 2, 13)
        .unwrap()
        .and_hms_opt(16, 25, 0)
        .unwrap()
        .and_utc();
    let expected = if language == "fr" {
        "13/02 16:25"
    } else {
        "02/13 16:25"
    };
    if extra_ui::detail_time(date) != expected {
        discrepancies.push("The integration date does not follow the current locale");
    }
    assert!(discrepancies.is_empty(), "{discrepancies:?}");
}

fn integration_audit_cases(screen: &Screen<'_>) {
    use collector::extra::Error;
    let mut app = copilot_fixture();
    integration_attempt(&mut app, ExtraSource::Copilot, Err(Error::Timeout));
    screen.show(&app, "71-integration-error");
    app.snapshot.as_mut().unwrap().taken_at += chrono::Duration::seconds(15);
    app.page = Page::ExtraDetail(ExtraSource::Copilot);
    assert!(finds_control(screen, &app, 45., 110..=170, |msg| matches!(
        msg,
        Message::RetryExtra(ExtraSource::Copilot)
    )));
    app.extra_sources[ExtraSource::Copilot.index()].pending = true;
    assert!(!finds_control(
        screen,
        &app,
        45.,
        110..=170,
        |msg| matches!(msg, Message::RetryExtra(ExtraSource::Copilot))
    ));

    integration_attempt(&mut app, ExtraSource::LmStudio, Ok(lm_studio_models()));
    integration_attempt(&mut app, ExtraSource::LmStudio, Err(Error::Unreachable));
    app.page = Page::ExtraDetail(ExtraSource::LmStudio);
    screen.show(&app, "72-lm-studio-offline");

    app = copilot_fixture();
    app.page = Page::Preferences;
    app.settings_fold = Some(SettingsFold::Preferences);
    screen.show(&app, "73-integration-only-display");
    app.page = Page::Alerts;
    screen.show(&app, "74-integration-only-alerts");
    app.sources.extra.copilot = false;
    app.sources.ollama_remote.enabled = true;
    let comparison = screen.out.join("alerts-comparison.png");
    screen.show(&app, "alerts-comparison");
    let without_integration = fs::read(&comparison).unwrap();
    fs::remove_file(comparison).unwrap();
    assert!(
        without_integration != fs::read(screen.out.join("74-integration-only-alerts.png")).unwrap(),
        "the integration-only alerts view should explain its scope"
    );

    app = copilot_fixture();
    app.page = Page::Preferences;
    assert!(finds_control(
        screen,
        &app,
        320.,
        300..=650,
        |msg| matches!(msg, Message::FoldSettings(SettingsFold::Preferences))
    ));

    app = fixture();
    app.page = Page::Preferences;
    assert!(finds_control(
        screen,
        &app,
        320.,
        120..=300,
        |msg| matches!(
            msg, Message::Sources(config) if config.providers.codex && !config.codex.app_server_usage
        )
    ));
    app.page = Page::Health;
    app.expanded_status = Some(StatusItem::Provider(ProviderId::Claude));
    assert!(finds_control(
        screen,
        &app,
        100.,
        120..=390,
        |msg| matches!(msg, Message::CopyClaudeSetup)
    ));
}

fn cases(screen: &Screen<'_>) {
    let mut home = fixture();
    let s = home.snapshot.as_ref().unwrap();
    let (id, first, week) =
        summary::focus(&s.providers, s.taken_at, Some(ProviderId::Codex)).unwrap();
    assert!(week.is_some());
    let tip = controls::session_tip(id, first, s.taken_at, home.preferences);
    assert!(
        tip.starts_with("ChatGPT")
            && tip.contains(&super::percent(37.))
            && !tip.contains(&super::percent(21.))
            && tip.lines().count() == 1
            && tip.chars().count() < 60,
        "{tip}"
    );

    for (name, hidden) in [
        ("44-online-home", [false, false, true, true]),
        ("45-codex-home", [true, false, true, true]),
        ("46-ollama-home", [true, true, true, false]),
        ("47-empty-home", [true; 4]),
    ] {
        home.preferences.hidden_home = hidden;
        screen.show(&home, name);
    }

    let mut app = fixture();
    screen.show(&app, "panel-horizontal");
    app.core.applet.anchor = cosmic::applet::cosmic_panel_config::PanelAnchor::Left;
    screen.show(&app, "panel-vertical");
    app.core.applet.anchor = cosmic::applet::cosmic_panel_config::PanelAnchor::Top;
    for (quotas, name) in [
        (PanelQuotas::Session, "panel-session"),
        (PanelQuotas::Week, "panel-week"),
    ] {
        app.preferences.panel_quotas = quotas;
        screen.show(&app, name);
    }
    app.preferences.panel_quotas = PanelQuotas::Both;
    for (bare, name) in [(false, "panel-no-text"), (true, "panel-bars")] {
        app.preferences.compact = true;
        app.preferences.bare = bare;
        screen.show(&app, name);
    }
    app.preferences.compact = false;
    app.preferences.bare = false;
    app.core.applet.anchor = cosmic::applet::cosmic_panel_config::PanelAnchor::Top;
    for (page, name) in [
        (Page::Main, "01-main"),
        (Page::Preferences, "02-settings"),
        (Page::Alerts, "05-alerts"),
        (Page::Health, "06-health"),
    ] {
        app.page = page;
        screen.show(&app, name);
    }
    app.expanded_status = Some(StatusItem::Gpu);
    screen.show(&app, "32-health-gpu");
    app.expanded_status = Some(StatusItem::Provider(ProviderId::Codex));
    screen.show(&app, "31-health-codex");
    app.expanded_status = Some(StatusItem::Provider(ProviderId::Claude));
    screen.show(&app, "07-health-claude");
    app.page = Page::Preferences;
    app.settings_fold = Some(SettingsFold::Preferences);
    screen.capture(&app, "08-sources-bottom", true, None);
    app.settings_fold = None;
    let mut discovery = fixture();
    discovery.page = Page::Health;
    discovery.settings_fold = Some(SettingsFold::Discovery);
    use collector::discovery::{BinaryLocation, Report, Tool};
    let previous = discovery.sources.clone();
    let _ = discovery.update(Message::Discovered(Some(Box::new(Report {
        claude: Tool {
            binary: Some(BinaryLocation::UserDirectory),
            ..Default::default()
        },
        claude_cache: true,
        codex: Tool {
            binary: Some(BinaryLocation::UserDirectory),
            ..Default::default()
        },
        codex_sessions: true,
        copilot: Tool {
            launcher: true,
            ..Default::default()
        },
        ollama_unit: true,
        ..Default::default()
    }))));
    assert_eq!(discovery.sources, previous);
    screen.capture(&discovery, "70-discovery", true, None);
    app.page = Page::Alerts;
    app.preferences.codex = true;
    app.preferences.renew = true;
    app.settings_fold = Some(SettingsFold::Alerts);
    app.rules_open = true;
    screen.show(&app, "09-alerts-on");
    screen.capture(&app, "10-alerts-bottom", true, None);
    app.preferences.predictive = true;
    app.history.buffer.prefs.since = 1;
    screen.capture(&app, "56-forecast", true, None);
    app.preferences.predictive = false;
    app.history.buffer.prefs.since = 0;
    app.page = Page::Main;
    app.local_open = Some(true);
    assert!(finds_control(
        screen,
        &app,
        330.,
        170..=465,
        |msg| matches!(msg, Message::GpuDetails)
    ));
    app.gpu_details = true;
    screen.capture(&app, "23-gpu", true, None);
    app.gpu_details = false;
    app.inventory_open = true;
    screen.capture(&app, "11-inventory", true, None);
    app.inventory_open = false;
    app.config.models_open = true;
    app.page = Page::History;
    app.history.data = Some(Box::default());
    screen.capture(&app, "12-tokens", true, None);
    let mut mixed = fixture();
    let snapshot = mixed.snapshot.as_mut().unwrap();
    for report in &mut snapshot.providers {
        if let ProviderStatus::Available(u) = &mut report.status {
            for w in &mut u.windows {
                w.expired = false;
                w.used_percent = 32.;
                w.captured_at = snapshot.taken_at;
                w.resets_at = Some(snapshot.taken_at + chrono::Duration::hours(2));
            }
        }
    }
    for id in ProviderId::ALL {
        assert!(provider_details_rows(mixed.snapshot.as_ref().unwrap(), id).is_empty());
    }
    screen.show(&mixed, "24-mixed");
    let mut aged = fixture();
    aged.sources.local.all_gpus = false;
    let s = aged.snapshot.as_mut().unwrap();
    for report in &mut s.providers {
        if report.id == ProviderId::Claude
            && let ProviderStatus::Available(u) = &mut report.status
        {
            for w in &mut u.windows {
                w.expired = false;
                w.captured_at = s.taken_at - chrono::Duration::minutes(416);
                w.resets_at = None;
                w.used_percent = if w.kind == WindowKind::Session {
                    0.
                } else {
                    2.
                };
            }
        }
    }
    screen.show(&aged, "52-shared-age");
    let mut online = fixture();
    online.sources.profile(true, false);
    let s = online.snapshot.as_mut().unwrap();
    s.gpus.clear();
    s.ollama = OllamaStatus::Disabled;
    if let ProviderStatus::Available(u) = &mut s
        .providers
        .iter_mut()
        .find(|p| p.id == ProviderId::Codex)
        .unwrap()
        .status
    {
        u.windows[0].used_percent = 92.;
        u.windows[1].used_percent = 78.;
    }
    screen.show(&online, "13-critical");
    online.preferences.remaining = true;
    online.preferences.clock = true;
    screen.show(&online, "14-remaining");
    online.preferences = Settings::default();
    let s = online.snapshot.as_mut().unwrap();
    s.providers.retain(|p| p.id == ProviderId::Codex);
    let ProviderStatus::Available(u) = &mut s.providers[0].status else {
        unreachable!()
    };
    u.plan = Some("free".into());
    u.windows = vec![QuotaWindow::from_capture(
        WindowKind::Monthly,
        Some(43200),
        98.,
        Some(s.taken_at + chrono::Duration::days(9)),
        s.taken_at,
        s.taken_at,
    )];
    screen.show(&online, "21-monthly");
    let mut stale = fixture();
    let s = stale.snapshot.as_mut().unwrap();
    let ProviderStatus::Available(u) = &mut s
        .providers
        .iter_mut()
        .find(|p| p.id == ProviderId::Codex)
        .unwrap()
        .status
    else {
        unreachable!()
    };
    u.windows[1].captured_at = s.taken_at - chrono::Duration::hours(4);
    screen.show(&stale, "22-stale-week");
    stale.page = Page::Health;
    stale.expanded_status = Some(StatusItem::Provider(ProviderId::Codex));
    screen.show(&stale, "27-partial");
    stale.expanded_status = None;
    stale.manual_refresh = Some(RefreshState::Done(true));
    screen.show(&stale, "28-refresh");
    stale.page = Page::Preferences;
    stale.settings_fold = Some(SettingsFold::Preferences);
    stale.preferences.combined = true;
    screen.capture(&stale, "29-preview", true, None);
    let mut local = fixture();
    local.sources.profile(false, true);
    let s = local.snapshot.as_mut().unwrap();
    s.providers.clear();
    s.codex_models.clear();
    local.rolling.clear();
    s.ollama = OllamaStatus::Running {
        version: None,
        models: vec![OllamaModel {
            name: "atlas:14b".into(),
            size_bytes: 8 * GIB,
            size_vram_bytes: 7 * GIB,
            expires_at: Some(s.taken_at + chrono::Duration::minutes(12)),
            context_length: None,
            parameter_size: None,
            quantization: None,
        }],
    };
    s.gpus[0].vram_used_bytes = 9 * GIB;
    let snapshot = mixed.snapshot.as_mut().unwrap();
    snapshot.ollama = s.ollama.clone();
    for report in &mut snapshot.providers {
        if let ProviderStatus::Available(u) = &mut report.status {
            u.windows[0].used_percent = 92.;
        }
    }
    mixed.preferences.remaining = true;
    screen.show(&mixed, "25-loaded-critical");
    mixed.preferences.hidden_home = [true, true, true, false];
    screen.show(&mixed, "26-ollama-focused");
    screen.show(&local, "15-local");
    assert!(finds_control(
        screen,
        &local,
        41.,
        140..=295,
        |msg| matches!(msg, Message::InspectModel(name) if name == "atlas:14b")
    ));
    local.sources.local.all_gpus = false;
    local.gpu_details = true;
    let card = local.snapshot.as_ref().unwrap().gpus[0].card.clone();
    local.snapshot.as_mut().unwrap().gpus[0].busy_percent = Some(73);
    local.sensors.insert(
        card,
        collector::gpu::Sensors {
            celsius: Some(54),
            watts: Some(184),
        },
    );
    screen.show(&local, "57-sensors");
    local.sources.local.all_gpus = true;
    local.gpu_details = false;
    local.page = Page::Model;
    local.model.name = "atlas:14b".into();
    local.model.meta = Some(Architecture {
        kv_bytes: Some(163840),
        max_context: Some(40960),
        ..Default::default()
    });
    if let OllamaStatus::Running { models, .. } = &mut local.snapshot.as_mut().unwrap().ollama {
        models[0].context_length = Some(8192);
        models[0].quantization = Some("Q4_K_M".into());
    }
    local.model.keep = Retention::Thirty;
    local.model.applied = true;
    screen.show(&local, "58-running");
    local.model.applied = false;
    local.sources.local.read_only = true;
    screen.show(&local, "59-inspect");
    local.popup = Some(Id::unique());
    let _ = local.update(Message::ApplyModel(true));
    assert!(local.pending.is_empty());
    local.popup = None;
    local.sources.local.read_only = false;
    local.page = Page::Main;
    local.model = Default::default();
    let mut plan = fixture();
    plan.page = Page::Model;
    plan.model.name = "atlas:20b".into();
    plan.model.meta = Some(Architecture {
        kv_bytes: Some(49152),
        max_context: Some(131072),
        ..Default::default()
    });
    let installed = &mut plan.installed.as_mut().unwrap()[0];
    installed.size_bytes = 126 * GIB / 10;
    installed.parameter_size = Some("20B".into());
    installed.quantization = Some("MXFP4".into());
    plan.model.context = Some(32768);
    screen.show(&plan, "60-context");
    plan.model.context = Some(4096);
    screen.show(&plan, "61-fit");
    let mut remote = fixture();
    remote.sources.ollama_remote = collector::config::RemoteOllama {
        enabled: true,
        name: "Atelier".into(),
        url: "http://ollama.lan:11434".into(),
    };
    remote.remote.reading = Some((remote.snapshot.as_ref().unwrap().taken_at,
        Ok(collector::ollama::parse_ps(r#"{"models":[{"name":"atlas:14b","size":10066329600,"size_vram":7516192768,"context_length":8192}]}"#).unwrap())));
    screen.show(&remote, "62-remote-home");
    remote.page = Page::Remote;
    screen.show(&remote, "63-remote-details");
    remote.page = Page::Preferences;
    remote.settings_fold = Some(SettingsFold::Preferences);
    remote.remote.draft = remote.sources.ollama_remote.clone();
    screen.capture(&remote, "64-remote-settings", true, None);
    remote.page = Page::Remote;
    remote.remote.reading.as_mut().unwrap().1 = Err(collector::ollama::RemoteError::Connection);
    screen.show(&remote, "65-remote-offline");
    extra_cases(screen);
    integration_audit_cases(screen);
    assert!(matches!(
        check_click(screen, &plan, 33., 183.),
        Message::Context(None)
    ));
    plan.popup = Some(Id::unique());
    let _ = plan.update(Message::ApplyModel(true));
    assert!(plan.pending.is_empty());
    let _ = plan.update(Message::ApplyModel(false));
    assert_eq!(plan.pending.get("atlas:20b"), Some(&Action::Load));
    let keyboard = screen.capture(&local, "keyboard", false, None);
    assert!(
        matches!(&keyboard[..],[Message::HoldActivate(n)] if n=="atlas:14b"),
        "{keyboard:?}"
    );
    let _ = local.update(keyboard[0].clone());
    let _ = local.update(keyboard[0].clone());
    assert!(local.pending.is_empty());
    assert!(local.hold.is_confirming("atlas:14b", Instant::now()));
    screen.show(&local, "30-confirm");
    local.popup = Some(Id::unique());
    let _ = local.update(Message::EnterReleased(local.popup.unwrap()));
    let _ = local.update(keyboard[0].clone());
    assert_eq!(local.pending.get("atlas:14b"), Some(&Action::Unload));
    local.pending.clear();
    local.popup = None;
    local.hold.clear();
    let y = (145..=295)
        .step_by(5)
        .find(|y| {
            screen
                .capture(&local, "click", false, Some((322., *y as f32)))
                .iter()
                .any(|m| matches!(m, Message::HoldDown(_)))
        })
        .expect("visible Ollama unload control") as f32;
    let press = screen.capture(&local, "click", false, Some((322., y)));
    assert!(
        press.iter().any(|m| matches!(m, Message::HoldDown(_))),
        "{press:?}"
    );
    assert!(!press.iter().any(|m| matches!(m, Message::OllamaAction(..))));
    local.sources.local.read_only = true;
    screen.show(&local, "16-read-only");
    assert!(screen.capture(&local, "keyboard", false, None).is_empty());
    // There must be no unload action at the previous button location.
    assert!(
        screen
            .capture(&local, "click", false, Some((322., y)))
            .is_empty()
    );
    let s = local.snapshot.as_mut().unwrap();
    s.ollama = OllamaStatus::Unreachable;
    s.gpus.clear();
    local.installed = None;
    screen.show(&local, "17-offline");
    local.sources.profile(false, false);
    screen.show(&local, "18-empty");
    local.config_error = Some("TOML 3:5".into());
    screen.show(&local, "19-invalid");
    history_cases(screen);
}

fn check_forecast_notifications() {
    let mut snapshot = fixture_snapshot();
    let ProviderStatus::Available(initial) = &mut snapshot.providers[1].status else {
        unreachable!()
    };
    initial.windows[1].resets_at = Some(snapshot.taken_at + chrono::Duration::hours(143));
    let mut cfg = Settings {
        codex: true,
        ..Default::default()
    };
    assert!(!cfg.predictive);
    let mut alerts = Alerts::default();
    assert!(alerts.observe(&snapshot, cfg, None).is_empty());
    snapshot.taken_at += chrono::Duration::seconds(5);
    let r = snapshot
        .providers
        .iter_mut()
        .find(|r| r.id == ProviderId::Codex)
        .unwrap();
    let ProviderStatus::Available(u) = &mut r.status else {
        unreachable!()
    };
    let w = &mut u.windows[1];
    w.captured_at = snapshot.taken_at;
    let key = format!("codex:{}:10080", w.limit_id);
    let reset = w.resets_at.unwrap().timestamp();
    alerts.forecasts.push(history::Forecast {
        key: key.clone(),
        at: w.captured_at,
        end: w.resets_at.unwrap().timestamp(),
        used: f64::from(w.used_percent),
        hours: (4, 7),
    });
    assert!(alerts.observe(&snapshot, cfg, None).is_empty());
    assert!(alerts.observe(&snapshot, cfg, None).is_empty());
    cfg.predictive = true;
    alerts.rules.insert(key.clone(), (false, true));
    assert!(alerts.observe(&snapshot, cfg, None).is_empty());
    alerts.rules.remove(&key);
    cfg.until = snapshot.taken_at.timestamp() + 60;
    assert!(alerts.observe(&snapshot, cfg, None).is_empty());
    cfg.until = 0;
    cfg.weekly = false;
    assert!(alerts.observe(&snapshot, cfg, None).is_empty());
    cfg.weekly = true;
    alerts.forecasts[0].at += chrono::Duration::milliseconds(1);
    assert!(alerts.observe(&snapshot, cfg, None).is_empty());
    alerts.forecasts[0].at -= chrono::Duration::milliseconds(1);
    let events = alerts.observe(&snapshot, cfg, None);
    assert_eq!(events.len(), 1);
    assert!(events[0].contains("4–7 h") && events[0].contains("ChatGPT"));
    assert!(alerts.observe(&snapshot, cfg, None).is_empty());
    alerts.pause();
    assert!(alerts.observe(&snapshot, cfg, None).is_empty());
    let mut resumed = Alerts::default();
    let mut old = snapshot.clone();
    old.taken_at -= chrono::Duration::minutes(2);
    for report in &mut old.providers {
        if let ProviderStatus::Available(u) = &mut report.status {
            for w in &mut u.windows {
                w.captured_at = old.taken_at;
            }
        }
    }
    assert!(resumed.observe(&old, cfg, None).is_empty());
    resumed.forecasts.push(history::Forecast {
        key,
        at: snapshot.taken_at,
        end: reset,
        used: 21.,
        hours: (4, 7),
    });
    assert!(resumed.observe(&snapshot, cfg, None).is_empty());
    assert!(resumed.observe(&snapshot, cfg, None).is_empty());
}

fn stale_details_cases(screen: &Screen<'_>) {
    for (id, cli, scene) in [
        (ProviderId::Claude, false, "89-stale-claude-details"),
        (ProviderId::Codex, true, "90-stale-chatgpt-cli-on"),
        (ProviderId::Codex, false, "91-stale-chatgpt-cli-off"),
    ] {
        let mut app = fixture();
        app.sources.profile(true, false);
        app.sources.providers.claude = id == ProviderId::Claude;
        app.sources.providers.codex = id == ProviderId::Codex;
        app.sources.codex.app_server_usage = cli;
        let s = app.snapshot.as_mut().unwrap();
        let report = s.providers.iter_mut().find(|r| r.id == id).unwrap();
        let ProviderStatus::Available(usage) = &mut report.status else {
            unreachable!()
        };
        for (window, (used, hours)) in usage.windows.iter_mut().zip([(32., 3), (61., 78)]) {
            window.captured_at = s.taken_at - chrono::Duration::hours(2);
            window.resets_at = Some(s.taken_at + chrono::Duration::hours(hours));
            window.used_percent = used;
            window.expired = false;
        }
        let keys = screen.capture(&app, "keyboard-tab", false, None);
        let expand = keys
            .into_iter()
            .find(|m| matches!(m, Message::Show(Page::ProviderDetail(active)) if *active == id));
        let _ = app.update(expand.expect("stale quota opens its details"));
        assert_eq!(app.page, Page::ProviderDetail(id));
        assert_eq!(
            finds_control(screen, &app, 40., 70..=320, |m| matches!(
                m,
                Message::Show(Page::Preferences)
            )),
            id == ProviderId::Codex && !cli
        );
        screen.show(&app, scene);
    }
}

fn interaction_scenes(screen: &Screen<'_>) {
    let pair = |app: &AppModel, hover, focus, target| {
        for (name, state) in [(hover, Interaction::Hover), (focus, Interaction::Focus)] {
            let messages = screen.capture_with_state(
                app,
                name,
                false,
                None,
                Some(InteractiveCapture { state, target }),
            );
            assert!(messages.is_empty());
        }
    };
    let mut settings = fixture();
    settings.page = Page::Preferences;
    pair(&settings, "93-hover-tab", "94-focus-tab", |m| {
        matches!(m, Message::Show(Page::Alerts))
    });

    let mut account = fixture();
    account.sources.profile(true, false);
    pair(
        &account,
        "95-hover-subscription",
        "96-focus-subscription",
        |m| matches!(m, Message::Show(Page::ProviderDetail(ProviderId::Claude))),
    );
    pair(&account, "103-hover-link", "104-focus-link", |m| {
        matches!(m, Message::Show(Page::ProviderDetail(ProviderId::Claude)))
    });

    let mut local = fixture();
    local.sources.profile(false, true);
    pair(&local, "97-hover-local", "98-focus-local", |m| {
        matches!(m, Message::LocalDetails)
    });
    local.local_open = Some(true);
    local.inventory_open = true;
    pair(
        &local,
        "101-hover-model",
        "102-focus-model",
        |m| matches!(m, Message::InspectModel(name) if name == "atlas:20b"),
    );

    let integration = copilot_fixture();
    pair(
        &integration,
        "99-hover-integration",
        "100-focus-integration",
        |m| matches!(m, Message::Show(Page::ExtraDetail(ExtraSource::Copilot))),
    );
}

fn orange_thresholds(screen: &Screen<'_>) {
    use cosmic::cosmic_theme::ThemeBuilder;

    let mut app = fixture();
    app.sources.profile(true, false);
    let snapshot = app.snapshot.as_mut().unwrap();
    let now = snapshot.taken_at;
    for report in &mut snapshot.providers {
        let ProviderStatus::Available(usage) = &mut report.status else {
            unreachable!()
        };
        let readings: &[f32] = if report.id == ProviderId::Claude {
            &[35., 75.]
        } else {
            &[90.]
        };
        usage.windows.truncate(readings.len());
        for (window, used) in usage.windows.iter_mut().zip(readings) {
            window.captured_at = now;
            window.resets_at = Some(now + chrono::Duration::hours(2));
            window.used_percent = *used;
            window.expired = false;
        }
    }
    let base = screen.theme.cosmic();
    let builder = if base.is_dark {
        ThemeBuilder::dark()
    } else {
        ThemeBuilder::light()
    };
    let orange = Screen {
        out: screen.out,
        theme: cosmic::Theme::custom(Arc::new(
            builder.accent(base.palette.accent_orange.color).build(),
        )),
        scale: screen.scale,
    };
    orange.show(&app, "92-orange-thresholds");
}

fn revision_scenes(screen: &Screen<'_>) {
    let mut normal = fixture();
    normal.sources.local.all_gpus = false;
    let snapshot = normal.snapshot.as_mut().unwrap();
    let now = snapshot.taken_at;
    for report in &mut snapshot.providers {
        let ProviderStatus::Available(usage) = &mut report.status else {
            unreachable!()
        };
        for (window, (used, left)) in usage.windows.iter_mut().zip([(32., 2), (58., 76)]) {
            window.captured_at = now - chrono::Duration::minutes(1);
            window.resets_at = Some(now + chrono::Duration::hours(left));
            window.expired = false;
            if report.id == ProviderId::Claude {
                window.used_percent = used;
            }
        }
    }
    screen.show(&normal, "75-home-normal");
    let keys = screen.capture(&normal, "keyboard-tab", false, None);
    assert!(keys.iter().any(|m| matches!(m, Message::LocalDetails)));
    for id in ProviderId::ALL {
        assert!(keys.iter().any(
            |m| matches!(m, Message::Preferences(p) if *p == normal.preferences.toggle_fold(
                if id == ProviderId::Claude { HomeItem::Claude } else { HomeItem::Codex }
            ))
        ));
    }

    let mut old = fixture();
    // An old but active ChatGPT week and an older Claude period that expired.
    let snapshot = old.snapshot.as_mut().unwrap();
    let ProviderStatus::Available(usage) = &mut snapshot.providers[1].status else {
        unreachable!()
    };
    usage.windows[1].captured_at = now - chrono::Duration::hours(3);
    screen.show(&old, "76-home-old");
    let keys = screen.capture(&old, "keyboard-tab", false, None);
    assert!(
        keys.iter()
            .any(|m| matches!(m, Message::Show(Page::ProviderDetail(ProviderId::Claude))))
    );
    assert!(
        keys.iter()
            .any(|m| matches!(m, Message::Show(Page::ProviderDetail(ProviderId::Codex))))
    );
    let _ = old.update(Message::Show(Page::ProviderDetail(ProviderId::Claude)));
    let keys = screen.capture(&old, "keyboard-tab", false, None);
    assert!(
        keys.iter()
            .any(|m| matches!(m, Message::OpenUsage(ProviderId::Claude)))
    );

    let mut unread = fixture();
    unread.sources.local.gpu = false;
    unread.sources.local.ollama = false;
    unread.discovery = Some(Box::new(collector::discovery::Report {
        claude_projects: true,
        codex_sessions: true,
        ..Default::default()
    }));
    for report in &mut unread.snapshot.as_mut().unwrap().providers {
        report.status = ProviderStatus::Absent;
    }
    screen.show(&unread, "77-home-unread");
    let keys = screen.capture(&unread, "keyboard-tab", false, None);
    assert!(keys.iter().any(|m| matches!(m, Message::ClaudeHelp)));
    assert!(
        keys.iter()
            .any(|m| matches!(m, Message::Show(Page::Preferences)))
    );
    unread.discovery = None;
    let keys = screen.capture(&unread, "keyboard-tab", false, None);
    assert!(!keys.iter().any(|m| matches!(
        m,
        Message::ClaudeHelp | Message::Show(Page::ProviderDetail(_))
    )));

    let mut week_only = fixture();
    week_only.sources.profile(true, false);
    week_only.sources.providers.claude = false;
    let report = &mut week_only.snapshot.as_mut().unwrap().providers[1];
    let ProviderStatus::Available(usage) = &mut report.status else {
        unreachable!()
    };
    usage.windows.retain(|w| w.kind == WindowKind::Weekly);
    screen.show(&week_only, "78-home-week-only");

    let ProviderStatus::Available(usage) = &normal.snapshot.as_ref().unwrap().providers[0].status
    else {
        unreachable!()
    };
    let week = &usage.windows[1];
    normal.history.buffer.prefs.since = now.timestamp() - 3_600;
    normal.history.forecasts = vec![history::Forecast {
        key: format!("claude:{}:10080", week.limit_id),
        at: week.captured_at,
        end: week.resets_at.unwrap().timestamp(),
        used: f64::from(week.used_percent),
        hours: (21, 40),
    }];
    screen.show(&normal, "79-home-fast-pace");

    let mut local = fixture();
    local.sources.profile(false, true);
    local.sources.local.all_gpus = false;
    assert!(!local.local_expanded(local.snapshot.as_ref().unwrap()));
    screen.show(&local, "80-local-collapsed");
    let s = local.snapshot.as_mut().unwrap();
    s.gpus[0].vram_used_bytes = 15 * GIB;
    if let OllamaStatus::Running { models, .. } = &mut s.ollama {
        models.push(OllamaModel {
            name: "atlas:14b".into(),
            size_bytes: 8 * GIB,
            size_vram_bytes: 7 * GIB,
            expires_at: Some(now + chrono::Duration::minutes(12)),
            context_length: Some(8192),
            parameter_size: None,
            quantization: None,
        });
    }
    assert!(local.local_expanded(local.snapshot.as_ref().unwrap()));
    screen.show(&local, "81-local-auto");
    local.local_open = Some(false);
    local.ollama_failure = Some(("atlas:14b".into(), Failure::Timeout, Instant::now()));
    screen.show(&local, "88-local-action-error");

    let mut tokens = fixture();
    tokens.page = Page::History;
    tokens.history.data = Some(Box::default());
    assert_eq!(tokens.history.buffer.prefs.since, 0);
    assert!(!tokens.rolling.is_empty());
    screen.show(&tokens, "83-history-off-tokens");

    let mut settings = fixture();
    settings.page = Page::Preferences;
    settings.settings_fold = Some(SettingsFold::Preferences);
    settings.sources.local.gpu = false;
    settings.sources.ollama_remote.enabled = true;
    settings.sources.ollama_remote.url = "http://ollama.lan:11434".into();
    settings.remote.reading = Some((now, Err(collector::ollama::RemoteError::Connection)));
    settings.remote.draft = settings.sources.ollama_remote.clone();
    screen.capture(&settings, "84-advanced-sources", true, None);
    settings.page = Page::Alerts;
    settings.settings_fold = Some(SettingsFold::Alerts);
    settings.preferences.codex = true;
    settings.preferences.predictive = true;
    screen.capture(&settings, "86-advanced-alerts", true, None);
    settings.page = Page::Health;
    settings.settings_fold = Some(SettingsFold::Discovery);
    let _ = settings.update(Message::Discovered(None));
    assert!(settings.discovery_failed);
    let keys = screen.capture(&settings, "keyboard-tab", false, None);
    assert!(
        keys.iter()
            .any(|m| matches!(m, Message::FoldSettings(SettingsFold::Discovery)))
    );
    assert!(keys.iter().any(|m| matches!(m, Message::Discover)));
    screen.show(&settings, "87-advanced-diagnostics");
    check_advanced_controls(screen);
}

fn check_advanced_controls(screen: &Screen<'_>) {
    let mut app = fixture();
    app.page = Page::Preferences;
    let visible = screen.capture(&app, "settings-controls", false, None);
    assert!(
        visible
            .iter()
            .any(|m| matches!(m, Message::FoldSettings(SettingsFold::Preferences)))
    );
    assert!(!visible.iter().any(|m| matches!(m, Message::RemoteEnabled)));
    assert!(
        visible
            .iter()
            .any(|m| matches!(m, Message::Show(Page::Arrange)))
    );
    assert!(visible.iter().any(|m| matches!(
        m,
        Message::Preferences(Settings {
            compact: true,
            bare: true,
            ..
        })
    )));
    assert!(visible.iter().any(|m| matches!(
        m,
        Message::Preferences(Settings {
            panel_quotas: PanelQuotas::Session,
            ..
        })
    )));
    let _ = app.update(Message::FoldSettings(SettingsFold::Preferences));
    app.remote.draft.name = "Atelier".into();
    let controls = screen.capture(&app, "settings-controls", false, None);
    let source_changed = |expected: &collector::Config| {
        controls
            .iter()
            .any(|m| matches!(m, Message::Sources(cfg) if cfg == expected))
    };
    let mut cfg = app.sources.clone();
    cfg.local.read_only = !cfg.local.read_only;
    assert!(source_changed(&cfg));
    cfg = app.sources.clone();
    cfg.local.all_gpus = !cfg.local.all_gpus;
    assert!(source_changed(&cfg));
    cfg = app.sources.clone();
    cfg.local.card = "card2".into();
    assert!(source_changed(&cfg));
    assert!(controls.iter().any(|m| matches!(m, Message::RemoteEnabled)));
    assert!(controls.iter().any(|m| matches!(m, Message::RemoteSave)));

    let expected = Settings {
        combined: true,
        ..app.preferences
    };
    assert!(
        controls
            .iter()
            .any(|m| matches!(m, Message::Preferences(p) if *p == expected))
    );

    let _ = app.update(Message::Show(Page::Alerts));
    app.preferences.codex = true;
    app.preferences.renew = true;
    let pref = app.preferences;
    let visible = screen.capture(&app, "settings-controls", false, None);
    assert!(
        visible
            .iter()
            .any(|m| matches!(m, Message::Preferences(Settings { warn: 80, .. })))
    );
    assert!(
        !visible
            .iter()
            .any(|m| matches!(m, Message::Preferences(Settings { session: false, .. })))
    );
    let _ = app.update(Message::FoldSettings(SettingsFold::Alerts));
    let _ = app.update(Message::Rules);
    let controls = screen.capture(&app, "settings-controls", false, None);
    for expected in [
        Settings {
            session: false,
            ..pref
        },
        Settings {
            weekly: false,
            ..pref
        },
        Settings {
            other: false,
            ..pref
        },
        Settings {
            renew: false,
            ..pref
        },
        Settings {
            predictive: true,
            ..pref
        },
    ] {
        assert!(
            controls
                .iter()
                .any(|m| matches!(m, Message::Preferences(p) if *p == expected)),
            "{expected:?}"
        );
    }
    assert!(
        controls
            .iter()
            .any(|m| matches!(m, Message::Rule(_, false, true)))
    );
    assert!(
        controls
            .iter()
            .any(|m| matches!(m, Message::Rule(_, true, false)))
    );
}

#[test]
#[ignore = "run with just visual in an isolated environment"]
fn popup_gallery() {
    let out = std::env::var("COSMIC_VISUAL_OUT").unwrap();
    let out = Path::new(&out);
    fs::create_dir_all(out).unwrap();
    let lang = std::env::var("COSMIC_VISUAL_LANG").unwrap_or_else(|_| "fr".into());
    crate::i18n::init(&[lang.parse().unwrap()]);
    assert_eq!(
        fmt::forecast_range((21, 40), &fl!("unit-day")),
        if lang == "fr" { "1–2 j" } else { "1–2 d" }
    );
    cosmic::icon_theme::set_default("Cosmic");
    check_forecast_notifications();
    for _panel in 0..2 {
        let mut app = fixture();
        let snapshot = app.snapshot.as_mut().unwrap();
        let settings = Settings {
            codex: true,
            ..Default::default()
        };
        let Some(report) = snapshot
            .providers
            .iter_mut()
            .find(|r| r.id == ProviderId::Codex)
        else {
            unreachable!()
        };
        let ProviderStatus::Available(u) = &mut report.status else {
            unreachable!()
        };
        let key = format!("{}:{}:300", ProviderId::Codex.key(), u.windows[0].limit_id);
        app.alerts.rules.insert(key, (false, false));
        let mut enabled = Alerts::default();
        for used in [30., 92.] {
            snapshot.taken_at += chrono::Duration::seconds(5);
            let report = snapshot
                .providers
                .iter_mut()
                .find(|r| r.id == ProviderId::Codex)
                .unwrap();
            let ProviderStatus::Available(u) = &mut report.status else {
                unreachable!()
            };
            u.windows[0].captured_at = snapshot.taken_at;
            u.windows[0].used_percent = used;
            assert!(app.alerts.observe(snapshot, settings, None).is_empty());
            assert_eq!(
                enabled.observe(snapshot, settings, None).len(),
                usize::from(used > 90.)
            );
        }
    }
    for (name, theme) in [
        ("dark", cosmic::Theme::dark()),
        ("light", cosmic::Theme::light()),
    ] {
        let dir = out.join(format!("{lang}-{name}"));
        fs::create_dir_all(&dir).unwrap();
        let screen = Screen {
            out: &dir,
            theme,
            scale: 1.,
        };
        if name == "dark" {
            verify_retry_and_claude_controls(&screen, &lang);
        }
        cases(&screen);
        let scaled = Screen {
            out: &dir,
            theme: screen.theme.clone(),
            scale: 1.25,
        };
        scaled.show(&fixture(), "20-fractional");
        interactions(&screen);
        revision_scenes(&screen);
        stale_details_cases(&screen);
        orange_thresholds(&screen);
        interaction_scenes(&screen);
    }
}

fn history_cases(screen: &Screen<'_>) {
    use history::{Action as Change, Point, View};
    let mut app = fixture();
    assert!(matches!(
        check_click(screen, &app, 288., 25.),
        Message::Show(Page::History)
    ));
    app.page = Page::History;
    app.history.data = Some(Box::default());
    screen.show(&app, "33-start");
    assert!(matches!(
        check_click(screen, &app, 80., 204.),
        Message::History(Change::Enable(true))
    ));
    assert!(matches!(
        check_click(screen, &app, 328., 26.),
        Message::Show(Page::HistorySettings)
    ));
    let now = 1_800_000_000;
    let mut data = View {
        now,
        ..Default::default()
    };
    data.prefs.since = now - 20 * history::DAY;
    data.prefs.detail = data.prefs.since;
    app.history.data = Some(Box::new(data.clone()));
    screen.show(&app, "37-empty-history");
    data.has_data = true;
    data.has_names = true;
    let end = now + 3 * history::DAY;
    let points = (0..=96)
        .filter(|i| !matches!(i, 24..=31))
        .map(|i| Point {
            at: now - (96 - i) * 900,
            end,
            used: 30. + (i as f64) * 0.4,
        })
        .collect();
    data.quotas.insert(("codex".into(), 10080), points);
    data.quotas.insert(
        ("codex".into(), 300),
        (0..=4)
            .map(|i| Point {
                at: now - (4 - i) * 3600,
                end: now + 3600,
                used: 9. + i as f64 * 7.,
            })
            .collect(),
    );
    let mut total = vec![TokenCounts::default(); 24];
    for (model, k) in [("gpt-example", 3), ("review", 1)] {
        let mut series = vec![];
        for (i, t) in total.iter_mut().enumerate() {
            let v = if (6..12).contains(&i) {
                0
            } else {
                ((i * 37 + 7) % 71) as u64 * k
            };
            let counts = TokenCounts {
                input: v * 166,
                output: v * 33,
                cache_read: v * 222,
                ..Default::default()
            };
            *t += counts;
            series.push(counts);
        }
        data.tokens.insert(model.into(), series);
    }
    data.tokens.insert(String::new(), total);
    app.history.data = Some(Box::new(data));
    screen.show(&app, "34-history");
    let full = app.history.data.clone();
    let data = app.history.data.as_mut().unwrap();
    data.quotas.remove(&("codex".into(), 300));
    data.previous.insert(("codex".into(), 10080), 56.);
    screen.show(&app, "55-guidance");
    app.history.data = full;
    assert!(matches!(
        check_click(screen, &app, 288., 25.),
        Message::Show(Page::HistoryExport)
    ));
    app.page = Page::HistoryExport;
    screen.show(&app, "48-export");
    for (x, format) in [
        (42., history::export::Format::Csv),
        (112., history::export::Format::Json),
    ] {
        assert!(matches!(check_click(screen,&app,x,252.),Message::Export(f) if f==format));
    }
    app.history.export = history_ui::ExportState::Writing;
    assert!(
        screen
            .capture(&app, "click", false, Some((42., 252.)))
            .is_empty()
    );

    app.history.export = history_ui::ExportState::Saved(
        "Downloads/Reliquat/codex-1d-20260101T184205.000000000Z.csv".into(),
    );
    screen.show(&app, "49-export-saved");
    app.history.export = history_ui::ExportState::Failed(history::Failure::Full);
    screen.show(&app, "50-export-full");
    app.history.export = Default::default();
    app.page = Page::History;
    assert!(matches!(check_click(screen,&app,245.,74.),Message::HistoryFilter(q) if q.local));
    let data = app.history.data.as_mut().unwrap();
    data.query.local = true;
    let unit = 1u64 << 30;
    data.local.cards.insert(
        "RX 9070 XT".into(),
        history::local::Card {
            series: (0..24)
                .map(|i| (!(6..11).contains(&i)).then_some((2 + i * 7 % 12) as f64 * unit as f64))
                .collect(),
            mean: 7 * unit,
            peak: 13 * unit,
            capacity: 16 * unit,
        },
    );
    data.local.loaded = Some(2);
    data.local.seconds.insert(String::new(), 7230);
    data.local.seconds.insert("atlas:14b".into(), 4100);
    data.local.change = Some(("RX 9070 XT".into(), 11 * unit, 2 * unit));
    screen.show(&app, "41-local-history");
    app.page = Page::HistoryExport;
    screen.show(&app, "51-export-local");
    app.page = Page::History;
    let data = app.history.data.as_mut().unwrap();
    data.prefs.detail = 0;
    data.local.seconds.remove("atlas:14b");
    data.local.change = None;
    screen.show(&app, "42-local-private");
    app.history.data.as_mut().unwrap().prefs.detail = now - 20 * history::DAY;
    app.history.data.as_mut().unwrap().query.local = false;
    for (x, days) in [(100., 7), (175., 30)] {
        assert!(
            matches!(check_click(screen,&app,x,105.),Message::HistoryFilter(q) if q.days==days)
        );
    }
    assert!(
        matches!(check_click(screen,&app,25.,74.),Message::HistoryFilter(q) if q.source==ProviderId::Claude)
    );
    screen.capture(&app, "35-tokens", true, None);
    app.history.model = "review".into();
    screen.capture(&app, "39-history-model", true, None);
    app.page = Page::HistoryExport;
    screen.show(&app, "54-export-named");
    app.page = Page::HistorySettings;
    screen.show(&app, "36-history-settings");
    assert!(matches!(
        check_click(screen, &app, 75., 330.),
        Message::HistoryConfirm(Some(Change::ForgetNames))
    ));
    assert!(matches!(
        check_click(screen, &app, 24., 254.),
        Message::History(Change::Keep(7))
    ));
    assert!(matches!(
        check_click(screen, &app, 320., 76.),
        Message::History(Change::Enable(false))
    ));
    app.history.confirm = Some(Change::ForgetNames);
    screen.show(&app, "53-forget-names");
    assert!(matches!(
        check_click(screen, &app, 50., 380.),
        Message::HistoryConfirm(None)
    ));
    assert!(matches!(
        check_click(screen, &app, 135., 380.),
        Message::History(Change::ForgetNames)
    ));
    app.history.confirm = Some(Change::Clear);
    screen.show(&app, "40-history-erase");
    app.page = Page::History;
    app.history.data = None;
    screen.show(&app, "38-history-error");
}

#[test]
fn escape_cancels_confirmation_and_follows_the_header_route() {
    let mut app = fixture();
    let id = Id::unique();
    app.popup = Some(id);
    app.page = Page::HistorySettings;
    app.history.confirm = Some(history::Action::Clear);
    let _ = app.on_escape();
    assert_eq!(app.page, Page::HistorySettings);
    assert!(app.history.confirm.is_none());
    app.history.busy = true;
    let _ = app.on_escape();
    assert_eq!(app.page, Page::History);
    let _ = app.on_escape();
    assert_eq!(app.page, Page::Main);
    app.page = Page::Preferences;
    app.settings_fold = Some(SettingsFold::Preferences);
    let _ = app.update(Message::Show(Page::ExtraDetail(ExtraSource::Copilot)));
    assert_eq!(app.back_page(), Some(Page::Preferences));
    let _ = app.on_escape();
    assert_eq!(app.page, Page::Preferences);
    assert_eq!(app.settings_fold, Some(SettingsFold::Preferences));
    let _ = app.on_escape();
    assert_eq!(app.page, Page::Main);
    assert!(app.settings_fold.is_none());
    app.history.model = "sample".into();
    app.history.queued = Some(Default::default());
    app.page = Page::Health;
    let _ = app.update(Message::PopupClosed(Id::unique()));
    assert_eq!(app.page, Page::Health);
    let _ = app.update(Message::PopupClosed(id));
    assert_eq!(app.page, Page::Main);
    assert!(app.history.model.is_empty() && app.history.queued.is_none());
    let _ = app.on_escape();
    assert!(app.popup.is_none());
}

#[test]
fn busy_history_applies_last_requested_period() {
    let mut app = AppModel {
        page: Page::History,
        popup: Some(Id::unique()),
        snapshot: Some(fixture_snapshot()),
        ..Default::default()
    };
    app.history.busy = true;
    for days in [30, 7] {
        let _ = app.update(Message::HistoryFilter(history::Query {
            days,
            ..Default::default()
        }));
    }
    let _ = app.update(Message::Show(Page::HistoryExport));
    assert!(app.page == Page::History);
    let _ = app.update(Message::HistoryDone(Err(history::Failure::Busy), true));
    assert_eq!(app.history.query.days, 7);
    assert!(app.history.busy && app.history.queued.is_none());
}

#[test]
fn failed_history_write_keeps_live_readings() {
    let mut app = AppModel {
        page: Page::History,
        popup: Some(Id::unique()),
        ..Default::default()
    };
    app.history.busy = true;
    app.snapshot = Some(fixture_snapshot());
    let now = app.snapshot.as_ref().unwrap().taken_at;
    let _ = app.update(Message::HistoryDone(Err(history::Failure::Full), true));
    assert_eq!(app.history.error, Some(history::Failure::Full));
    assert!(!app.history.busy);
    assert_eq!(app.snapshot.as_ref().unwrap().taken_at, now);
    let mut s = app.snapshot.clone().unwrap();
    s.taken_at = now + chrono::Duration::seconds(5);
    let _ = app.update(Message::Refreshed(
        app.generation,
        Some(Box::new(s)),
        vec![],
        Default::default(),
        [None; 2],
        false,
    ));
    assert_eq!(
        app.snapshot.as_ref().unwrap().taken_at,
        now + chrono::Duration::seconds(5)
    );
}

#[test]
#[ignore = "Run in a disposable HOME with COSMIC_EXPORT_TEST_HOME set"]
fn export_offline() {
    use cosmic::iced::futures::StreamExt;
    use history::export::Format;
    let root = std::env::var("COSMIC_EXPORT_TEST_HOME").unwrap();
    assert_eq!(root, std::env::var("HOME").unwrap());
    assert!(Path::new(&root).join(".export-test").is_file());
    crate::i18n::init(&["fr".parse().unwrap()]);
    let mut app = fixture();
    app.popup = Some(Id::unique());
    app.page = Page::HistoryExport;
    let mut v = history::View {
        now: 1_800_000_000,
        ..Default::default()
    };
    v.prefs.since = v.now - history::DAY;
    let mut tokens = vec![TokenCounts::default(); 24];
    tokens[23] = TokenCounts {
        input: 61,
        output: 19,
        cache_read: 15,
        cache_creation: 8,
    };
    v.tokens.insert(String::new(), tokens);
    v.quotas.insert(
        ("codex".into(), 300),
        vec![history::Point {
            at: v.now - 60,
            end: v.now + 120,
            used: 37.5,
        }],
    );
    app.history.data = Some(Box::new(v));
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_time()
        .build()
        .unwrap();
    runtime.block_on(async {
        for format in [Format::Csv, Format::Json] {
            let task = app.update(Message::Export(format));
            let duplicate = app.update(Message::Export(format));
            assert!(iced_runtime::task::into_stream(duplicate).is_none());
            let mut actions = iced_runtime::task::into_stream(task).unwrap();
            while let Some(action) = actions.next().await {
                if let iced_runtime::Action::Output(cosmic::Action::App(message)) = action {
                    let _ = app.update(message);
                }
            }
            let history_ui::ExportState::Saved(path) = &app.history.export else {
                panic!("export failed")
            };
            assert!(path.starts_with(&root));
            assert!(fs::metadata(path).unwrap().len() > 0);
        }
    });
}

#[test]
fn hiding_an_integration_preserves_in_flight_readings_and_home_snapshot() {
    let mut app = fixture();
    app.sources.extra.lm_studio = true;
    let id = ExtraSource::LmStudio;
    let index = id.index();
    let at = app.snapshot.as_ref().unwrap().taken_at;
    app.extra_sources[index].pending = true;
    let mut next = app.sources.clone();
    next.extra.hidden[index] = true;
    let collector = Arc::clone(&app.collector);

    app.apply_sources(next);
    assert!(Arc::ptr_eq(&collector, &app.collector));
    assert_eq!(app.snapshot.as_ref().unwrap().taken_at, at);
    assert_eq!(app.generation, 0);
    assert!(app.extra_sources[index].pending);

    let _ = app.update(Message::ExtraRead(
        0,
        id,
        Some(collector::extra::PollReport::from_attempt(
            collector::extra::Reading {
                at,
                result: Ok(collector::extra::Data::Models(vec![])),
            },
        )),
    ));
    let _ = app.update(Message::ExtraRead(
        0,
        id,
        Some(collector::extra::PollReport::from_attempt(
            collector::extra::Reading {
                at: at + chrono::Duration::seconds(1),
                result: Err(collector::extra::Error::Timeout),
            },
        )),
    ));
    let _ = app.update(Message::ExtraRead(
        0,
        id,
        Some(collector::extra::PollReport::from_attempt(
            collector::extra::Reading {
                at,
                result: Ok(collector::extra::Data::Models(vec![])),
            },
        )),
    ));
    let state = &app.extra_sources[index];
    assert!(state.reading.as_ref().unwrap().result.is_ok());
    assert_eq!(
        state.last_error.map(|f| f.error),
        Some(collector::extra::Error::Timeout)
    );

    let mut next = app.sources.clone();
    next.extra.lm_studio_port += 1;
    app.apply_sources(next);
    app.extra_sources[index].pending = true;
    let _ = app.update(Message::ExtraRead(
        0,
        id,
        Some(collector::extra::PollReport::from_attempt(
            collector::extra::Reading {
                at,
                result: Ok(collector::extra::Data::Models(vec![])),
            },
        )),
    ));
    assert!(app.extra_sources[index].reading.is_none());
    assert!(app.extra_sources[index].last_error.is_none());
    assert!(app.extra_sources[index].pending);
    assert_eq!(app.generation, 0);
}

fn integration_attempt(
    app: &mut AppModel,
    id: ExtraSource,
    result: Result<collector::extra::Data, collector::extra::Error>,
) {
    id.set_enabled(&mut app.sources.extra, true);
    let at = app.snapshot.as_ref().unwrap().taken_at;
    let report =
        collector::extra::PollReport::from_attempt(collector::extra::Reading { at, result });
    let _ = app.update(Message::ExtraRead(
        app.extra_sources[id.index()].epoch,
        id,
        Some(report),
    ));
    app.snapshot.as_mut().unwrap().taken_at += chrono::Duration::seconds(1);
}

fn lm_studio_models() -> collector::extra::Data {
    collector::extra::Data::Models(vec![collector::extra::Model {
        name: "test-model".into(),
        quantization: None,
        size_bytes: None,
        contexts: vec![Some(4096)],
    }])
}

#[test]
fn lm_studio_offline_removes_the_live_panel_reading() {
    use collector::extra::Error;
    let mut app = fixture();
    let id = ExtraSource::LmStudio;
    integration_attempt(&mut app, id, Ok(lm_studio_models()));
    integration_attempt(&mut app, id, Err(Error::Unreachable));
    let now = app.view_now();
    assert_eq!(app.extra_home_status(id), fl!("remote-unreachable"));
    assert!(app.extra_panel(now, None).is_none());
    assert!(
        app.extra_sources[id.index()].reading.is_some(),
        "keep the last good date"
    );
}

#[test]
fn copilot_keeps_valid_quotas_when_the_last_attempt_failed() {
    use collector::extra::{Data, Error, Group, Limit};
    let mut app = fixture();
    let id = ExtraSource::Copilot;
    integration_attempt(
        &mut app,
        id,
        Ok(Data::Quotas(vec![Group {
            name: String::new(),
            limits: vec![Limit {
                key: "premium_interactions".into(),
                window: "weekly".into(),
                remaining_percent: Some(40.),
                unlimited: false,
                reset: None,
            }],
        }])),
    );
    integration_attempt(&mut app, id, Err(Error::Timeout));
    assert_eq!(app.extra_home_status(id), fl!("extra-timeout"));
    assert_eq!(app.extra_panel(app.view_now(), None).unwrap().2, vec![60.]);
    app.snapshot.as_mut().unwrap().taken_at += chrono::Duration::minutes(31);
    assert_eq!(app.extra_home_status(id), fl!("extra-timeout"));
    assert!(app.extra_panel(app.view_now(), None).is_none());
}

#[test]
fn lm_studio_recovers_on_a_successful_poll() {
    use collector::extra::Error;
    let mut app = fixture();
    let id = ExtraSource::LmStudio;
    integration_attempt(&mut app, id, Ok(lm_studio_models()));
    integration_attempt(&mut app, id, Err(Error::Unreachable));
    integration_attempt(&mut app, id, Ok(lm_studio_models()));
    assert_eq!(
        app.extra_home_status(id),
        fl!("extra-instances", count = "1")
    );
    assert!(app.extra_sources[id.index()].last_error.is_none());
    assert!(app.extra_panel(app.view_now(), None).is_some());
}

fn copilot_fixture() -> AppModel {
    use collector::extra::{Data, Group, Limit};
    let mut app = fixture();
    let mut sources = app.sources.clone();
    sources.profile(false, false);
    app.apply_sources(sources);
    integration_attempt(
        &mut app,
        ExtraSource::Copilot,
        Ok(Data::Quotas(vec![Group {
            name: String::new(),
            limits: vec![Limit {
                key: "premium_interactions".into(),
                window: "weekly".into(),
                remaining_percent: Some(40.),
                unlimited: false,
                reset: None,
            }],
        }])),
    );
    app
}

#[test]
fn quota_caption_and_preview_share_the_same_text_in_both_modes() {
    let mut app = fixture();
    let snapshot = app.snapshot.as_ref().unwrap();
    let (_, window, _) = summary::focus(
        &snapshot.providers,
        snapshot.taken_at,
        Some(ProviderId::Codex),
    )
    .unwrap();
    for (remaining, percent) in [(false, 37), (true, 63)] {
        app.preferences.remaining = remaining;
        let caption = controls::quota_caption(window, app.preferences);
        assert_eq!(caption, format!("5 h · {}", super::percent(percent as f32)));
        assert_eq!(
            app.combined_example(snapshot, Pin::Codex, "GPU 12%".into()),
            format!(
                "5 h {} · {} {} · GPU 12%",
                super::percent(percent as f32),
                fl!("panel-week"),
                super::percent(if remaining { 79. } else { 21. })
            )
        );
    }
}

#[test]
fn the_panel_shows_the_chosen_limits_and_falls_back_on_the_one_there_is() {
    let mut app = fixture();
    let snapshot = app.snapshot.as_mut().unwrap();
    let now = snapshot.taken_at;
    let kinds = |s: &Snapshot, show| {
        summary::panel_quotas(&s.providers, now, Some(ProviderId::Codex), show)
            .unwrap()
            .1
            .iter()
            .map(|w| w.kind)
            .collect::<Vec<_>>()
    };
    use collector::WindowKind::{Session, Weekly};
    assert_eq!(kinds(snapshot, PanelQuotas::Both), [Session, Weekly]);
    assert_eq!(kinds(snapshot, PanelQuotas::Session), [Session]);
    assert_eq!(kinds(snapshot, PanelQuotas::Week), [Weekly]);
    let (_, both) = summary::panel_quotas(
        &snapshot.providers,
        now,
        Some(ProviderId::Codex),
        PanelQuotas::Both,
    )
    .unwrap();
    let text = controls::quota_captions(&both, Settings::default());
    assert_eq!(
        text,
        format!(
            "{} {} · {} {}",
            fl!("panel-session"),
            super::percent(37.),
            fl!("panel-week"),
            super::percent(21.)
        )
    );
    for report in &mut snapshot.providers {
        if let ProviderStatus::Available(usage) = &mut report.status {
            usage.windows.retain(|w| w.kind == Weekly);
        }
    }
    for show in [PanelQuotas::Both, PanelQuotas::Session, PanelQuotas::Week] {
        assert_eq!(kinds(snapshot, show), [Weekly]);
    }
    let old: Settings = serde_json::from_str(r#"{"panel_quotas":"later","warn":60}"#).unwrap();
    assert_eq!((old.panel_quotas, old.warn), (PanelQuotas::Both, 60));
}

#[test]
fn integration_tooltip_names_the_unit_for_both_modes() {
    let mut app = copilot_fixture();
    for (remaining, expected) in [
        (false, format!("{} {}", super::percent(60.), fl!("used"))),
        (
            true,
            format!("{} {}", super::percent(40.), fl!("left-unit")),
        ),
    ] {
        app.preferences.remaining = remaining;
        let (_, tooltip, ..) = app.extra_panel(app.view_now(), None).unwrap();
        assert!(tooltip.ends_with(&expected), "{tooltip}");
    }
}

#[test]
fn successful_model_action_stays_visible_until_an_option_changes() {
    let mut app = fixture();
    app.page = Page::Model;
    app.model.name = "atlas:14b".into();
    for change in [
        Message::Retain(Retention::Five),
        Message::Context(Some(4096)),
    ] {
        let _ = app.update(Message::OllamaActionDone(
            app.local_generation,
            "atlas:14b".into(),
            Action::Load,
            Ok(()),
        ));
        assert!(app.model.applied);
        let _ = app.update(change);
        assert!(!app.model.applied);
    }
}

#[test]
fn local_details_auto_open_at_ninety_percent_until_manually_closed() {
    let mut app = fixture();
    let snapshot = app.snapshot.as_mut().unwrap();
    snapshot.gpus[0].vram_total_bytes = 100 * GIB;
    snapshot.gpus[0].vram_used_bytes = 90 * GIB;
    assert!(app.local_expanded(app.snapshot.as_ref().unwrap()));
    let _ = app.update(Message::LocalDetails);
    assert!(!app.local_expanded(app.snapshot.as_ref().unwrap()));
    app.local_open = None;
    assert!(app.local_expanded(app.snapshot.as_ref().unwrap()));
}

#[test]
fn the_home_forecast_is_independent_of_notification_settings_and_expires() {
    let mut app = fixture();
    let snapshot = app.snapshot.as_ref().unwrap();
    let now = snapshot.taken_at;
    let id = ProviderId::Codex;
    let report = snapshot.providers.iter().find(|r| r.id == id).unwrap();
    let ProviderStatus::Available(usage) = &report.status else {
        unreachable!()
    };
    let week = usage
        .windows
        .iter()
        .find(|w| w.kind == WindowKind::Weekly)
        .unwrap();
    let once = usage
        .windows
        .iter()
        .find(|w| w.kind == WindowKind::Session)
        .unwrap();
    let mut week = week.clone();
    week.resets_at = Some(now + chrono::Duration::hours(143));
    let week = &week;
    let end = week.resets_at.unwrap();
    app.history.forecasts.push(history::Forecast {
        key: format!("{}:{}:10080", id.key(), week.limit_id),
        at: week.captured_at,
        end: end.timestamp(),
        used: week.used_percent.into(),
        hours: (4, 7),
    });
    assert!(app.home_forecast(id, week, now).is_none());
    app.history.buffer.prefs.since = now.timestamp() - 3_600;
    assert!(!app.preferences.predictive);
    assert!(app.home_forecast(id, week, now).unwrap().contains("4–7 h"));
    assert!(app.home_forecast(id, once, now).is_none());
    assert!(app.home_forecast(id, week, end).is_none());
    let sampled_at = week.captured_at;
    let mut newer = week.clone();
    newer.captured_at = sampled_at + chrono::Duration::seconds(5);
    assert!(app.home_forecast(id, &newer, now).is_some());
    newer.used_percent += 1.;
    assert!(app.home_forecast(id, &newer, now).is_some());
    assert!(
        app.home_forecast(id, &newer, sampled_at + chrono::Duration::seconds(179))
            .is_some()
    );
    assert!(
        app.home_forecast(id, &newer, sampled_at + chrono::Duration::minutes(3))
            .is_none()
    );

    let mut lower = newer.clone();
    lower.used_percent = week.used_percent - 1.;
    assert!(app.home_forecast(id, &lower, now).is_none());
    let mut shifted = newer.clone();
    shifted.resets_at = Some(end + chrono::Duration::seconds(59));
    assert!(app.home_forecast(id, &shifted, now).is_some());
    shifted.resets_at = Some(end + chrono::Duration::minutes(1));
    assert!(app.home_forecast(id, &shifted, now).is_none());
    let mut other_limit = newer.clone();
    other_limit.limit_id.push_str("-other");
    assert!(app.home_forecast(id, &other_limit, now).is_none());
    newer.used_percent = 100.;
    assert!(app.home_forecast(id, &newer, now).is_none());
}

#[test]
fn a_popup_read_does_not_schedule_a_notification_job() {
    let mut app = fixture();
    app.preferences.codex = true;
    let snapshot = Box::new(app.snapshot.as_ref().unwrap().clone());
    let display = app.update(Message::Refreshed(
        app.generation,
        Some(snapshot.clone()),
        vec![],
        Default::default(),
        [None; 2],
        false,
    ));
    assert_eq!(display.units(), 0);
    let scheduled = app.update(Message::Refreshed(
        app.generation,
        Some(snapshot),
        vec![],
        Default::default(),
        [None; 2],
        true,
    ));
    assert_eq!(scheduled.units(), 1);
}

#[test]
fn a_pinned_integration_wins_over_a_busier_subscription_until_it_is_off() {
    let mut app = copilot_fixture();
    app.sources.providers.codex = true;
    app.preferences = app.preferences.with_panel(Pin::Copilot);
    assert_eq!(app.active_pin(), Pin::Copilot);
    let now = app.view_now();
    let copilot = Some(ExtraSource::Copilot);
    assert_eq!(app.extra_panel(now, copilot).unwrap().2, vec![60.]);
    assert!(
        app.extra_panel(now, Some(ExtraSource::OpenRouter))
            .is_none()
    );
    app.sources.extra.copilot = false;
    assert_eq!(app.active_pin(), Pin::Auto);
}

#[test]
fn lm_studio_belongs_to_the_local_section_and_opens_it() {
    let mut app = fixture();
    app.sources.local.ollama = false;
    let id = ExtraSource::LmStudio;
    let open = |app: &AppModel| app.local_expanded(app.snapshot.as_ref().unwrap());
    assert!(!open(&app));
    integration_attempt(&mut app, id, Ok(lm_studio_models()));
    assert!(open(&app));
    assert_eq!(app.arranged_items().last(), Some(&HomeItem::Local));
    app.sources.extra.hidden[id.index()] = true;
    assert!(!open(&app), "a hidden client must not open the section");
    app.sources.extra.hidden[id.index()] = false;
    integration_attempt(&mut app, id, Err(collector::extra::Error::Unreachable));
    assert!(!open(&app), "a stopped server has no loaded model");
}
