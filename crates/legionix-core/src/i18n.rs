//! Locale for translated strings served by the crate's YAML bundles.

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Lang {
    En,
    Uk,
}

impl Lang {
    pub fn code(self) -> &'static str {
        match self {
            Lang::En => "en",
            Lang::Uk => "uk",
        }
    }
}

/// Language from the environment locale (`LC_ALL` / `LC_MESSAGES` / `LANG`).
pub fn detect() -> Lang {
    for var in ["LC_ALL", "LC_MESSAGES", "LANG"] {
        if let Ok(val) = std::env::var(var) {
            if val.to_ascii_lowercase().starts_with("uk") {
                return Lang::Uk;
            }
            if !val.is_empty() {
                break;
            }
        }
    }
    Lang::En
}

/// Update the global rust-i18n locale so bare `t!(key)` calls resolve there.
pub fn set(lang: Lang) {
    rust_i18n::set_locale(lang.code());
}

#[cfg(test)]
mod tests {
    /// Dotted paths of every key that carries a value, in source order.
    ///
    /// Deliberately a few lines of parsing rather than a YAML dependency: the
    /// bundles are flat two-level maps, and the point is to compare key sets,
    /// not to interpret the values.
    fn value_keys(bundle: &str) -> std::collections::BTreeSet<String> {
        let mut keys = std::collections::BTreeSet::new();
        let mut path: Vec<(usize, String)> = Vec::new();
        for line in bundle.lines() {
            let trimmed = line.trim_start();
            if trimmed.is_empty() || trimmed.starts_with('#') {
                continue;
            }
            let Some((name, rest)) = trimmed.split_once(':') else {
                // A continuation line of a wrapped value, not a key.
                continue;
            };
            if !name
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-')
                || name.is_empty()
            {
                continue;
            }
            let indent = line.len() - trimmed.len();
            path.retain(|(depth, _)| *depth < indent);
            path.push((indent, name.to_string()));
            if !rest.trim().is_empty() {
                keys.insert(
                    path.iter()
                        .map(|(_, name)| name.as_str())
                        .collect::<Vec<_>>()
                        .join("."),
                );
            }
        }
        keys
    }

    /// Both bundles must define exactly the same keys.
    ///
    /// Reading the prose is not enough to catch this: `auto_apply_preset_desc`
    /// once survived in `uk.yml` with no `en` counterpart and no caller at all,
    /// which is invisible in review and silently falls back to the key name at
    /// runtime.
    #[test]
    fn both_locales_define_the_same_keys() {
        let en = value_keys(include_str!("../locales/en.yml"));
        let uk = value_keys(include_str!("../locales/uk.yml"));
        let only_en: Vec<_> = en.difference(&uk).collect();
        let only_uk: Vec<_> = uk.difference(&en).collect();
        assert!(
            only_en.is_empty() && only_uk.is_empty(),
            "locale key sets diverged.\n  only in en: {only_en:?}\n  only in uk: {only_uk:?}"
        );
    }

    #[test]
    fn the_bundles_are_not_empty_so_a_parse_failure_cannot_pass_silently() {
        // Without this, a parser that returns nothing would make the equality
        // test above trivially true for two empty sets.
        assert!(value_keys(include_str!("../locales/en.yml")).len() > 100);
    }

    #[test]
    fn nested_keys_are_reported_by_their_full_path() {
        let bundle = "en:\n  status:\n    error: \"boom\"\n  plain: yes\n";
        let keys = value_keys(bundle);
        assert!(keys.contains("en.status.error"), "{keys:?}");
        assert!(keys.contains("en.plain"), "{keys:?}");
        // A key that only opens a nested map is not itself a value.
        assert!(!keys.contains("en.status"), "{keys:?}");
    }
}
