// SPDX-License-Identifier: GPL-3.0-or-later
use cosmic::{
    Theme,
    iced::{Background, Color},
    theme::Button,
    widget::button::{Catalog, Style},
};

const HOVER_ALPHA: f32 = 0.10;
const PRESS_ALPHA: f32 = 0.14;

fn subtle_background(style: &mut Style, theme: &Theme, alpha: f32) {
    let mut color: Color = theme.cosmic().on_bg_color().into();
    color.a = alpha;
    style.background = Some(Background::Color(color));
}

pub(super) fn tab(selected: bool) -> Button {
    Button::Custom {
        active: Box::new(move |focused, theme| {
            let mut style = theme.active(focused, false, &Button::Standard);
            if !selected {
                style.background = None;
            }
            style
        }),
        disabled: Box::new(|theme| theme.disabled(&Button::Standard)),
        hovered: Box::new(move |focused, theme| {
            let mut style = theme.hovered(focused, false, &Button::Standard);
            if selected {
                style.background = theme.active(focused, false, &Button::Standard).background;
            } else {
                subtle_background(&mut style, theme, HOVER_ALPHA);
            }
            style
        }),
        pressed: Box::new(move |focused, theme| {
            let mut style = theme.pressed(focused, false, &Button::Standard);
            if selected {
                style.background = theme.active(focused, false, &Button::Standard).background;
            } else {
                subtle_background(&mut style, theme, PRESS_ALPHA);
            }
            style
        }),
    }
}

pub(super) fn row() -> Button {
    fn rounded(mut style: Style, theme: &Theme) -> Style {
        style.border_radius = theme.cosmic().corner_radii.radius_m.into();
        // Same color as the names that are not clickable.
        let color: Color = theme.cosmic().on_bg_color().into();
        style.text_color = Some(color);
        style.icon_color = Some(color);
        style
    }

    Button::Custom {
        active: Box::new(|focused, theme| {
            rounded(theme.active(focused, false, &Button::MenuItem), theme)
        }),
        disabled: Box::new(|theme| rounded(theme.disabled(&Button::MenuItem), theme)),
        hovered: Box::new(|focused, theme| {
            let mut style = rounded(theme.hovered(focused, false, &Button::MenuItem), theme);
            subtle_background(&mut style, theme, HOVER_ALPHA);
            style
        }),
        pressed: Box::new(|focused, theme| {
            let mut style = rounded(theme.pressed(focused, false, &Button::MenuItem), theme);
            subtle_background(&mut style, theme, PRESS_ALPHA);
            style
        }),
    }
}

