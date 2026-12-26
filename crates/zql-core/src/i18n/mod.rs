//! Core internationalization primitives for ZQL.
//!
//! This module is strictly zero-I/O and free of async/OS-locale dependencies so every crate in the
//! 12-crate workspace can share [`Locale`], [`LanguagePreference`], thread-scoped locale bindings,
//! compile-time exhaustive trilingual message dictionaries ([`define_messages!`]), and quality
//! validation helpers.

pub mod messages;

use serde::{Deserialize, Deserializer, Serialize, Serializer};
use std::cell::Cell;
use std::fmt;
use std::marker::PhantomData;
use std::str::FromStr;
use std::sync::atomic::{AtomicU8, Ordering};

pub use crate::define_messages;
pub use messages::CoreMsg;

/// Active UI / API / error display language supported by ZQL.
#[repr(u8)]
#[derive(Copy, Clone, Debug, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
pub enum Locale {
    #[serde(rename = "zh-CN")]
    ZhCn = 0,
    #[serde(rename = "zh-TW")]
    ZhTw = 1,
    #[serde(rename = "en")]
    En = 2,
}

impl Locale {
    /// All supported locales in canonical display order.
    pub const ALL: &'static [Locale] = &[Locale::ZhCn, Locale::ZhTw, Locale::En];

