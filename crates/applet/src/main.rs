// SPDX-License-Identifier: GPL-3.0-or-later

//! COSMIC panel applet showing local AI usage.

mod alerts;
mod app;
mod arrangement;
mod config;
mod fmt;
mod history;
mod hold;
mod i18n;
mod ollama_control;
mod provider_icons;
mod summary;

fn main() -> cosmic::iced::Result {
    if std::env::args_os()
        .nth(1)
        .is_some_and(|arg| arg == "--version" || arg == "-V")
    {
        println!("reliquat {}", env!("CARGO_PKG_VERSION"));
        return Ok(());
    }

    let requested_languages = i18n_embed::DesktopLanguageRequester::requested_languages();
    i18n::init(&requested_languages);

    cosmic::applet::run::<app::AppModel>(())
}
