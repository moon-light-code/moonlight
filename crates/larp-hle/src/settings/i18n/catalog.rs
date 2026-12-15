use std::collections::HashMap;
use std::sync::OnceLock;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) enum Language {
    En,
    ZhCn,
    ZhTw,
    Es,
    PtBr,
    Fr,
    De,
    Ru,
    It,
    Pl,
    Tr,
    Ko,
}

type Entries = HashMap<&'static str, (&'static str, Option<&'static str>)>;

macro_rules! catalog {
    ($file:literal) => {{
        static ENTRIES: OnceLock<Entries> = OnceLock::new();
        ENTRIES.get_or_init(|| parse(include_str!($file)))
    }};
}

fn parse(source: &'static str) -> Entries {
    source
        .lines()
        .filter(|line| !line.trim().is_empty())
        .filter_map(|line| {
            let mut fields = line.split('\t');
            let key = fields.next()?.trim_start_matches('\u{feff}').trim();
            if key.is_empty() {
                return None;
            }
            let label = fields.next()?.trim();
            let detail = fields.next().map(str::trim);
            Some((key, (label, detail)))
        })
        .collect()
}

impl Language {
    fn from_tag(tag: &str) -> Self {
        let tag = tag.trim().to_ascii_lowercase();
        let mut parts = tag.split(['-', '_']);
        match parts.next().unwrap_or_default() {
            "zh" => {
                if parts
                    .take_while(|part| part.len() > 1)
                    .any(|part| matches!(part, "hant" | "tw" | "hk"))
                {
                    Self::ZhTw
                } else {
                    Self::ZhCn
                }
            }
            "es" => Self::Es,
            "pt" => Self::PtBr,
            "fr" => Self::Fr,
            "de" => Self::De,
            "ru" => Self::Ru,
            "it" => Self::It,
            "pl" => Self::Pl,
            "tr" => Self::Tr,
            "ko" => Self::Ko,
            _ => Self::En,
        }
    }

    fn select(overlay: Option<&str>, game: Option<&str>) -> Self {
        overlay.or(game).map_or(Self::En, Self::from_tag)
    }

    pub(super) fn current() -> Self {
        static LANGUAGE: OnceLock<Language> = OnceLock::new();
        *LANGUAGE.get_or_init(|| {
            let overlay = std::env::var_os("LARP_OVERLAY_LANG");
            let game = std::env::var_os("LARP_GAME_LANGUAGE");
            Self::select(
                overlay
                    .as_deref()
                    .map(|tag| tag.to_str().unwrap_or_default()),
                game.as_deref().and_then(|tag| tag.to_str()),
            )
        })
    }

    fn entries(self) -> Option<&'static Entries> {
        Some(match self {
            Self::En => return None,
            Self::ZhCn => catalog!("zh-CN.tsv"),
            Self::ZhTw => catalog!("zh-TW.tsv"),
            Self::Es => catalog!("es.tsv"),
            Self::PtBr => catalog!("pt-BR.tsv"),
            Self::Fr => catalog!("fr.tsv"),
            Self::De => catalog!("de.tsv"),
            Self::Ru => catalog!("ru.tsv"),
            Self::It => catalog!("it.tsv"),
            Self::Pl => catalog!("pl.tsv"),
            Self::Tr => catalog!("tr.tsv"),
            Self::Ko => catalog!("ko.tsv"),
        })
    }

    pub(super) fn text<'text>(self, key: &str, fallback: &'text str) -> &'text str {
        self.entries()
            .and_then(|entries| entries.get(key))
            .map(|&(label, _)| label)
            .filter(|label| !label.is_empty())
            .unwrap_or(fallback)
    }

    pub(super) fn pair(
        self,
        key: &str,
        fallback: (&'static str, &'static str),
    ) -> (&'static str, &'static str) {
        let Some(&(label, detail)) = self.entries().and_then(|entries| entries.get(key)) else {
            return fallback;
        };
        (
            if label.is_empty() { fallback.0 } else { label },
            detail
                .filter(|detail| !detail.is_empty())
                .unwrap_or(fallback.1),
        )
    }

    pub(super) fn message(self, key: &str, fallback: &str, args: &[(&str, &str)]) -> String {
        let mut template = self.text(key, fallback);
        let mut result = String::new();
        while let Some((prefix, rest)) = template.split_once('{') {
            let Some((name, suffix)) = rest.split_once('}') else {
                break;
            };
            result.push_str(prefix);
            if let Some((_, value)) = args.iter().find(|&&(field, _)| name == field) {
                result.push_str(value);
            } else {
                result.push('{');
                result.push_str(name);
                result.push('}');
            }
            template = suffix;
        }
        result.push_str(template);
        result
    }

    pub(super) fn all_text(self) -> String {
        let Some(entries) = self.entries() else {
            return String::new();
        };
        let mut out = String::new();
        for &(label, detail) in entries.values() {
            out.push_str(label);
            if let Some(d) = detail {
                out.push_str(d);
            }
        }
        out
    }
}