    /// Canonical BCP-47 language code (`"zh-CN"`, `"zh-TW"`, `"en"`).
    pub const fn code(self) -> &'static str {
        match self {
            Self::ZhCn => "zh-CN",
            Self::ZhTw => "zh-TW",
            Self::En => "en",
        }
    }

    /// Endonym shown in language selectors regardless of the active locale.
    pub const fn native_name(self) -> &'static str {
        match self {
            Self::ZhCn => "简体中文",
            Self::ZhTw => "繁體中文",
            Self::En => "English",
        }
    }

    /// Stable compact integer representation matching `#[repr(u8)]`.
    pub const fn as_u8(self) -> u8 {
        self as u8
    }

    /// Decode a compact `u8` produced by [`Locale::as_u8`].
    pub const fn from_u8(raw: u8) -> Option<Self> {
        match raw {
            0 => Some(Self::ZhCn),
            1 => Some(Self::ZhTw),
            2 => Some(Self::En),
            _ => None,
        }
    }

    /// Pick one of three static trilingual strings with zero allocation.
    pub const fn text(
        self,
        zh_cn: &'static str,
        zh_tw: &'static str,
        en: &'static str,
    ) -> &'static str {
        match self {
            Self::ZhCn => zh_cn,
            Self::ZhTw => zh_tw,
            Self::En => en,
        }
    }

    /// Parse a BCP-47 / POSIX locale tag (case-insensitive, stripping `.UTF-8` / `@variant`).
    ///
    /// Mapping rules:
    /// - `zh-tw` / `zh-hk` / `zh-mo` / `zh-hant` (including script/region combinations) -> `ZhTw`
    /// - `zh` / `zh-cn` / `zh-sg` / `zh-hans` -> `ZhCn`
    /// - `en` / `en-*` -> `En`
    /// - Any other tag (e.g. `ja-JP`, `fr-FR`, `C`, `POSIX`, `*`) -> `None`
    pub fn from_bcp47_tag(tag: &str) -> Option<Self> {
        let trimmed = tag.trim();
        if trimmed.is_empty() {
            return None;
        }
        // Strip POSIX encoding (`.UTF-8`) and modifier (`@euro` / `@variant`).
        let base = trimmed.split(['.', '@']).next().unwrap_or("").trim();
        if base.is_empty() {
            return None;
        }

        let normalized = base.to_ascii_lowercase().replace('_', "-");
        let subtags: Vec<&str> = normalized.split('-').collect();
        if subtags.iter().any(|s| s.is_empty()) {
            return None;
        }

        match subtags[0] {
            "en" => Some(Self::En),
            "zh" => {
                let rest = &subtags[1..];
                // Explicit script subtag takes precedence over region if both appear.
                if rest.contains(&"hant") {
                    Some(Self::ZhTw)
                } else if rest.contains(&"hans") {
                    Some(Self::ZhCn)
                } else if rest.iter().any(|s| matches!(*s, "tw" | "hk" | "mo")) {
                    Some(Self::ZhTw)
                } else {
                    Some(Self::ZhCn)
                }
            }
            _ => None,
        }
    }

    /// Resolve the first matching [`Locale`] from an ordered sequence of BCP-47 / POSIX tags.
    pub fn from_bcp47_tags<I, S>(tags: I) -> Option<Self>
    where
        I: IntoIterator<Item = S>,
        S: AsRef<str>,
    {
        for tag in tags {
            if let Some(locale) = Self::from_bcp47_tag(tag.as_ref()) {
                return Some(locale);
            }
        }
        None
    }

    /// Resolve a sequence of OS / environment locale tags into a concrete [`Locale`],
    /// falling back to [`Locale::En`] when neither Chinese nor English matches.
    pub fn resolve_system_tags<I, S>(tags: I) -> Self
    where
        I: IntoIterator<Item = S>,
        S: AsRef<str>,
    {
        Self::from_bcp47_tags(tags).unwrap_or(Self::En)
    }

    /// Parse an HTTP `Accept-Language` header respecting `q=` quality weights (RFC 9110 §12.5.4).
    ///
    /// Entries with `q=0` or invalid `q` weights are ignored; ties break by first occurrence.
    pub fn from_accept_language(header: &str) -> Option<Self> {
        let mut best: Option<(Self, f32)> = None;

        for raw_item in header.split(',') {
            let item = raw_item.trim();
            if item.is_empty() {
                continue;
            }
            let mut parts = item.split(';');
            let range = parts.next().unwrap_or("").trim();
            if range.is_empty() || range == "*" {
                continue;
            }

            let mut weight: f32 = 1.0;
            let mut valid = true;
            for param in parts {
                let param = param.trim();
                if param.is_empty() {
                    continue;
                }
                if let Some((key, val)) = param.split_once('=')
                    && key.trim().eq_ignore_ascii_case("q")
                {
                    match val.trim().parse::<f32>() {
                        Ok(q) if q.is_finite() && (0.0..=1.0).contains(&q) => {
                            weight = q;
                        }
                        _ => {
                            valid = false;
                            break;
                        }
                    }
                }
            }
            if !valid || weight <= 0.0 {
                continue;
            }

            if let Some(locale) = Self::from_bcp47_tag(range) {
                match best {
                    None => best = Some((locale, weight)),
                    Some((_, best_q)) if weight > best_q => best = Some((locale, weight)),
                    _ => {}
                }
            }
        }

        best.map(|(locale, _)| locale)
    }
}

impl fmt::Display for Locale {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.code())
    }
}

impl FromStr for Locale {
    type Err = String;

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        Self::from_bcp47_tag(s)
            .ok_or_else(|| messages::format_unsupported_locale(s, current_locale()))
    }
}

/// Persisted user language preference stored in `<ZQL_HOME>/preferences.json`.
#[derive(Copy, Clone, Debug, PartialEq, Eq, Hash, Default)]
pub enum LanguagePreference {
    #[default]
    System,
    ZhCn,
    ZhTw,
    En,
}

