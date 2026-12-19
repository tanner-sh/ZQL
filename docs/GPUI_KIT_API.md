# GPUI 0.3.0 + GPUI Kit 1.0.0 Verified API Reference

Verified directly against installed crate sources (`gpui 0.3.0`, `gpui_platform 0.3.0`, `gpui-base 1.0.0`, `gpui-component 1.0.0`, `gpui-kit-assets 1.0.0`, `gpui-kit 1.0.0`) on macOS 27.3 (`arm64`) with `rustc 1.100.1`, Command Line Tools only (no full Xcode).

---

## 1. Cargo.toml & Crate Facade

```toml
[package]
edition = "2024"

[dependencies]
gpui-kit = { version = "1.0.0", default-features = false, features = ["gpui-pre", "component", "assets"] }
```

- `gpui-kit` re-exports everything under one dependency:
  - `gpui_kit::*` → `gpui 0.3.0` + facade-aware `actions!` / derive macros (`Action`, `IntoElement`, `Render`, etc.)
  - `gpui_kit::platform` → `gpui_platform 0.3.0` (with `font-kit` + **`runtime_shaders`** enabled, avoiding `xcrun metal` / Xcode requirement)
  - `gpui_kit::base` → `gpui-base 1.0.0` (headless primitives & `Root`)
  - `gpui_kit::component` → `gpui-component 1.0.0` (75+ styled widgets)
  - `gpui_kit::assets` → `gpui-kit-assets 1.0.0` (1,829 bundled Lucide SVG icons + `Assets`)
- Optional `gpui-kit` features for syntax highlighting:
  - **`tree-sitter-sql`** (VERIFIED clean build on macOS 27.3 without `cmake` — compiles `tree-sitter 0.27.3`, `tree-sitter-sequel 0.3.13`, and `tree-sitter-json 0.24.8` via Apple `clang`/`cc`). Enables both `Language::Sql` (`"sql"`) and `Language::Json` (`"json"`).
  - Recommended `Cargo.toml` for UI crates using the SQL editor:
    ```toml
    gpui-kit = { version = "1.0.0", default-features = false, features = ["gpui-pre", "component", "assets", "tree-sitter-sql"] }
    ```
  - Without `tree-sitter` or `syntect`, `gpui-component`'s `input_highlighter_factory()` is a no-op stub (`|_| None`), so `EditorState::new(window, cx).language("sql")` would render unhighlighted plain text. With `"tree-sitter-sql"` enabled, `gpui_kit::init(cx)` automatically wires Tree-sitter SQL & JSON highlighting into `EditorState::new(window, cx).language("sql")` and `.language("json")`.
  - Keep unused `tree-sitter-languages` / `syntect` / `speech` features off for fast compile times.
- For headless UI tests in `[dev-dependencies]`: `gpui-kit = { version = "1.0.0", features = ["test-support"] }`.

---

## 2. App Bootstrap, Window Opening & `Root`

```rust
use gpui_kit::{component::label::Label, *};

fn main() {
    gpui_kit::application()
        .with_assets(gpui_kit::assets::Assets) // REQUIRED: without this, component icons render blank
        .run(|cx: &mut App| {
            gpui_kit::init(cx); // Initializes theme, RootPlugin (overlay layers), keybindings, all widgets

            let bounds = Bounds::centered(None, size(px(1200.0), px(800.0)), cx);
            gpui_kit::open_window(
                WindowOptions {
                    window_bounds: Some(WindowBounds::Windowed(bounds)),
                    titlebar: Some(TitlebarOptions {
                        title: Some("NewDataDev".into()),
                        appears_transparent: true,
                        ..Default::default()
                    }),
                    ..Default::default()
                },
                cx,
                |_window, cx| cx.new(|cx| AppView::new(cx)),
            )
            .detach_and_log_err(cx);
            cx.activate(true);
        });
}
```

### Crucial `Root` Behavior in `gpui-kit 1.0.0`
- **`gpui_kit::open_window` automatically wraps your view in `gpui_base::Root`**. Return your app content `Entity<V>` directly — do **not** wrap it in `Root::new(...)` again.
- **No manual layer rendering**: `Root::render_dialog_layer` / `Root::render_notification_layer` / `Root::render_sheet_layer` **do not exist** in 1.0.0. `gpui_kit::init(cx)` registers `WindowStateHost` as a `RootPlugin` on `gpui_base::Root`, which automatically:
  - Renders dialog, sheet, notification, tooltip, touch-selection, and fallback native-menu layers above your content.
  - Sets `window.set_rem_size(cx.theme().font_size)`, root surface background/foreground/font-family, and client window borders.
