//! Trilingual messages and formatters for `query_builder.rs` (Filter & Sort drawer).

use zql_core::i18n::Locale;

zql_core::define_messages! {
    pub enum QueryBuilderMsg {
        // 14 FilterOperator labels
        OpEq => ("等于 (=)", "等於 (=)", "Equals (=)"),
        OpNe => ("不等于 (!=)", "不等於 (!=)", "Not Equals (!=)"),
        OpContains => ("包含 (LIKE)", "包含 (LIKE)", "Contains (LIKE)"),
        OpNotContains => ("不包含 (NOT LIKE)", "不包含 (NOT LIKE)", "Does Not Contain (NOT LIKE)"),
        OpStartsWith => ("前缀匹配", "開頭為", "Starts With"),
        OpEndsWith => ("后缀匹配", "結尾為", "Ends With"),
        OpGt => ("大于 (>)", "大於 (>)", "Greater Than (>)"),
        OpGte => ("大于等于 (>=)", "大於等於 (>=)", "Greater or Equal (>=)"),
        OpLt => ("小于 (<)", "小於 (<)", "Less Than (<)"),
        OpLte => ("小于等于 (<=)", "小於等於 (<=)", "Less or Equal (<=)"),
        OpBetween => ("区间 (BETWEEN)", "區間 (BETWEEN)", "Between"),
        OpIn => ("集合 (IN)", "集合 (IN)", "In List (IN)"),
        OpIsNull => ("为空 (IS NULL)", "為空 (IS NULL)", "Is NULL"),
        OpIsNotNull => ("非空 (IS NOT NULL)", "非空 (IS NOT NULL)", "Is Not NULL"),

        // Placeholders
        FilterValuePlaceholder => ("筛选值...", "篩選值...", "Filter value..."),
        FilterSecondValuePlaceholder => ("结束值...", "結束值...", "End value..."),

        // Drawer header & sections
        Title => ("筛选与排序构建器", "篩選與排序建構器", "Filter & Sort Builder"),
        LogicLabel => ("条件组合逻辑", "條件組合邏輯", "Match Logic"),
        LogicAndBadge => ("AND 交集", "AND 交集", "AND"),
        LogicOrBadge => ("OR 并集", "OR 聯集", "OR"),
        LogicAndOption => ("满足全部 (AND)", "符合全部 (AND)", "Match All (AND)"),
        LogicOrOption => ("满足任一 (OR)", "符合任一 (OR)", "Match Any (OR)"),
        SelectColumn => ("选择列", "選擇欄位", "Select Column"),
        SelectOperator => ("选择运算符", "選擇運算子", "Select Operator"),
        RemoveFilterTooltip => ("移除此筛选条件", "移除此篩選條件", "Remove filter"),
        MoveSortUpTooltip => ("上移排序优先级", "上移排序優先順序", "Move sort up"),
        MoveSortDownTooltip => ("下移排序优先级", "下移排序優先順序", "Move sort down"),
        RemoveSortTooltip => ("移除此排序规则", "移除此排序規則", "Remove sort"),
        NoValueRequired => (
            "此操作符无需输入比较值",
            "此運算子無需輸入比較值",
            "No value required for this operator"
        ),
        BetweenTo => ("至", "至", "to"),
        InValuesHint => (
            "多个值请使用英文逗号 `,` 分隔",
            "多個值請使用英文逗號 `,` 分隔",
            "Separate multiple values with commas `,`"
        ),
        SelectSortColumn => ("选择排序列", "選擇排序欄位", "Select Sort Column"),
        EmptyFiltersHint => (
            "尚未添加筛选条件，点击右上角「添加筛选」新建规则。",
            "尚未新增篩選條件，點擊右上角「新增篩選」建立規則。",
            "No filters yet. Click \"Add Filter\" above to create one."
        ),
        EmptySortsHint => (
            "尚未配置排序规则，默认按数据库返回顺序展示。",
            "尚未設定排序規則，預設依資料庫回傳順序顯示。",
            "No sort rules configured. Rows are shown in default database order."
        ),
        SqlPreviewBadge => ("SQL 预览", "SQL 預覽", "SQL Preview"),
        SqlPreviewLive => ("实时子句生成", "即時子句產生", "Live clause preview"),
        SqlPreviewEmptyComment => (
            "-- 未设置过滤或排序条件（返回默认表序）",
            "-- 未設定篩選或排序條件（回傳預設資料表順序）",
            "-- No filter or sort clauses configured (default table order)"
        ),
        BtnAddFilter => ("添加筛选", "新增篩選", "Add Filter"),
        BtnAddSort => ("添加排序", "新增排序", "Add Sort"),
        BtnResetAll => ("重置全部", "重設全部", "Reset All"),
        BtnApplyQuery => ("应用查询", "套用查詢", "Apply Query"),
    }
}

pub fn format_filter_section_title(count: usize, locale: Locale) -> String {
    match locale {
        Locale::ZhCn => format!("筛选条件 ({count})"),
        Locale::ZhTw => format!("篩選條件 ({count})"),
        Locale::En => format!("Filters ({count})"),
    }
}

pub fn format_sort_section_title(count: usize, locale: Locale) -> String {
    match locale {
        Locale::ZhCn => format!("多列排序 ({count})"),
        Locale::ZhTw => format!("多欄排序 ({count})"),
        Locale::En => format!("Sort Rules ({count})"),
    }
}