#[cfg(test)]
mod tests {
    use super::Language;

    #[test]
    fn maps_launcher_tags_and_honors_overlay_precedence() {
        for (tag, expected) in [
            ("en-US", Language::En),
            ("zh", Language::ZhCn),
            ("zh-Hans-CN", Language::ZhCn),
            ("zh-TW", Language::ZhTw),
            ("zh-Hant", Language::ZhTw),
            (" ZH_hk ", Language::ZhTw),
            ("es-MX", Language::Es),
            ("pt", Language::PtBr),
            ("pt-PT", Language::PtBr),
            ("fr-CA", Language::Fr),
            ("de-DE", Language::De),
            ("ru", Language::Ru),
            ("it", Language::It),
            ("pl", Language::Pl),
            ("tr", Language::Tr),
            ("ko", Language::Ko),
            ("ar-SA", Language::En),
            ("unknown", Language::En),
            ("zho", Language::En),
        ] {
            assert_eq!(Language::from_tag(tag), expected, "{tag}");
        }
        assert_eq!(Language::select(Some("es"), Some("ko")), Language::Es);
        assert_eq!(Language::select(Some("ar"), Some("ko")), Language::En);
        assert_eq!(Language::select(Some(""), Some("ko")), Language::En);
        assert_eq!(Language::select(None, Some("ko-KR")), Language::Ko);
        assert_eq!(Language::select(None, None), Language::En);
    }

    #[test]
    fn all_catalogs_match_simplified_chinese() {
        let reference = Language::ZhCn.entries().unwrap();
        assert_eq!(reference.len(), 249);
        assert_eq!(
            reference
                .values()
                .filter(|(_, detail)| detail.is_some())
                .count(),
            163
        );
        for language in [
            Language::ZhTw,
            Language::Es,
            Language::PtBr,
            Language::Fr,
            Language::De,
            Language::Ru,
            Language::It,
            Language::Pl,
            Language::Tr,
            Language::Ko,
        ] {
            let entries = language.entries().unwrap();
            assert_eq!(entries.len(), reference.len(), "{language:?}");
            for (&key, &(source, detail)) in reference {
                let &(label, translated_detail) = entries
                    .get(key)
                    .unwrap_or_else(|| panic!("{language:?}: {key}"));
                assert!(!label.is_empty(), "{language:?}: {key}");
                assert_eq!(
                    translated_detail.is_some_and(|text| !text.is_empty()),
                    detail.is_some(),
                    "{language:?}: {key}"
                );
                let fields = |text: &str| {
                    let mut fields: Vec<_> = text
                        .split('{')
                        .skip(1)
                        .filter_map(|rest| rest.split_once('}').map(|(name, _)| name.to_owned()))
                        .collect();
                    fields.sort_unstable();
                    fields
                };
                assert_eq!(fields(label), fields(source), "{language:?}: {key}");
            }
        }
    }

    #[test]
    fn missing_text_falls_back_and_values_are_not_reinterpreted() {
        assert_eq!(Language::Es.text("missing", "English"), "English");
        assert_eq!(
            Language::Es.pair("missing", ("Label", "Detail")),
            ("Label", "Detail")
        );
        assert_eq!(
            Language::En.message(
                "missing",
                "{name}: {value}",
                &[("name", "{value}"), ("value", "X")]
            ),
            "{value}: X"
        );
    }

    #[test]
    fn parse_handles_crlf_bom_and_trimmed_keys() {
        let sample = "\u{feff} key_a \t Label A \t Detail A \r\n\r\nkey_b\tLabel B\r\n \tIgnored\r\n";
        let entries = super::parse(sample);
        assert_eq!(entries.len(), 2);
        assert_eq!(entries.get("key_a"), Some(&("Label A", Some("Detail A"))));
        assert_eq!(entries.get("key_b"), Some(&("Label B", None)));
    }
}
