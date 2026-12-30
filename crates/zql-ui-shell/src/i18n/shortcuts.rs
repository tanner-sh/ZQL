//! Keyboard shortcut categories, labels, and recorder validation messages.

use zql_core::i18n::{Locale, current_locale};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum ShortcutCategory {
    SqlEditor,
    TableEditing,
    WorkbenchNav,
}

impl ShortcutCategory {
    pub const ALL: [Self; 3] = [Self::SqlEditor, Self::TableEditing, Self::WorkbenchNav];

    pub const fn label_for(self, locale: Locale) -> &'static str {
        match self {
            Self::SqlEditor => ShortcutMsg::CatSqlEditor.get(locale),
            Self::TableEditing => ShortcutMsg::CatTableEditing.get(locale),
            Self::WorkbenchNav => ShortcutMsg::CatWorkbenchNav.get(locale),
        }
    }

    pub fn label(self) -> &'static str {
        self.label_for(current_locale())
    }
}

zql_core::define_messages! {
    pub enum ShortcutMsg {
        // Categories
        CatSqlEditor => ("SQL 编辑器", "SQL 編輯器", "SQL Editor"),
        CatTableEditing => ("表数据编辑", "資料表資料編輯", "Table Data Editing"),
        CatWorkbenchNav => ("工作台导航", "工作台導覽", "Workbench Navigation"),

        // Shortcut descriptor labels
        SqlExecute => (
            "执行选中文本或光标所在语句",
            "執行選取文字或游標所在陳述式",
            "Execute selection or statement at cursor"
        ),
        SqlExecuteScript => ("执行整个 SQL 脚本", "執行整個 SQL 指令碼", "Execute entire SQL script"),
        SqlFormat => ("格式化当前 SQL", "格式化目前 SQL", "Format current SQL"),
        SqlToggleComment => (
            "切换行注释（批量 --）",
            "切換行註解（批次 --）",
            "Toggle line comment (--)"
        ),
        SqlToggleBlockComment => (
            "切换块注释（/* ... */）",
            "切換區塊註解（/* ... */）",
            "Toggle block comment (/* ... */)"
        ),
        SqlFind => ("页内查找", "頁內尋找", "Find in editor"),
        SqlFindReplace => ("查找并替换", "尋找與取代", "Find and replace"),
        SqlDuplicateLine => (
            "复制当前行或选区",
            "複製目前行或選取內容",
            "Duplicate line or selection"
        ),
        SqlDeleteLine => (
            "删除当前行或选中行",
            "刪除目前行或選取行",
            "Delete line(s)"
        ),
        SqlMoveLineUp => (
            "向上移动当前行 / 选中行",
            "向上移動目前行 / 選取行",
            "Move line(s) up"
        ),
        SqlMoveLineDown => (
            "向下移动当前行 / 选中行",
            "向下移動目前行 / 選取行",
            "Move line(s) down"
        ),
        SqlJoinLines => ("合并当前行与下一行", "合併目前行與下一行", "Join lines"),
        SqlToggleCase => (
            "切换选中或当前词大小写",
            "切換選取或游標詞大小寫",
            "Toggle case (UPPER / lower)"
        ),
        SqlCompletion => ("触发智能补全浮层", "觸發智慧補全浮層", "Trigger autocomplete popup"),
        SqlGotoDef => (
            "跳转到光标处对象定义",
            "跳轉至游標處物件定義",
            "Go to object definition at cursor"
        ),
        SqlSave => (
            "保存 SQL 草稿 / 提交表编辑",
            "儲存 SQL 草稿 / 提交資料表編輯",
            "Save SQL draft / Commit table edits"
        ),
        TableUndo => ("撤销上一步暂存修改", "復原上一步暫存修改", "Undo last staged edit"),
        TableRedo => ("重做暂存修改", "重做暫存修改", "Redo staged edit"),
        ViewCommandPalette => ("打开命令面板", "開啟命令面板", "Open Command Palette"),
        ViewCommandPaletteGuide => (
            "打开命令面板 / 快捷键说明",
            "開啟命令面板 / 快捷鍵說明",
            "Open Command Palette / Shortcuts Guide"
        ),
        ViewObjectSearch => ("快速跳转数据库对象", "快速跳轉資料庫物件", "Jump to database object"),
        ViewToggleExplorer => (
            "展开 / 收起左侧资源浏览器",
            "展開 / 收合左側資源瀏覽器",
            "Toggle Resource Explorer sidebar"
        ),
        ViewNewSqlTab => ("新建 SQL 查询标签页", "新增 SQL 查詢分頁", "New SQL query tab"),
        ViewCloseTab => ("关闭当前标签页", "關閉目前分頁", "Close active tab"),
        ViewSettings => ("打开系统设置", "開啟系統設定", "Open Settings"),
        ViewToggleTheme => ("切换深色 / 浅色主题", "切換深色 / 淺色主題", "Toggle Light / Dark theme"),
        ViewRefreshExplorer => ("刷新侧栏元数据", "重新整理側邊欄中繼資料", "Refresh sidebar metadata"),
        ViewTab1 => ("切换至第 1 个标签页", "切換至第 1 個分頁", "Switch to tab 1"),
        ViewTab2 => ("切换至第 2 个标签页", "切換至第 2 個分頁", "Switch to tab 2"),
        ViewTab3 => ("切换至第 3 个标签页", "切換至第 3 個分頁", "Switch to tab 3"),
        ViewTab4 => ("切换至第 4 个标签页", "切換至第 4 個分頁", "Switch to tab 4"),
        ViewTab5 => ("切换至第 5 个标签页", "切換至第 5 個分頁", "Switch to tab 5"),
        ViewTab6 => ("切换至第 6 个标签页", "切換至第 6 個分頁", "Switch to tab 6"),
        ViewTab7 => ("切换至第 7 个标签页", "切換至第 7 個分頁", "Switch to tab 7"),
        ViewTab8 => ("切换至第 8 个标签页", "切換至第 8 個分頁", "Switch to tab 8"),
        ViewTab9 => ("切换至第 9 个标签页", "切換至第 9 個分頁", "Switch to tab 9"),
        ViewTabRangeGuide => ("切换至第 1~9 个标签页", "切換至第 1~9 個分頁", "Switch to tabs 1–9"),
        ViewCloseModal => (
            "关闭顶层弹窗或补全浮层",
            "關閉頂層彈窗或補全浮層",
            "Close top modal or completion popup"
        ),

        // Keystroke recorder validation errors
        ErrIncompleteCombo => (
            "请按下完整的快捷键组合",
            "請按下完整的快捷鍵組合",
            "Press a complete key combination"
        ),
        ErrEscapeReserved => (
            "Esc 保留用于关闭弹窗，无法作为自定义快捷键",
            "Esc 保留用於關閉彈窗，無法作為自訂快捷鍵",
            "Esc is reserved for dismissing modals and cannot be customized"
        ),
        ErrModifierRequired => (
            "为避免影响输入，请包含 ⌘ / Ctrl / Alt 修饰键，或使用 F1–F12",
            "為避免影響輸入，請包含 ⌘ / Ctrl / Alt 修飾鍵，或使用 F1–F12",
            "Include ⌘ / Ctrl / Alt or use F1–F12 to avoid interfering with typing"
        ),
    }
}