- If using `cx.open_window(...)` directly (instead of `gpui_kit::open_window`), wrap your root view once: `cx.new(|cx| gpui_kit::component::Root::new(view, window, cx))`.
- Both `cx.open_window` and `gpui_kit::open_window` are **async** in GPUI 0.3 (returning `Task<Result<...>>`) — always `.detach()` or `.detach_and_log_err(cx)` (dropping the task cancels window creation!).

---

## 3. Theme (`gpui_kit::component::theme` & `ActiveTheme`)

Import `use gpui_kit::component::{ActiveTheme as _, Theme, ThemeMode};`.

- **Read current theme** (inside render/callbacks where `cx: &App` or `&mut Context<T>`):
  - `cx.theme().background`, `cx.theme().foreground`, `cx.theme().border`, `cx.theme().muted`, `cx.theme().muted_foreground`
  - `cx.theme().primary`, `cx.theme().primary_foreground`, `cx.theme().secondary`, `cx.theme().accent`, `cx.theme().accent_foreground`
  - `cx.theme().danger`, `cx.theme().warning`, `cx.theme().success`, `cx.theme().info`
  - `cx.theme().popover`, `cx.theme().popover_foreground`, `cx.theme().input`, `cx.theme().ring`
  - `cx.theme().list`, `cx.theme().list_hover`, `cx.theme().list_active`, `cx.theme().list_active_border`, `cx.theme().list_even`, `cx.theme().list_head`
  - `cx.theme().font_family`, `cx.theme().font_size`, `cx.theme().mono_font_family`, `cx.theme().mono_font_size`, `cx.theme().radius`, `cx.theme().radius_lg`
  - `cx.theme().is_dark()` / `cx.theme().mode`
- **Switch light/dark/system mode**:
  - `Theme::change(ThemeMode::Dark, None, cx);` (or `ThemeMode::Light`)
  - `Theme::sync_system_appearance(Some(window), cx);`
- **Mutate theme safely**: Always use `Theme::update(cx, |theme| { ... })` (not `Theme::global_mut`), so `Theme::colors`, `Theme::tokens`, `gpui_base::Theme`, and window refreshes stay synchronized.

---

## 4. Text Inputs: `Input`, `Textarea`, and `Editor` (`gpui_kit::component::input`)

In 1.0.0, the three text controls have distinct state types (all type aliases over `InputBaseState<Mode>`):

| Control | State Type | Use Case |
| --- | --- | --- |
| `Input::new(&state)` | `Entity<InputState>` | Single-line text fields, search boxes, passwords |
| `Textarea::new(&state)` | `Entity<TextareaState>` | Multi-line plain text (supports `.rows(n)`, `.auto_grow(min, max)`) |
| `Editor::new(&state)` | `Entity<EditorState>` | Code / SQL editor (`.language("sql")`, `.line_number(true)`, `.soft_wrap(true)`, `.searchable(true)`, `.tab_size(...)`, `.folding(true)`) |

### Common State API (`InputState`, `TextareaState`, `EditorState`)
```rust
use gpui_kit::component::input::{Input, InputEvent, InputState, Editor, EditorState};

// Create state entity (needs &mut Window and &mut Context<Self>)
let search = cx.new(|cx| {
    InputState::new(window, cx)
        .placeholder("Filter tables...")
        .clean_on_escape()
});

// Password / masked input (InputState only)
let pass = cx.new(|cx| InputState::new(window, cx).masked(true));

// SQL / Code editor (EditorState)
let sql_editor = cx.new(|cx| {
    EditorState::new(window, cx)
        .language("sql")
        .line_number(true)
        .soft_wrap(false)
        .searchable(true)
        .default_value("SELECT * FROM users LIMIT 100;")
});

// Read / write value
let text: SharedString = search.read(cx).value();
search.update(cx, |state, cx| state.set_value("new text", window, cx));
search.update(cx, |state, cx| state.insert("snippet", window, cx));
search.update(cx, |state, cx| state.focus(window, cx));
let sel = sql_editor.read(cx).selected_text().to_string();
```

