// SPDX-License-Identifier: GPL-3.0-or-later

//! "Edit home" page: order, visibility and panel source in one place.
use super::*;
use crate::arrangement::shifted;
use cosmic::Application as _;
use drag_list::DragList;

/// Handle, then the content of the row.
const HANDLE_WIDTH: f32 = 28.;
const ROW_HEIGHT: f32 = 30.;

/// Embedded, so that they do not depend on the icon theme.
fn symbol(svg: &'static [u8]) -> widget::Icon {
    let mut handle = widget::icon::from_svg_bytes(svg);
    handle.symbolic = true;
    widget::icon(handle).size(16)
}

/// The chosen pin and the grabbed handle take the accent color.
fn accented(icon: widget::Icon, on: bool) -> widget::Icon {
    if !on {
        return icon;
    }
    icon.class(cosmic::theme::Svg::custom(|theme| {
        cosmic::iced::widget::svg::Style {
            color: Some(theme.cosmic().accent_text_color().into()),
        }
    }))
}

pub(super) fn edit_symbol() -> widget::icon::Handle {
    let mut handle =
        widget::icon::from_svg_bytes(include_bytes!("../../resources/edit-symbolic.svg"));
    handle.symbolic = true;
    handle
}

pub(super) fn done_symbol() -> widget::icon::Handle {
    let mut handle =
        widget::icon::from_svg_bytes(include_bytes!("../../resources/done-symbolic.svg"));
    handle.symbolic = true;
    handle
}

fn icon_toggle<'a>(icon: widget::Icon, name: String, action: Message) -> Element<'a, Message> {
    widget::tooltip(
        widget::button::custom(icon)
            .class(cosmic::theme::Button::Icon)
            .padding(6)
            .name(name.clone())
            .on_press(action),
        widget::text(name).size(14),
        widget::tooltip::Position::Top,
    )
    .into()
}

impl AppModel {
    /// Movable entries: only the sources that are turned on.
    pub(super) fn arranged_items(&self) -> Vec<HomeItem> {
        let src = &self.sources;
        self.preferences
            .order
            .iter()
            .filter(|item| {
                if let Some(id) = item.provider() {
                    src.providers.is_enabled(id)
                } else if let Some(id) = item.extra() {
                    id.enabled(&src.extra)
                } else {
                    src.local.gpu
                        || src.local.ollama
                        || src.ollama_remote.enabled
                        || src.extra.lm_studio
                }
            })
            .collect()
    }

    /// The chosen panel source, ignoring one that is turned off.
    pub(super) fn active_pin(&self) -> Pin {
        let src = &self.sources;
        let pin = self.preferences.panel();
        let on = match pin {
            Pin::Auto => true,
            Pin::Claude => src.providers.claude,
            Pin::Codex => src.providers.codex,
            Pin::Gpu => src.local.gpu,
            Pin::Ollama => src.local.ollama,
            _ => pin.extra().is_some_and(|id| id.enabled(&src.extra)),
        };
        if on { pin } else { Pin::Auto }
    }

    fn eye<'a>(&self, name: &str, visible: bool, action: Message) -> Element<'a, Message> {
        icon_toggle(
            symbol(if visible {
                include_bytes!("../../resources/visible-symbolic.svg")
            } else {
                include_bytes!("../../resources/hidden-symbolic.svg")
            }),
            if visible {
                fl!("arrange-hide", name = name)
            } else {
                fl!("arrange-show", name = name)
            },
            action,
        )
    }

    fn pin<'a>(&self, name: &str, pin: Pin) -> Element<'a, Message> {
        let selected = self.active_pin() == pin;
        icon_toggle(
            if selected {
                accented(
                    symbol(include_bytes!("../../resources/pin-filled-symbolic.svg")),
                    true,
                )
            } else {
                symbol(include_bytes!("../../resources/pin-symbolic.svg"))
            },
            if selected {
                fl!("arrange-pinned", name = name)
            } else {
                fl!("arrange-pin", name = name)
            },
            Message::Preferences(self.preferences.with_panel(if selected {
                Pin::Auto
            } else {
                pin
            })),
        )
    }

