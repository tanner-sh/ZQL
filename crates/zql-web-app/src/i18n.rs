//! `zql-web-app` 三语词典（`zh-CN` / `zh-TW` / `en`）。

use zql_core::i18n::{Locale, current_locale};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum WebAppMsg {
    WindowTitle,
    FontRegisterFailed,
}

impl WebAppMsg {
    pub const fn get(self, locale: Locale) -> &'static str {
        match (self, locale) {
            (Self::WindowTitle, Locale::ZhCn) => "ZQL · 数据库工作台",
            (Self::WindowTitle, Locale::ZhTw) => "ZQL · 資料庫工作台",
            (Self::WindowTitle, Locale::En) => "ZQL · Database Workbench",

            (Self::FontRegisterFailed, Locale::ZhCn) => "注册基础 Web 字体失败",
            (Self::FontRegisterFailed, Locale::ZhTw) => "註冊基礎 Web 字型失敗",
            (Self::FontRegisterFailed, Locale::En) => "Failed to register base Web fonts",
        }
    }

    pub fn text(self) -> &'static str {
        self.get(current_locale())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn web_app_dictionary_covers_all_locales() {
        for msg in [WebAppMsg::WindowTitle, WebAppMsg::FontRegisterFailed] {
            for &locale in Locale::ALL {
                let text = msg.get(locale);
                assert!(
                    !text.trim().is_empty(),
                    "missing translation for {msg:?} ({locale:?})"
                );
            }
        }
    }
}