pub(super) fn link() -> Button {
    fn highlighted(mut style: Style, theme: &Theme) -> Style {
        style.text_color = Some(theme.cosmic().on_bg_color().into());
        style
    }

    Button::Custom {
        active: Box::new(|focused, theme| theme.active(focused, false, &Button::Link)),
        disabled: Box::new(|theme| theme.disabled(&Button::Link)),
        hovered: Box::new(|focused, theme| {
            highlighted(theme.hovered(focused, false, &Button::Link), theme)
        }),
        pressed: Box::new(|focused, theme| {
            highlighted(theme.pressed(focused, false, &Button::Link), theme)
        }),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use cosmic::cosmic_theme::{CornerRadii, Roundness, ThemeBuilder};
    use std::sync::Arc;

    #[test]
    fn tab_and_row_geometry_follow_the_same_theme_radius_in_every_state() {
        let custom = CornerRadii {
            radius_s: [0.; 4],
            ..Roundness::Round.into()
        };
        for radii in [
            Roundness::Round.into(),
            Roundness::SlightlyRound.into(),
            Roundness::Square.into(),
            custom,
        ] {
            let theme = Theme::custom(Arc::new(ThemeBuilder::dark().corner_radii(radii).build()));
            for (class, radius) in [
                (tab(false), radii.radius_xl),
                (tab(true), radii.radius_xl),
                (row(), radii.radius_m),
            ] {
                let active = theme.active(false, false, &class);
                let focused = theme.active(true, false, &class);
                for style in [
                    active,
                    focused,
                    theme.hovered(false, false, &class),
                    theme.pressed(false, false, &class),
                ] {
                    assert_eq!(style.border_radius, radius.into());
                    assert_eq!(style.text_color, active.text_color);
                    assert_eq!(style.icon_color, active.icon_color);
                }
                assert!(focused.outline_width > 0.);
                assert_eq!(focused.background, active.background);
            }
            assert!(theme.active(false, false, &tab(true)).background.is_some());
            assert!(theme.active(false, false, &tab(false)).background.is_none());
            assert!(
                theme
                    .hovered(false, false, &tab(false))
                    .background
                    .is_some()
            );
        }
    }

    fn composite(foreground: Color, background: Color) -> Color {
        let blend = |fg, bg| fg * foreground.a + bg * (1. - foreground.a);
        Color::from_rgb(
            blend(foreground.r, background.r),
            blend(foreground.g, background.g),
            blend(foreground.b, background.b),
        )
    }

    fn contrast(a: Color, b: Color) -> f32 {
        let luminance = |color: Color| {
            let linear = |channel: f32| {
                if channel <= 0.04045 {
                    channel / 12.92
                } else {
                    ((channel + 0.055) / 1.055).powf(2.4)
                }
            };
            0.2126 * linear(color.r) + 0.7152 * linear(color.g) + 0.0722 * linear(color.b)
        };
        let (a, b) = (luminance(a), luminance(b));
        (a.max(b) + 0.05) / (a.min(b) + 0.05)
    }

    #[test]
    fn popup_hover_and_press_keep_text_readable_and_selection_distinct() {
        for (mode, theme) in [("dark", Theme::dark()), ("light", Theme::light())] {
            let popup = theme.cosmic().background(theme.transparent);
            let surface = popup.base.into();
            let measure = |style: Style| {
                let Some(Background::Color(fill)) = style.background else {
                    panic!("expected a solid color in {mode}");
                };
                let background = composite(fill, surface);
                let text = style.text_color.unwrap_or_else(|| popup.on.into());
                let secondary = super::super::legend_style(&theme).color.unwrap();
                (
                    contrast(composite(text, background), background),
                    contrast(composite(secondary, background), background),
                    contrast(background, surface),
                )
            };

            let selected = tab(true);
            let active = theme.active(false, false, &selected).background;
            let selected_contrast = measure(theme.active(false, false, &selected)).2;
            assert_eq!(theme.hovered(false, false, &selected).background, active);
            assert_eq!(theme.pressed(false, false, &selected).background, active);
            println!("{mode} selected-tab surface {selected_contrast:.3}");

            let row = row();
            let tab = tab(false);
            for (state, row_style, tab_style, old_row, old_tab) in [
                (
                    "hover",
                    theme.hovered(true, false, &row),
                    theme.hovered(true, false, &tab),
                    theme.hovered(true, false, &Button::MenuItem),
                    theme.hovered(true, false, &Button::Standard),
                ),
                (
                    "press",
                    theme.pressed(true, false, &row),
                    theme.pressed(true, false, &tab),
                    theme.pressed(true, false, &Button::MenuItem),
                    theme.pressed(true, false, &Button::Standard),
                ),
            ] {
                assert_eq!(row_style.background, tab_style.background);
                for (kind, style, old_style) in
                    [("row", row_style, old_row), ("tab", tab_style, old_tab)]
                {
                    let before = measure(old_style);
                    let after = measure(style);
                    println!(
                        "{mode} {kind} {state} {old_primary:.3} {old_secondary:.3} {old_surface:.3} {primary:.3} {secondary:.3} {surface:.3}",
                        old_primary = before.0,
                        old_secondary = before.1,
                        old_surface = before.2,
                        primary = after.0,
                        secondary = after.1,
                        surface = after.2,
                    );
                    assert!(
                        after.0 >= 4.5 && after.1 >= 4.5,
                        "{mode} {kind} {state}: {after:?}"
                    );
                    assert!(
                        after.2 < selected_contrast,
                        "{mode} {kind} {state}: {after:?}"
                    );
                    assert_eq!(style.outline_color, old_style.outline_color);
                    assert_eq!(style.outline_width, old_style.outline_width);
                }
            }
        }
    }

    #[test]
    fn links_keep_a_transparent_background_and_indicate_hover_and_focus() {
        let class = link();
        for theme in [Theme::dark(), Theme::light()] {
            let active = theme.active(false, false, &class);
            let focused = theme.active(true, false, &class);
            let hovered = theme.hovered(false, false, &class);
            let pressed = theme.pressed(false, false, &class);
            for style in [&active, &hovered, &focused, &pressed] {
                assert!(style.background.is_none());
            }
            assert_ne!(active.text_color, hovered.text_color);
            assert!(focused.outline_width > 0.);
        }
    }
}