### Subscribing to `InputEvent`
```rust
pub enum InputEvent {
    Change,
    PressEnter { secondary: bool, shift: bool }, // secondary = Cmd on macOS / Ctrl on Win/Linux
    Focus,
    Blur,
}
```
```rust
cx.subscribe_in(&search, window, |this, state, event: &InputEvent, window, cx| {
    match event {
        InputEvent::Change => { /* state.read(cx).value() */ }
        InputEvent::PressEnter { secondary: true, .. } => { /* Cmd+Enter */ }
        _ => {}
    }
});
```

### Element Builders
- `Input::new(&state).cleanable(true).mask_toggle().prefix(...).suffix(...).bordered(true).disabled(false).readonly(false).small()`
- `Textarea::new(&state).h(px(120.)).bordered(true).disabled(false).readonly(false)`
- `Editor::new(&state).h_full().bordered(false).readonly(false)` (implements `Styled`)

---

## 5. Data Tables (`gpui_kit::component::table`)

**Important 1.0.0 distinction**:
- `table::Table` is a static HTML-like layout table (`Table`, `TableHeader`, `TableBody`, `TableRow`, `TableHead`, `TableCell`).
- **`table::DataTable<D: TableDelegate>`** is the high-performance virtualized grid backed by `Entity<TableState<D>>` (replaces 0.x `Table::new(&state)`).

### `TableDelegate` & `Column`
```rust
use gpui_kit::component::table::{Column, ColumnSort, DataTable, TableDelegate, TableEvent, TableState};

struct MyDelegate { columns: Vec<Column>, rows: Vec<Vec<SharedString>> }

impl TableDelegate for MyDelegate {
    fn columns_count(&self, _cx: &App) -> usize { self.columns.len() }
    fn rows_count(&self, _cx: &App) -> usize { self.rows.len() }
    fn column(&self, col_ix: usize, _cx: &App) -> Column { self.columns[col_ix].clone() }

    fn render_td(&mut self, row_ix: usize, col_ix: usize, _window: &mut Window, _cx: &mut Context<TableState<Self>>) -> impl IntoElement {
        div().truncate().child(self.rows[row_ix][col_ix].clone())
    }

    // Optional hooks:
    // fn perform_sort(&mut self, col_ix: usize, sort: ColumnSort, window: &mut Window, cx: &mut Context<TableState<Self>>)
    // fn context_menu(&mut self, row_ix: usize, menu: PopupMenu, window: &mut Window, cx: &mut Context<TableState<Self>>) -> PopupMenu
    // fn render_th(&mut self, col_ix: usize, window: &mut Window, cx: &mut Context<TableState<Self>>) -> impl IntoElement
    // fn render_empty(&mut self, window: &mut Window, cx: &mut Context<TableState<Self>>) -> impl IntoElement
    // fn loading(&self, cx: &App) -> bool
    // fn has_more(&self, cx: &App) -> bool / fn load_more(&mut self, window, cx)
    // fn move_column(&mut self, col_ix: usize, to_ix: usize, window, cx)
}
```
- `Column::new("key", "Header").width(px(140.)).min_width(px(60.)).max_width(px(600.)).sortable().resizable(true).movable(true).selectable(true).text_right().fixed_left()`
- State construction:
  ```rust
  let table_state = cx.new(|cx| {
      TableState::new(delegate, window, cx)
          .col_resizable(true)
          .col_movable(true)
          .sortable(true)
          .row_selectable(true)
          .cell_selectable(true) // or col_selectable(true)
  });
  ```
- Updating data: `table_state.update(cx, |state, cx| { state.delegate_mut().rows = new_rows; state.refresh(cx); });`
- Rendering: `DataTable::new(&table_state).stripe(true).bordered(true).scrollbar_visible(true, true)`
- Events (`TableEvent`): `SelectRow(usize)`, `DoubleClickedRow(usize)`, `SelectColumn(usize)`, `SelectCell(usize, usize)`, `DoubleClickedCell(usize, usize)`, `ColumnWidthsChanged(Vec<Pixels>)`, `MoveColumn(usize, usize)`, `RightClickedRow(Option<usize>)`, `RightClickedCell(usize, usize)`, `ClearSelection`.
- Query selection: `state.selected_row()`, `state.selected_col()`, `state.selected_cell()`, `state.scroll_to_row(ix, cx)`, `state.scroll_to_col(ix, cx)`.

---

## 6. Buttons & Common Widget Traits (`gpui_kit::component::button`)

