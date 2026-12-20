use rust_i18n::t;
use serde::{Deserialize, Serialize};
use std::fmt;

#[derive(Clone, Copy, Debug, Default, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Language {
    #[default]
    System,
    Ja,
    En,
}

fn preferred(locales: impl IntoIterator<Item = impl AsRef<str>>) -> &'static str {
    for locale in locales {
        let lang = locale
            .as_ref()
            .split(['-', '_', '.'])
            .next()
            .unwrap_or_default();
        if lang.eq_ignore_ascii_case("ja") {
            return "ja";
        }
        if lang.eq_ignore_ascii_case("en") {
            return "en";
        }
    }
    "en"
}

impl Language {
    pub fn apply(self) {
        let locale = match self {
            Self::System => preferred(sys_locale::get_locales()),
            Self::Ja => "ja",
            Self::En => "en",
        };
        rust_i18n::set_locale(locale);
    }
}

// Format on display so a worker error can stay visible across language changes.
#[derive(Debug)]
pub struct Message {
    key: &'static str,
    detail: Option<String>,
}

pub fn msg(key: &'static str) -> Message {
    Message { key, detail: None }
}

impl Message {
    pub fn with(mut self, detail: impl fmt::Display) -> Self {
        self.detail = Some(detail.to_string());
        self
    }
}

impl fmt::Display for Message {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        if let Some(detail) = &self.detail {
            f.write_str(&t!(self.key, detail = detail))
        } else {
            f.write_str(&t!(self.key))
        }
    }
}

#[cfg(any(target_os = "macos", windows))]
macro_rules! counted {
    ($key:literal, $value:expr) => {{
        let count = $value;
        let key = if count == 1 {
            concat!($key, ".one")
        } else {
            concat!($key, ".other")
        };
        rust_i18n::t!(key, count = count).into_owned()
    }};
}

#[cfg(any(target_os = "macos", windows))]
pub(crate) use counted;

#[cfg(test)]
mod tests {
    use super::*;
    use crate::runtime::{Layout, Settings};
    use std::collections::BTreeMap;

    #[test]
    fn system_uses_the_first_supported_language() {
        assert_eq!(preferred(["fr-FR", "JA_jp.UTF-8", "en-US"]), "ja");
        assert_eq!(preferred(["en-GB", "ja"]), "en");
        assert_eq!(preferred(["ja-JP"]), "ja");
        assert_eq!(preferred(["jav", "de"]), "en");
        assert_eq!(preferred(std::iter::empty::<&str>()), "en");
    }

    #[test]
    fn language_is_local_and_existing_settings_default_to_system() {
        let home = tempfile::tempdir().unwrap();
        let layout = Layout {
            home: home.path().to_owned(),
            data: home.path().to_owned(),
            name: "Home".into(),
        };
        let legacy = br#"{"key":"","enabled":false,"auto_start":false}"#;
        std::fs::write(layout.data.join("settings.json"), legacy).unwrap();
        let mut settings = layout.load().unwrap();
        assert_eq!(settings.language, Language::System);
        for language in [Language::Ja, Language::En, Language::System] {
            settings.language = language;
            layout.save(&settings).unwrap();
            let loaded = layout.load().unwrap();
            assert_eq!(loaded.language, language);
            assert!(!loaded.auto_start && !loaded.enabled);
        }
        let mut group = Settings {
            key: crate::model::random_key().unwrap(),
            ..settings
        };
        let invite = group.invite();
        group.language = Language::En;
        assert_eq!(group.invite(), invite);
    }

    fn placeholders(text: &str) -> Vec<&str> {
        let mut names: Vec<_> = text
            .split("%{")
            .skip(1)
            .map(|part| part.split_once('}').unwrap().0)
            .collect();
        names.sort_unstable();
        names
    }

    #[test]
    fn translations_are_embedded_and_keep_the_same_placeholders() {
        type Catalog = BTreeMap<String, String>;
        let en: Catalog = serde_json::from_str(include_str!("../locales/en.json")).unwrap();
        let ja: Catalog = serde_json::from_str(include_str!("../locales/ja.json")).unwrap();
        assert!(en.keys().eq(ja.keys()));
        for (key, english) in &en {
            let japanese = &ja[key];
            assert!(
                !english.trim().is_empty() && !japanese.trim().is_empty(),
                "{key}"
            );
            assert_eq!(placeholders(english), placeholders(japanese), "{key}");
            assert_eq!(t!(key.as_str(), locale = "en"), english.as_str(), "{key}");
            assert_eq!(t!(key.as_str(), locale = "ja"), japanese.as_str(), "{key}");
        }
    }

    #[cfg(any(target_os = "macos", windows))]
    #[test]
    fn switching_translates_counts_and_pending_errors() {
        let error = anyhow::anyhow!(msg("error.folder_missing").with("Work"));
        let previous = rust_i18n::locale().to_string();
        Language::Ja.apply();
        assert_eq!(counted!("skills.files", 3), "3 ファイル");
        assert_eq!(error.to_string(), "フォルダが見つかりません  Work");
        Language::En.apply();
        assert_eq!(counted!("skills.files", 0), "0 files");
        assert_eq!(counted!("skills.files", 1), "1 file");
        assert_eq!(counted!("skills.files", 2), "2 files");
        assert_eq!(error.to_string(), "Folder not found  Work");
        rust_i18n::set_locale(&previous);
    }
}
