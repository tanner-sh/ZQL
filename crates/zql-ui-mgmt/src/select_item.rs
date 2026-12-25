//! Generic plain-text `SearchableListItem` helper for `gpui-kit` `Select` controls in `zql-ui-mgmt`.

use gpui_kit::{SharedString, component::searchable_list::SearchableListItem};

/// Lightweight plain-text option for standard enum and list `gpui-kit` `Select` dropdowns.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct PlainSelectItem<T: Clone + PartialEq + 'static> {
    pub value: T,
    pub label: SharedString,
}

impl<T: Clone + PartialEq + 'static> PlainSelectItem<T> {
    pub fn new(value: T, label: impl Into<SharedString>) -> Self {
        Self {
            value,
            label: label.into(),
        }
    }
}

impl<T: Clone + PartialEq + 'static> SearchableListItem for PlainSelectItem<T> {
    type Value = T;

    fn title(&self) -> SharedString {
        self.label.clone()
    }

    fn value(&self) -> &Self::Value {
        &self.value
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn plain_select_item_exposes_title_value_and_case_insensitive_match() {
        let item = PlainSelectItem::new(500usize, "每页 500 行");
        assert_eq!(item.title(), SharedString::from("每页 500 行"));
        assert_eq!(*item.value(), 500usize);
        assert!(item.matches("500"));
        assert!(!item.matches("1000"));
    }
}