Import `use gpui_kit::component::{button::{Button, ButtonVariants as _, ButtonGroup, DropdownButton}, Disableable as _, Selectable as _, Sizable as _, Size};`.

```rust
Button::new("run-btn")
    .primary() // variants: .primary(), .secondary(), .danger(), .warning(), .success(), .info(), .ghost(), .link(), .text()
    .small()   // Sizable: .xsmall(), .small(), .large(), .with_size(Size::Medium)
    .icon(gpui_kit::assets::IconName::Play)
    .label("Run Query")
    .tooltip("Execute SQL (⌘Enter)")
    .disabled(is_running)
    .loading(is_running)
    .on_click(cx.listener(|this, _ev, window, cx| this.run_query(window, cx)))
```
Other useful methods: `.outline()`, `.compact()`, `.rounded(ButtonRounded::Medium)`, `.selected(bool)`, `.dropdown_caret(true)`, `.tooltip_with_action("Run", &RunQuery, None)`.

---

## 7. Select / Dropdown (`gpui_kit::component::select` & `searchable_list`)

`Select` uses `SearchableListDelegate` / `SearchableListItem`. `Vec<String>`, `Vec<SharedString>`, `Vec<&'static str>`, and `SearchableVec<T>` implement `SearchableListDelegate` out of the box!

```rust
use gpui_kit::component::{
    IndexPath,
    searchable_list::{SearchableListItem, SearchableVec},
    select::{Select, SelectEvent, SelectState},
};

// Simple string list (or SearchableVec::new(items) for search filtering)
let select_state = cx.new(|cx| {
    SelectState::new(
        SearchableVec::new(vec!["SQLite".to_string(), "PostgreSQL".to_string(), "MySQL".to_string()]),
        Some(IndexPath::default().row(0)),
        window,
        cx,
    )
    .searchable(true)
});

// Subscribe to changes
cx.subscribe(&select_state, |this, _state, event: &SelectEvent<_>, cx| {
    if let SelectEvent::Confirm(Some(value)) = event { /* handle selection */ }
});

// Render
Select::new(&select_state)
    .placeholder("Choose driver...")
    .cleanable(false)
    .small()
```
- Update/read: `select_state.read(cx).selected_value()`, `select_state.read(cx).selected_index(cx)`, `state.set_selected_value(&val, window, cx)`, `state.set_items(new_items, window, cx)`.
- For dropdown action menus on a `Button`, use `DropdownMenu` trait (Section 13).

---

## 8. Tabs (`gpui_kit::component::tab`)

```rust
use gpui_kit::component::tab::{Tab, TabBar, TabVariant};

TabBar::new("query-tabs")
    .underline() // or .pill(), .outline(), .segmented(), .folder()
    .selected_index(self.active_tab)
    .on_click(cx.listener(|this, ix: &usize, _window, cx| {
        this.active_tab = *ix;
        cx.notify();
    }))
    .children(self.tabs.iter().enumerate().map(|(ix, tab)| {
        Tab::new()
            .label(tab.title.clone())
            .icon(gpui_kit::assets::IconName::FileCode)
            .suffix(Button::new(("close-tab", ix)).ghost().xsmall().icon(IconName::Close).on_click(...))
    }))
    .suffix(Button::new("new-tab").ghost().xsmall().icon(IconName::Plus).on_click(...))
```
- Also supports `.prefix(...)`, `.last_empty_space(...)`, `.context_menu(|ix, menu, window, cx| ...)`, `.track_scroll(&scroll_handle)`.

---

## 9. Tree (`gpui_kit::component::tree`)

```rust
use gpui_kit::component::{
    list::ListItem,
    tree::{Tree, TreeEntry, TreeEvent, TreeItem, TreeState, tree},
};

let items = vec![
    TreeItem::new("db-main", "main.db")
        .expanded(true)
        .children(vec![
            TreeItem::new("tbl-users", "users"),
            TreeItem::new("tbl-orders", "orders"),
        ]),
];

let tree_state = cx.new(|cx| TreeState::new(cx).items(items));

// Subscribe to TreeEvent::Select(usize)
// Render:
tree(&tree_state, |ix, entry: &TreeEntry, selected: bool, _window, _cx| {
    ListItem::new(ix)
        .selected(selected)
        .pl(px(16. * entry.depth() as f32))
        .child(entry.item().label.clone())
})
.context_menu(|ix, entry, menu, _window, _cx| {
    menu.item(PopupMenuItem::new("Inspect").on_click(...))
})
```
- State helpers: `state.set_items(items, cx)`, `state.selected_item()`, `state.selected_entry()`, `state.set_selected_index(Some(ix), cx)`, `state.reveal_item(&id, ScrollStrategy::Center, cx)`.
- `TreeEntry` helpers: `entry.item()`, `entry.depth()`, `entry.is_folder()`, `entry.is_expanded()`, `entry.is_root()`, `entry.is_disabled()`.