impl LanguagePreference {
    /// All selectable language preferences in UI dropdown order.
    pub const ALL: &'static [LanguagePreference] = &[
        LanguagePreference::System,
        LanguagePreference::ZhCn,
        LanguagePreference::ZhTw,
        LanguagePreference::En,
    ];

    /// Canonical serialized string representation (`"system"`, `"zh-CN"`, `"zh-TW"`, `"en"`).
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::System => "system",
            Self::ZhCn => "zh-CN",
            Self::ZhTw => "zh-TW",
            Self::En => "en",
        }
    }

    /// Parse a preference string tolerating BCP-47 aliases; unknown values fall back to [`Self::System`].
    pub fn parse(raw: &str) -> Self {
        let trimmed = raw.trim();
        if trimmed.is_empty()
            || trimmed.eq_ignore_ascii_case("system")
            || trimmed.eq_ignore_ascii_case("auto")
        {
            return Self::System;
        }
        match Locale::from_bcp47_tag(trimmed) {
            Some(Locale::ZhCn) => Self::ZhCn,
            Some(Locale::ZhTw) => Self::ZhTw,
            Some(Locale::En) => Self::En,
            None => Self::System,
        }
    }

    /// Resolve this preference against detected OS / environment locale tags.
    pub fn resolve<I, S>(self, system_tags: I) -> Locale
    where
        I: IntoIterator<Item = S>,
        S: AsRef<str>,
    {
        match self {
            Self::System => Locale::resolve_system_tags(system_tags),
            Self::ZhCn => Locale::ZhCn,
            Self::ZhTw => Locale::ZhTw,
            Self::En => Locale::En,
        }
    }
}

impl fmt::Display for LanguagePreference {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

impl From<Locale> for LanguagePreference {
    fn from(locale: Locale) -> Self {
        match locale {
            Locale::ZhCn => Self::ZhCn,
            Locale::ZhTw => Self::ZhTw,
            Locale::En => Self::En,
        }
    }
}

impl Serialize for LanguagePreference {
    fn serialize<S>(&self, serializer: S) -> Result<S::Ok, S::Error>
    where
        S: Serializer,
    {
        serializer.serialize_str(self.as_str())
    }
}

impl<'de> Deserialize<'de> for LanguagePreference {
    fn deserialize<D>(deserializer: D) -> Result<Self, D::Error>
    where
        D: Deserializer<'de>,
    {
        let raw = String::deserialize(deserializer)?;
        Ok(Self::parse(&raw))
    }
}

// ── Concurrency-safe global default + thread-local locale scope ──────────────

struct AtomicLocale(AtomicU8);

impl AtomicLocale {
    const fn new(initial: Locale) -> Self {
        Self(AtomicU8::new(initial.as_u8()))
    }

    fn get(&self) -> Locale {
        Locale::from_u8(self.0.load(Ordering::Acquire)).unwrap_or(Locale::ZhCn)
    }

