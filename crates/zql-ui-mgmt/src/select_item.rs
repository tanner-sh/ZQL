//! Re-export shared `PlainSelectItem` from `zql_ui_shell` for `gpui-kit` `Select` controls in
//! `zql-ui-mgmt`.

pub(crate) use zql_ui_shell::PlainSelectItem;

#[cfg(test)]
mod tests {
    use super::*;
    use gpui_kit::{SharedString, component::searchable_list::SearchableListItem};

    #[test]
    fn plain_select_item_exposes_title_value_and_case_insensitive_match() {
        let item = PlainSelectItem::new(500usize, "每页 500 行");
        assert_eq!(item.title(), SharedString::from("每页 500 行"));
        assert_eq!(*item.value(), 500usize);
        assert!(item.matches("500"));
        assert!(!item.matches("1000"));
    }
}