---

## 10. Resizable Split Panes (`gpui_kit::component::resizable`)

```rust
use gpui_kit::component::{h_resizable, v_resizable, resizable_panel, ResizableState};

h_resizable("main-split")
    .child(
        resizable_panel()
            .size(px(260.))
            .size_range(px(180.)..px(500.))
            .child(sidebar_view),
    )
    .child(
        resizable_panel()
            .child(
                v_resizable("editor-results-split")
                    .child(resizable_panel().size(px(300.)).size_range(px(120.)..px(900.)).child(editor_view))
                    .child(resizable_panel().child(results_view)),
            ),
    )
```
- Optional state persistence: create `let state = cx.new(|_| ResizableState::default());` and pass `.with_state(&state)` + `.on_resize(|state, window, cx| { let sizes = state.read(cx).sizes(); })`.
- `resizable_panel().visible(bool)` and `.fixed()` are also supported.

---

## 11. Dialogs, AlertDialogs, Sheets & Notifications (`WindowExt`)

Import `use gpui_kit::component::{WindowExt as _, dialog::{Dialog, AlertDialog, DialogButtonProps}, notification::Notification};`.

### Dialog & AlertDialog
> **CRITICAL**: The `open_dialog` closure is a **render closure** that may re-run on redraws. Always create persistent entities (`InputState`, `SelectState`, etc.) **before** calling `window.open_dialog(...)` and capture their `Entity` handles in the closure.

```rust
let name_input = cx.new(|cx| InputState::new(window, cx).placeholder("Connection name"));
window.open_dialog(cx, move |dialog: Dialog, _window, _cx| {
    dialog
        .title("New Connection")
        .width(px(480.))
        .child(Input::new(&name_input))
        .on_ok({
            let name_input = name_input.clone();
            move |_, _window, cx| {
                let name = name_input.read(cx).value();
                // return true to close dialog, false to keep open
                !name.is_empty()
            }
        })
});

// Confirmation alert
window.open_alert_dialog(cx, |alert: AlertDialog, _window, _cx| {
    alert
        .confirm()
        .title("Drop Table?")
        .description("This action cannot be undone.")
        .ok_text("Drop")
        .ok_variant(ButtonVariant::Danger)
        .show_cancel(true)
        .on_ok(|_, _window, _cx| true)
});
```
- `window.open_dialog(...)` returns `DialogId`; close with `window.close_dialog(cx)`, `window.close_dialog_by_id(id, cx)`, or `window.close_all_dialogs(cx)`.
- Sheets: `window.open_sheet(cx, |sheet, window, cx| ...)` / `window.open_sheet_at(Placement::Right, cx, ...)` / `window.close_sheet(cx)`.

### Notifications (Toasts)
```rust
window.push_notification(Notification::success("Query executed in 12 ms"), cx);
window.push_notification(Notification::error("Connection refused").title("SQLite Error").autohide(false), cx);
window.push_notification(Notification::info("Copied 42 rows to clipboard"), cx);
window.push_notification(Notification::warning("Large result truncated to 10,000 rows"), cx);
```
- Also supports `.id::<MyTag>()` / `.id1::<MyTag>(key)` for deduplication/removal via `window.remove_notification::<MyTag>(cx)` or `window.clear_notifications(cx)`.

---

## 12. Icons (`gpui_kit::assets::IconName` & `gpui_kit::component::Icon`)

- **Always mount `.with_assets(gpui_kit::assets::Assets)` on `gpui_kit::application()`**, or icons render blank (debug builds log a warning).
- Two `IconName` enums exist:
  - **`gpui_kit::assets::IconName`**: Complete **1,829-icon** Lucide catalog (recommended!). Implements `IconNamed`, so it converts directly into `Icon` (`Icon::new(gpui_kit::assets::IconName::Database)` or `.icon(gpui_kit::assets::IconName::Play)`).
  - **`gpui_kit::component::IconName`**: 107-icon subset used by built-in components.