    fn set(&self, locale: Locale) {
        self.0.store(locale.as_u8(), Ordering::Release);
    }
}

/// Process-wide fallback locale. Defaults to [`Locale::ZhCn`] so parallel test suites retain a
/// deterministic baseline while UI/server/CLI entrypoints initialize it on startup.
static DEFAULT_LOCALE: AtomicLocale = AtomicLocale::new(Locale::ZhCn);

thread_local! {
    static SCOPED_LOCALE: Cell<Option<Locale>> = const { Cell::new(None) };
}

/// Return the process-wide default [`Locale`].
pub fn default_locale() -> Locale {
    DEFAULT_LOCALE.get()
}

/// Update the process-wide default [`Locale`].
///
/// Parallel unit tests should prefer [`with_locale`] or [`enter_locale`] instead of mutating
/// the global default.
pub fn set_default_locale(locale: Locale) {
    DEFAULT_LOCALE.set(locale);
}

/// Return the active thread-local [`Locale`] override, if any.
pub fn scoped_locale() -> Option<Locale> {
    SCOPED_LOCALE.with(Cell::get)
}

/// Return the effective [`Locale`] for the current thread (`scoped_locale` if set, otherwise
/// `default_locale`).
pub fn current_locale() -> Locale {
    scoped_locale().unwrap_or_else(default_locale)
}

/// Convenience shortcut to pick a static trilingual string using [`current_locale`].
pub fn text(zh_cn: &'static str, zh_tw: &'static str, en: &'static str) -> &'static str {
    current_locale().text(zh_cn, zh_tw, en)
}

/// RAII guard restoring the previous thread-local locale on [`Drop`].
///
/// Intentionally `!Send` so it cannot be accidentally held across `.await` suspension points.
/// Async request wrappers (e.g. `zql-server` middleware) create and drop a `LocaleGuard`
/// synchronously inside `Future::poll`.
#[must_use = "LocaleGuard immediately restores the previous locale when dropped"]
pub struct LocaleGuard {
    previous: Option<Locale>,
    _not_send: PhantomData<*mut ()>,
}

impl Drop for LocaleGuard {
    fn drop(&mut self) {
        let _ = SCOPED_LOCALE.try_with(|cell| cell.set(self.previous));
    }
}

/// Enter a thread-local [`Locale`] scope until the returned [`LocaleGuard`] is dropped.
pub fn enter_locale(locale: Locale) -> LocaleGuard {
    let previous = SCOPED_LOCALE.with(|cell| cell.replace(Some(locale)));
    LocaleGuard {
        previous,
        _not_send: PhantomData,
    }
}

/// Execute `f` with `locale` active on the current thread, restoring any outer locale even on panic.
pub fn with_locale<T>(locale: Locale, f: impl FnOnce() -> T) -> T {
    let _guard = enter_locale(locale);
    f()
}

// ── Compile-time exhaustive trilingual message macro ─────────────────────────

/// Define a strongly-typed trilingual message enum with compile-time exhaustiveness across
/// `(zh_cn, zh_tw, en)`.
///
/// Generated items on the enum:
/// - `pub const ALL: &'static [Self]`
/// - `pub const fn get(self, locale: zql_core::i18n::Locale) -> &'static str`
/// - `pub fn text(self) -> &'static str` (uses `zql_core::i18n::current_locale()`)
#[macro_export]
macro_rules! define_messages {
    (
        $(#[$meta:meta])*
        $vis:vis enum $name:ident {
            $(
                $(#[$variant_meta:meta])*
                $variant:ident => ($zh_cn:expr, $zh_tw:expr, $en:expr)
            ),* $(,)?
        }
    ) => {
        $(#[$meta])*
        #[derive(Copy, Clone, Debug, PartialEq, Eq, Hash)]
        $vis enum $name {
            $(
                $(#[$variant_meta])*
                $variant,
            )*
        }

        impl $name {
            #[allow(dead_code)]
            pub const ALL: &'static [Self] = &[
                $(Self::$variant,)*
            ];

            #[allow(dead_code)]
            pub const fn get(self, locale: $crate::i18n::Locale) -> &'static str {
                match self {
                    $(
                        Self::$variant => locale.text($zh_cn, $zh_tw, $en),
                    )*
                }
            }

            #[allow(dead_code)]
            pub fn text(self) -> &'static str {
                self.get($crate::i18n::current_locale())
            }
        }
    };
}

// ── Pluralization & dictionary quality helpers ───────────────────────────────

/// Select singular (`count == 1`) vs plural English form.
pub fn en_plural<'a, N>(count: N, singular: &'a str, plural: &'a str) -> &'a str
where
    N: TryInto<u128>,
{
    match count.try_into() {
        Ok(1) => singular,
        _ => plural,
    }
}

/// Return `true` if `s` contains any CJK ideograph or fullwidth/CJK punctuation character.
pub fn contains_cjk(s: &str) -> bool {
    s.chars().any(|c| {
        matches!(
            c as u32,
            0x3000..=0x303F
                | 0x3400..=0x4DBF
                | 0x4E00..=0x9FFF
                | 0xF900..=0xFAFF
                | 0xFF00..=0xFFEF
                | 0x20000..=0x2FA1F
        )
    })
}

/// Validate one trilingual dictionary entry:
/// - all three locales must be non-empty after trimming;
/// - the English text must not contain CJK ideographs or fullwidth Chinese punctuation.
pub fn validate_trilingual_entry(
    key: &str,
    zh_cn: &str,
    zh_tw: &str,
    en: &str,
) -> Result<(), String> {
    if zh_cn.trim().is_empty() {
        return Err(format!("{key}: zh-CN translation is empty"));
    }
    if zh_tw.trim().is_empty() {
        return Err(format!("{key}: zh-TW translation is empty"));
    }
    if en.trim().is_empty() {
        return Err(format!("{key}: en translation is empty"));
    }
    if contains_cjk(en) {
        return Err(format!(
            "{key}: en translation contains CJK characters: {en:?}"
        ));
    }
    Ok(())
}

/// Panic if a single trilingual dictionary entry fails [`validate_trilingual_entry`].
pub fn assert_trilingual_entry(key: &str, zh_cn: &str, zh_tw: &str, en: &str) {
    if let Err(err) = validate_trilingual_entry(key, zh_cn, zh_tw, en) {
        panic!("{err}");
    }
}

/// Validate all entries of a [`define_messages!`] dictionary, returning every violation found.
pub fn validate_messages<M>(
    all: &[M],
    get: impl Fn(M, Locale) -> &'static str,
) -> Result<(), Vec<String>>
where
    M: Copy + fmt::Debug,
{
    let mut errors = Vec::new();
    for &msg in all {
        if let Err(err) = validate_trilingual_entry(
            &format!("{msg:?}"),
            get(msg, Locale::ZhCn),
            get(msg, Locale::ZhTw),
            get(msg, Locale::En),
        ) {
            errors.push(err);
        }
    }
    if errors.is_empty() {
        Ok(())
    } else {
        Err(errors)
    }
}

/// Assert every message in a [`define_messages!`] dictionary is non-empty in all three locales
/// and free of CJK characters in English.
pub fn assert_messages_valid<M>(all: &[M], get: impl Fn(M, Locale) -> &'static str)
where
    M: Copy + fmt::Debug,
{
    if let Err(errors) = validate_messages(all, get) {
        panic!(
            "i18n dictionary validation failed ({} error(s)):\n{}",
            errors.len(),
            errors.join("\n")
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn locale_codes_native_names_and_u8_roundtrip() {
        assert_eq!(Locale::ALL, &[Locale::ZhCn, Locale::ZhTw, Locale::En]);
        assert_eq!(Locale::ZhCn.code(), "zh-CN");
        assert_eq!(Locale::ZhTw.code(), "zh-TW");
        assert_eq!(Locale::En.code(), "en");
        assert_eq!(Locale::ZhCn.native_name(), "简体中文");
        assert_eq!(Locale::ZhTw.native_name(), "繁體中文");
        assert_eq!(Locale::En.native_name(), "English");

        for &loc in Locale::ALL {
            assert_eq!(Locale::from_u8(loc.as_u8()), Some(loc));
            assert_eq!(loc.to_string(), loc.code());
            let json = serde_json::to_string(&loc).unwrap();
            assert_eq!(json, format!("\"{}\"", loc.code()));
            let parsed: Locale = serde_json::from_str(&json).unwrap();
            assert_eq!(parsed, loc);
        }
        assert_eq!(Locale::from_u8(99), None);
    }

    #[test]
    fn bcp47_tag_parsing_and_system_fallback() {
        for tag in [
            "zh",
            "ZH",
            "zh-CN",
            "zh_cn",
            "zh-cn.UTF-8",
            "zh_CN.UTF-8@variant",
            "zh-SG",
            "zh-Hans",
            "zh-Hans-HK",
        ] {
            assert_eq!(Locale::from_bcp47_tag(tag), Some(Locale::ZhCn), "{tag}");
        }
        for tag in [
            "zh-TW",
            "zh_tw",
            "zh-tw.UTF-8",
            "zh-HK",
            "zh_HK@euro",
            "zh-MO",
            "zh-Hant",
            "zh-Hant-CN",
            "zh-Hant-TW",
        ] {
            assert_eq!(Locale::from_bcp47_tag(tag), Some(Locale::ZhTw), "{tag}");
        }
        for tag in ["en", "EN", "en-US", "en_GB.UTF-8", "en-AU@posix"] {
            assert_eq!(Locale::from_bcp47_tag(tag), Some(Locale::En), "{tag}");
        }
        for tag in [
            "",
            "   ",
            "ja-JP",
            "fr-FR",
            "de_DE.UTF-8",
            "C",
            "POSIX",
            "*",
            "zh--CN",
        ] {
            assert_eq!(Locale::from_bcp47_tag(tag), None, "{tag}");
        }

        // Priority scan and fallback to English on unsupported OS locales
        assert_eq!(
            Locale::from_bcp47_tags(["ja-JP", "zh-Hant-TW", "en-US"]),
            Some(Locale::ZhTw)
        );
        assert_eq!(Locale::from_bcp47_tags(["ja-JP", "ko-KR"]), None);
        assert_eq!(Locale::resolve_system_tags(["ja-JP", "de-DE"]), Locale::En);
        assert_eq!(
            Locale::resolve_system_tags(std::iter::empty::<&str>()),
            Locale::En
        );
        assert_eq!(
            Locale::resolve_system_tags(["C", "zh_CN.UTF-8"]),
            Locale::ZhCn
        );
    }

    #[test]
    fn accept_language_respects_q_weights_and_order() {
        assert_eq!(
            Locale::from_accept_language("zh-CN;q=0.5, zh-TW;q=0.9, en;q=0.8"),
            Some(Locale::ZhTw)
        );
        assert_eq!(
            Locale::from_accept_language("ja-JP, fr-FR;q=0.9, en-GB;q=0.7"),
            Some(Locale::En)
        );
        assert_eq!(
            Locale::from_accept_language("zh-TW;q=0, zh-CN;q=0.4"),
            Some(Locale::ZhCn)
        );
        // Tie breaks by order of appearance
        assert_eq!(
            Locale::from_accept_language("en-US;q=0.8, zh-CN;q=0.8"),
            Some(Locale::En)
        );
        assert_eq!(
            Locale::from_accept_language("zh-HK;q=1.0, en;q=1.0"),
            Some(Locale::ZhTw)
        );
        // Unsupported or invalid weights
        assert_eq!(Locale::from_accept_language("fr-FR, de-DE;q=0.8"), None);
        assert_eq!(Locale::from_accept_language("*;q=0.5"), None);
        assert_eq!(
            Locale::from_accept_language("zh-TW;q=invalid, en-US;q=0.5"),
            Some(Locale::En)
        );
    }

    #[test]
    fn language_preference_parsing_serde_and_resolution() {
        assert_eq!(LanguagePreference::default(), LanguagePreference::System);
        assert_eq!(LanguagePreference::ALL.len(), 4);
        assert_eq!(
            LanguagePreference::parse("system"),
            LanguagePreference::System
        );
        assert_eq!(
            LanguagePreference::parse("AUTO"),
            LanguagePreference::System
        );
        assert_eq!(LanguagePreference::parse("zh-CN"), LanguagePreference::ZhCn);
        assert_eq!(
            LanguagePreference::parse("zh-Hans"),
            LanguagePreference::ZhCn
        );
        assert_eq!(LanguagePreference::parse("zh-TW"), LanguagePreference::ZhTw);
        assert_eq!(
            LanguagePreference::parse("zh-Hant"),
            LanguagePreference::ZhTw
        );
        assert_eq!(LanguagePreference::parse("zh-HK"), LanguagePreference::ZhTw);
        assert_eq!(LanguagePreference::parse("en-US"), LanguagePreference::En);
        assert_eq!(
            LanguagePreference::parse("ja-JP"),
            LanguagePreference::System
        );
        assert_eq!(LanguagePreference::parse(""), LanguagePreference::System);

        // Explicit preferences ignore system tags; System resolves via tags with English fallback
        assert_eq!(LanguagePreference::ZhTw.resolve(["en-US"]), Locale::ZhTw);
        assert_eq!(LanguagePreference::En.resolve(["zh-CN"]), Locale::En);
        assert_eq!(LanguagePreference::System.resolve(["zh-HK"]), Locale::ZhTw);
        assert_eq!(LanguagePreference::System.resolve(["fr-FR"]), Locale::En);

        // Serde roundtrip and alias tolerance
        for &pref in LanguagePreference::ALL {
            let json = serde_json::to_string(&pref).unwrap();
            assert_eq!(json, format!("\"{}\"", pref.as_str()));
            let roundtrip: LanguagePreference = serde_json::from_str(&json).unwrap();
            assert_eq!(roundtrip, pref);
        }
        assert_eq!(
            serde_json::from_str::<LanguagePreference>("\"zh-Hant\"").unwrap(),
            LanguagePreference::ZhTw
        );
        assert_eq!(
            serde_json::from_str::<LanguagePreference>("\"unknown-lang\"").unwrap(),
            LanguagePreference::System
        );
    }

    #[test]
    fn thread_local_locale_scope_nests_and_recovers_on_panic() {
        assert_eq!(default_locale(), Locale::ZhCn);
        assert_eq!(scoped_locale(), None);
        assert_eq!(current_locale(), Locale::ZhCn);

        let local_atomic = AtomicLocale::new(Locale::ZhCn);
        assert_eq!(local_atomic.get(), Locale::ZhCn);
        local_atomic.set(Locale::ZhTw);
        assert_eq!(local_atomic.get(), Locale::ZhTw);
        local_atomic.set(Locale::En);
        assert_eq!(local_atomic.get(), Locale::En);

        with_locale(Locale::En, || {
            assert_eq!(scoped_locale(), Some(Locale::En));
            assert_eq!(current_locale(), Locale::En);
            with_locale(Locale::ZhTw, || {
                assert_eq!(current_locale(), Locale::ZhTw);
            });
            assert_eq!(current_locale(), Locale::En);
        });
        assert_eq!(scoped_locale(), None);
        assert_eq!(current_locale(), Locale::ZhCn);

        let panic_res = std::panic::catch_unwind(|| {
            with_locale(Locale::En, || {
                assert_eq!(current_locale(), Locale::En);
                panic!("simulated panic inside scoped locale");
            });
        });
        assert!(panic_res.is_err());
        assert_eq!(scoped_locale(), None);
        assert_eq!(current_locale(), Locale::ZhCn);
    }

    #[test]
    fn define_messages_and_quality_validators_work() {
        define_messages! {
            enum SampleMsg {
                Greeting => ("你好", "你好", "Hello"),
                Save => ("保存", "儲存", "Save"),
            }
        }

        assert_eq!(SampleMsg::ALL.len(), 2);
        assert_eq!(SampleMsg::Save.get(Locale::ZhCn), "保存");
        assert_eq!(SampleMsg::Save.get(Locale::ZhTw), "儲存");
        assert_eq!(SampleMsg::Save.get(Locale::En), "Save");
        with_locale(Locale::ZhTw, || {
            assert_eq!(SampleMsg::Save.text(), "儲存");
        });
        assert_messages_valid(SampleMsg::ALL, SampleMsg::get);

        assert_eq!(en_plural(0, "row", "rows"), "rows");
        assert_eq!(en_plural(1, "row", "rows"), "row");
        assert_eq!(en_plural(2usize, "row", "rows"), "rows");
        assert_eq!(en_plural(1u64, "time", "times"), "time");

        assert!(contains_cjk("Hello 中文"));
        assert!(contains_cjk("Hello：world"));
        assert!(!contains_cjk("Hello: world (123)"));
        assert!(validate_trilingual_entry("bad_empty", "", "繁", "En").is_err());
        assert!(validate_trilingual_entry("bad_cjk", "简", "繁", "English 中文").is_err());
    }

    #[test]
    fn core_dictionary_is_complete_and_clean() {
        assert_messages_valid(CoreMsg::ALL, CoreMsg::get);
    }

    #[test]
    fn core_formatters_produce_valid_trilingual_output() {
        for &loc in Locale::ALL {
            with_locale(loc, || {
                let samples = [
                    messages::format_unsupported_locale("xx", loc),
                    messages::format_unsupported_driver_mode("weird"),
                    messages::format_unsupported_db_type("weird"),
                    messages::format_unsupported_export_format("weird"),
                    messages::format_unsupported_routine_param_mode("weird"),
                    messages::format_unsupported_archive_conflict_mode("weird"),
                    messages::format_unsupported_restore_conflict_mode("weird"),
                    messages::format_unsupported_migration_conflict_mode("weird"),
                    messages::format_guard_readonly("prod-ro"),
                    messages::format_guard_production("prod-db"),
                    messages::format_guard_unscoped_mutations(1),
                    messages::format_guard_unscoped_mutations(3),
                    messages::format_duration_seconds(12, loc),
                    messages::format_duration_seconds(125, loc),
                    messages::format_duration_seconds(3720, loc),
                    messages::format_idle_duration("5s", loc),
                    messages::format_session_summary_all_active(0, loc),
                    messages::format_session_summary_all_active(1, loc),
                    messages::format_session_summary_all_active(4, loc),
                    messages::format_session_summary_mixed(5, 2, 3, loc),
                    messages::format_token_invalid_format(CoreMsg::TokenKindRowLocator),
                    messages::format_token_invalid_sig_encoding(CoreMsg::TokenKindTableCursor),
                    messages::format_token_sig_verify_failed(CoreMsg::TokenKindRowLocator),
                    messages::format_token_payload_decode_failed(CoreMsg::TokenKindTableCursor),
                    messages::format_token_payload_invalid(CoreMsg::TokenKindRowLocator),
                    messages::format_token_serialize_failed("eof"),
                    messages::format_cron_invalid_date("32"),
                    messages::format_cron_invalid_expr("* *"),
                    messages::format_cron_unknown_timezone("Mars/Phobos"),
                    messages::format_cron_invalid_field("x"),
                    messages::format_cron_invalid_step("*/0"),
                    messages::format_cron_invalid_range("5-2"),
                    messages::format_cron_out_of_range("99"),
                    messages::format_cron_empty_field(""),
                    messages::format_cron_invalid_number("abc"),
                    messages::format_join_history_hits(1),
                    messages::format_join_history_hits(7),
                    messages::format_join_same_name_pk("orders", "org_id", "orgs"),
                    messages::format_join_id_suffix("orders", "user_id", "users", "user"),
                    messages::format_export_create_dir_failed("io"),
                    messages::format_export_create_tmp_failed("io"),
                    messages::format_export_flush_failed("io"),
                    messages::format_export_finalize_tmp_failed("io"),
                    messages::format_export_rename_failed("io"),
                    messages::format_export_write_data_failed("io"),
                    messages::format_export_json_write_failed("io"),
                    messages::format_export_json_key_failed("err"),
                    messages::format_export_json_num_failed("err"),
                    messages::format_export_json_float_failed("err"),
                    messages::format_export_json_str_failed("err"),
                    messages::format_xlsx_write_failed("io"),
                    messages::format_xlsx_write_sheet_failed("io"),
                    messages::format_xlsx_write_data_failed("io"),
                    messages::format_xlsx_finish_failed("io"),
                    messages::format_xlsx_open_failed("zip"),
                    messages::format_xlsx_missing_sheet("xl/worksheets/sheet1.xml"),
                    messages::format_xlsx_parse_workbook_failed("xml"),
                    messages::format_xlsx_parse_rels_failed("xml"),
                    messages::format_xlsx_parse_shared_strings_failed("xml"),
                    messages::format_xlsx_parse_shared_strings_xml_failed("xml"),
                    messages::format_xlsx_parse_styles_failed("xml"),
                    messages::format_xlsx_parse_cell_failed("xml"),
                    messages::format_xlsx_parse_sheet_xml_failed("xml"),
                ];
                for s in samples {
                    assert!(!s.trim().is_empty(), "empty formatter output for {loc:?}");
                    if loc == Locale::En {
                        assert!(!contains_cjk(&s), "English formatter leaked CJK: {s}");
                    }
                }
            });
        }
    }
}