    /// Icon, name, visibility and panel choice of one source.
    fn source_controls<'a>(
        &self,
        icon: Option<widget::icon::Handle>,
        name: String,
        visible: bool,
        toggle: Message,
        pin: Option<Pin>,
    ) -> widget::Row<'a, Message, cosmic::Theme> {
        let mut title = widget::text::body(name.clone())
            .width(Length::Fill)
            .wrapping(Wrapping::WordOrGlyph);
        if !visible {
            title = title.class(cosmic::theme::Text::Custom(legend_style));
        }
        line()
            .push_maybe(icon.map(|icon| widget::icon(icon).size(PROVIDER_ICON_SIZE)))
            .push(title)
            .push(self.eye(&name, visible, toggle))
            .push(match pin {
                Some(pin) => self.pin(&name, pin),
                None => widget::Space::new().width(Length::Fixed(28.)).into(),
            })
    }

    fn extra_controls<'a>(&self, id: ExtraSource) -> widget::Row<'a, Message, cosmic::Theme> {
        let mut config = self.sources.clone();
        let hidden = config.extra.hidden[id.index()];
        config.extra.hidden[id.index()] = !hidden;
        self.source_controls(
            self.section_icon(id.into()),
            id.name().to_owned(),
            !hidden,
            Message::Sources(config),
            Some(id.into()),
        )
    }

    fn local_controls<'a>(&self) -> Vec<widget::Row<'a, Message, cosmic::Theme>> {
        let src = &self.sources;
        let pref = self.preferences;
        let mut rows = vec![];
        if src.local.gpu {
            let gpu = gpu_icon();
            rows.push(self.source_controls(
                Some(gpu),
                fl!("gpu-title"),
                pref.home_visible(Pin::Gpu),
                Message::Preferences(pref.toggle_home(Pin::Gpu)),
                Some(Pin::Gpu),
            ));
        }
        if src.local.ollama || src.ollama_remote.enabled {
            rows.push(self.source_controls(
                self.section_icon(IconId::Ollama),
                fl!("ollama"),
                pref.home_visible(Pin::Ollama),
                Message::Preferences(pref.toggle_home(Pin::Ollama)),
                src.local.ollama.then_some(Pin::Ollama),
            ));
        }
        if src.extra.lm_studio {
            rows.push(self.extra_controls(ExtraSource::LmStudio));
        }
        rows
    }

    fn item_name(item: HomeItem) -> String {
        match (item.provider(), item.extra()) {
            (Some(id), _) => summary::subscription_name(id).to_owned(),
            (_, Some(id)) => id.name().to_owned(),
            _ => fl!("local-title"),
        }
    }

    fn handle<'a>(&self, item: HomeItem) -> Element<'a, Message> {
        let grabbed = self.grabbed == Some(item);
        let name = Self::item_name(item);
        widget::container(
            widget::button::custom(accented(
                symbol(include_bytes!("../../resources/handle-symbolic.svg")),
                grabbed,
            ))
            .class(cosmic::theme::Button::Icon)
            .padding(6)
            .name(if grabbed {
                fl!("arrange-drop", name = name)
            } else {
                fl!("arrange-move", name = name)
            })
            .on_press(Message::Grab(item)),
        )
        .width(Length::Fixed(HANDLE_WIDTH))
        .into()
    }

    pub(super) fn arrange_view(&self) -> Element<'_, Message> {
        let items = self.arranged_items();
        let mut col = widget::Column::new().spacing(10);
        if items.is_empty() {
            return col
                .push(note(fl!("panel-no-sources")))
                .push(home::home_link(
                    fl!("choose"),
                    Message::Show(Page::Preferences),
                ))
                .into();
        }
        let mut list = DragList::new(
            2.,
            cosmic::iced::Size::new(HANDLE_WIDTH, ROW_HEIGHT),
            Message::Reorder,
        );
        for item in items {
            let row = if let Some(id) = item.provider() {
                let pin = Pin::from(id);
                self.source_controls(
                    self.section_icon(id.into()),
                    Self::item_name(item),
                    self.preferences.home_visible(pin),
                    Message::Preferences(self.preferences.toggle_home(pin)),
                    Some(pin),
                )
            } else if let Some(id) = item.extra() {
                self.extra_controls(id)
            } else {
                line().push(widget::text::body(Self::item_name(item)).width(Length::Fill))
            };
            let mut entry = widget::Column::new().push(
                line()
                    .spacing(4)
                    .push(self.handle(item))
                    .push(row.width(Length::Fill))
                    .height(Length::Fixed(ROW_HEIGHT)),
            );
            if item == HomeItem::Local {
                for client in self.local_controls() {
                    entry = entry.push(
                        widget::container(client.height(Length::Fixed(ROW_HEIGHT))).padding(
                            cosmic::iced::Padding {
                                left: HANDLE_WIDTH + 4. + INDENT,
                                ..Default::default()
                            },
                        ),
                    );
                }
            }
            list = list.push(item, entry);
        }
        col = col.push(list).push(widget::divider::horizontal::default());
        let automatic = self.active_pin() == Pin::Auto;
        col.push(
            widget::radio(
                widget::text::body(fl!("arrange-automatic")),
                true,
                Some(automatic),
                |_| Message::Preferences(self.preferences.with_panel(Pin::Auto)),
            )
            .size(16)
            .spacing(6)
            .width(Length::Fill),
        )
        .push(legend(if self.grabbed.is_some() {
            fl!("arrange-keyboard")
        } else {
            fl!("arrange-help")
        }))
        .push(home::home_link(
            fl!("arrange-sources"),
            Message::Show(Page::Preferences),
        ))
        .into()
    }

    pub(super) fn reorder(&mut self, items: &[HomeItem]) -> Task<cosmic::Action<Message>> {
        self.update(Message::Preferences(Settings {
            order: self.preferences.order.rearranged(items),
            ..self.preferences
        }))
    }

    pub(super) fn move_grabbed(&mut self, step: isize) -> Task<cosmic::Action<Message>> {
        match self
            .grabbed
            .filter(|_| self.page == Page::Arrange)
            .and_then(|item| shifted(&self.arranged_items(), item, step))
        {
            Some(items) => self.reorder(&items),
            None => Task::none(),
        }
    }
}