- Verified DB/UI icons in `gpui_kit::assets::IconName`:
  - `Database`, `Table`, `Table2`, `Server`, `Plug`, `Key`, `Lock`, `Code`, `FileCode`, `Terminal`, `Braces`, `Hash`, `Type`, `Calendar`
  - `Play`, `Square`, `Plus`, `Minus`, `Trash`, `Copy`, `Check`, `Search`, `RefreshCw`, `Settings`, `Save`, `Pencil`, `Download`, `Upload`, `Undo`, `Redo`
  - `Folder`, `FolderOpen`, `File`, `FileText`, `ChevronRight`, `ChevronDown`, `ChevronLeft`, `ChevronUp`, `ArrowUpDown`, `ArrowUp`, `ArrowDown`, `ListFilter`
  - `Ellipsis`, `EllipsisVertical`, `Eye`, `EyeOff`, `PanelLeft`, `PanelRight`, `PanelBottom`, `Info`, `CircleAlert`, `TriangleAlert`, `CircleCheck`, `CircleX`, `Clock`, `Star`, `Pin`, `Sun`, `Moon`, `Link`, `ExternalLink`, `Sparkles`, `Zap`, `Layers`, `Maximize2`, `Minimize2`, `BookOpen`, `Menu`
- **Watch out — NOT in `assets::IconName`** (use alternatives):
  - `X` → use `component::IconName::Close` or `assets::IconName::CircleX`
  - `Trash2` → use `assets::IconName::Trash`
  - `Filter` → use `assets::IconName::ListFilter`
  - `History` → use `assets::IconName::Clock`
  - `CircleHelp` → use `assets::IconName::Info` or `BookOpen`

---

## 13. Scroll Areas, Virtual Lists, Context & Dropdown Menus

### Scrollable Containers & Scrollbars (`gpui_kit::component::scroll::ScrollableElement`)
```rust
use gpui_kit::component::scroll::ScrollableElement as _;

// Easiest: adds overflow scroll + themed overlay scrollbars automatically
div().id("my-scroll").size_full().overflow_y_scrollbar().child(content)
// Also: .overflow_x_scrollbar(), .overflow_scrollbar()

// Or bind an explicit ScrollHandle / UniformListScrollHandle / VirtualListScrollHandle:
div().id("list-wrap").relative().size_full().vertical_scrollbar(&scroll_handle).child(...)
```
- **Virtual lists**:
  - Fixed-height rows: `gpui_kit::uniform_list("id", count, cx.processor(|this, range, window, cx| ...)).track_scroll(&uniform_handle)`
  - Variable-height rows: `gpui_kit::component::v_virtual_list(cx.entity().clone(), "id", item_sizes, |view, range, window, cx| ...).track_scroll(&vlist_handle)`

### Context Menus & Dropdown Menus (`gpui_kit::component::menu`)
```rust
use gpui_kit::component::menu::{ContextMenuExt as _, DropdownMenu as _, PopupMenu, PopupMenuItem};

// Right-click context menu on any InteractiveElement + ParentElement + Styled
div()
    .id("row-1")
    .child("users")
    .context_menu(|menu: PopupMenu, _window, _cx| {
        menu.item(PopupMenuItem::new("Select Top 100").icon(gpui_kit::assets::IconName::Play).on_click(|_, _, _| {}))
            .separator()
            .item(PopupMenuItem::new("Drop Table").danger().on_click(|_, _, _| {}))
    })

// Dropdown menu attached to a Button
Button::new("export-btn")
    .label("Export")
    .dropdown_caret(true)
    .dropdown_menu(|menu: PopupMenu, _window, _cx| {
        menu.item(PopupMenuItem::new("Export CSV").on_click(|_, _, _| {}))
            .item(PopupMenuItem::new("Export JSON").on_click(|_, _, _| {}))
    })
```
- `PopupMenu` also supports action-bound items (`.menu("Copy", Box::new(Copy))`, `.menu_with_icon(...)`, `.menu_with_check(...)`, `.submenu("More", window, cx, |sub, _, _| ...)`, `.action_context(focus_handle)`).

---

## 14. Clipboard & Keyboard Shortcuts / Actions

### Clipboard
- Core GPUI API (on `cx: &App` / `&mut Context<T>`):
  - Write: `cx.write_to_clipboard(ClipboardItem::new_string(text));`
  - Read: `cx.read_from_clipboard().and_then(|item| item.text())`
