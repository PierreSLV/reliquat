// SPDX-License-Identifier: GPL-3.0-or-later

//! Localization support.

use std::sync::LazyLock;

use i18n_embed::{
    DefaultLocalizer, LanguageLoader, Localizer,
    fluent::{FluentLanguageLoader, fluent_language_loader},
    unic_langid::LanguageIdentifier,
};
use rust_embed::RustEmbed;

/// Applies the requested languages to the `fl!()` macro.
pub fn init(requested_languages: &[LanguageIdentifier]) {
    if let Err(why) = localizer().select(requested_languages) {
        eprintln!("error while loading fluent localizations: {why}");
    }
}

#[must_use]
pub fn localizer() -> Box<dyn Localizer> {
    Box::from(DefaultLocalizer::new(&*LANGUAGE_LOADER, &Localizations))
}

#[derive(RustEmbed)]
#[folder = "i18n/"]
struct Localizations;

pub static LANGUAGE_LOADER: LazyLock<FluentLanguageLoader> = LazyLock::new(|| {
    let loader: FluentLanguageLoader = fluent_language_loader!();

    loader
        .load_fallback_language(&Localizations)
        .expect("Error while loading fallback language");
    // Arguments are plain numbers and names: no bidi isolation marks needed.
    loader.set_use_isolating(false);

    loader
});

/// Requests a localized string by ID from the `i18n/` directory.
#[macro_export]
macro_rules! fl {
    ($message_id:literal) => {{
        i18n_embed_fl::fl!($crate::i18n::LANGUAGE_LOADER, $message_id)
    }};

    ($message_id:literal, $($args:expr),*) => {{
        i18n_embed_fl::fl!($crate::i18n::LANGUAGE_LOADER, $message_id, $($args), *)
    }};
}

#[cfg(test)]
mod tests {
    use std::{collections::BTreeSet, fs, path::Path};

    fn keys(resource: &str) -> BTreeSet<&str> {
        resource
            .lines()
            .filter_map(|line| {
                let (id, _) = line.split_once(" =")?;
                (!id.is_empty()
                    && id
                        .bytes()
                        .all(|b| b.is_ascii_lowercase() || b == b'-' || b.is_ascii_digit()))
                .then_some(id)
            })
            .collect()
    }

    fn collect_uses(dir: &Path, used: &mut BTreeSet<String>) {
        for entry in fs::read_dir(dir).unwrap() {
            let path = entry.unwrap().path();
            if path.is_dir() {
                collect_uses(&path, used);
            } else if path.extension().is_some_and(|ext| ext == "rs")
                && path
                    .file_name()
                    .is_none_or(|name| name != "visual_tests.rs")
            {
                let source = fs::read_to_string(path).unwrap();
                used.extend(source.split("fl!(").skip(1).filter_map(|tail| {
                    let literal = tail.trim_start().strip_prefix('"')?;
                    let (key, _) = literal.split_once('"')?;
                    key.bytes()
                        .all(|b| b.is_ascii_lowercase() || b == b'-' || b.is_ascii_digit())
                        .then(|| key.to_owned())
                }));
            }
        }
    }

    #[test]
    fn both_locales_define_exactly_the_keys_used_by_the_applet() {
        let fr = keys(include_str!("../i18n/fr/reliquat.ftl"));
        let en = keys(include_str!("../i18n/en/reliquat.ftl"));
        let differing: Vec<_> = fr.symmetric_difference(&en).copied().collect();
        assert!(differing.is_empty(), "different keys: {differing:?}");

        let mut used = BTreeSet::new();
        collect_uses(
            &Path::new(env!("CARGO_MANIFEST_DIR")).join("src"),
            &mut used,
        );
        let used: BTreeSet<_> = used.iter().map(String::as_str).collect();
        let unused: Vec<_> = en.difference(&used).copied().collect();
        let missing: Vec<_> = used.difference(&en).copied().collect();
        assert!(
            unused.is_empty() && missing.is_empty(),
            "unused: {unused:?}; missing: {missing:?}"
        );
    }
}