- Ready-made copy button widget: `gpui_kit::component::clipboard::Clipboard::new("copy-id").value("text").on_copied(|val, window, cx| ...)`

### Actions & Keybindings
- **ALWAYS use `gpui_kit::actions!`** (not `gpui::actions!`) when depending only on `gpui-kit`, because `gpui_kit::actions!` expands to `$crate::Action` instead of `::gpui::Action`:
  ```rust
  gpui_kit::actions!(new_data_dev, [RunQuery, NewQueryTab, ToggleSidebar, FocusSearch, Quit]);

  // Register global/scoped bindings inside application().run(|cx| { ... })
  cx.bind_keys([
      KeyBinding::new("cmd-enter", RunQuery, Some("QueryEditor")),
      KeyBinding::new("cmd-t", NewQueryTab, None),
      KeyBinding::new("cmd-b", ToggleSidebar, None),
      KeyBinding::new("cmd-k", FocusSearch, None),
      KeyBinding::new("cmd-q", Quit, None),
  ]);
  ```
- Handle actions on a focused subtree:
  ```rust
  div()
      .key_context("QueryEditor")
      .track_focus(&self.focus_handle)
      .on_action(cx.listener(|this, _: &RunQuery, window, cx| this.run_query(window, cx)))
  ```
- Display shortcut hints: `gpui_kit::component::kbd::Kbd::label("⌘↵")` or `Kbd::binding_for_action(&RunQuery, Some("QueryEditor"), window)`.

---

## 15. GPUI 0.3.0 + GPUI Kit 1.0.0 Breaking Changes vs GPUI 0.2.x / `gpui-component` 0.x

Keep these in mind so you do not hit compile errors from older GPUI/component patterns:

1. **Platform crate split (`gpui_platform`)**: `gpui 0.3.0` no longer exports `Application::new()`. Use `gpui_kit::application()` (or `gpui_platform::application()`).
2. **`runtime_shaders` required without Xcode**: `gpui_platform_apple 0.3.0`'s `build.rs` calls `xcrun metal` unless `runtime_shaders` is enabled. `gpui-kit 1.0.0` enables it automatically.
3. **`open_window` is async**: Both `cx.open_window(...)` and `gpui_kit::open_window(...)` return `Task<Result<...>>` instead of synchronous `Result<WindowHandle<...>>`. Always `.detach()` or `.detach_and_log_err(cx)`.
4. **`gpui_kit::open_window` wraps in `Root` automatically**: Do NOT double-wrap with `Root::new(...)`, and do NOT call `Root::render_dialog_layer` / `Root::render_notification_layer` / `Root::render_sheet_layer` (removed; handled automatically by `RootPlugin`).
5. **Single `Entity<T>` + `App` + `Context<T>` model**: No `Model<T>` / `View<T>` / `ViewContext<T>` / `ModelContext<T>`. Everything is `Entity<T>`, `App`, `Window`, and `Context<T>`. Window-aware closures take `(window: &mut Window, cx: &mut App)` or `(this, event, window, cx)`.
6. **Table renamed to `DataTable`**: The virtualized delegate table is `table::DataTable::new(&table_state)` (not `table::Table::new(&table_state)`, which is now a static declarative table).
7. **Split text states**: Single-line `Input` takes `Entity<InputState>`, multi-line `Textarea` takes `Entity<TextareaState>`, code editor `Editor` takes `Entity<EditorState>` (no longer `InputState::new(...).multi_line(true)` / `.code_editor(...)`).
8. **`Select` uses `SearchableListDelegate` / `SearchableVec`**: `SelectItem` / `SelectDelegate` from 0.x were unified into `searchable_list::{SearchableListItem, SearchableListDelegate, SearchableVec}` (`Vec<String>` works directly).
9. **Actions macro**: Use `gpui_kit::actions!` (not `gpui::actions!`) when `gpui` is not a direct dependency.
10. **Theme mutations**: Use `Theme::update(cx, |theme| ...)` rather than mutating `Theme::global_mut(cx)` directly.
11. **Icons**: Full Lucide catalog moved to `gpui_kit::assets::IconName` (1,829 icons); `gpui_kit::component::IconName` is a 107-icon subset. Always attach `.with_assets(gpui_kit::assets::Assets)`.
12. **Rust Edition 2024**: Both `gpui 0.3.0` and `gpui-kit 1.0.0` use `edition = "2024"`.
