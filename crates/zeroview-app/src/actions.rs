use gpui::{App, KeyBinding, Menu, MenuItem, OsAction, SystemMenuType, actions};
use std::path::PathBuf;
use zeroview_theme::Theme;

actions!(
    zeroview,
    [
        // 文件与窗口
        NewFile,
        NewTab,
        NewWindow,
        NewWorkspaceDoc,
        NewWorkspaceFolder,
        RenameActiveDocument,
        DeleteActiveDocument,
        OpenFile,
        OpenFolder,
        ReloadFromDisk,
        ClearRecentFiles,
        SaveFile,
        SaveAs,
        CloseTab,
        ExportHtml,
        ExportPdf,
        ExportDocx,
        MinimizeWindow,
        ZoomWindow,
        HideApp,
        HideOthers,
        ShowAll,
        OpenReadme,
        OpenLogsDirectory,
        ToggleShortcuts,
        ToggleAbout,
        Quit,
        // 编辑与导航
        Undo,
        Redo,
        Cut,
        Copy,
        CopyAsPlainText,
        CopyAsHtml,
        Paste,
        PasteAsPlainText,
        SelectAll,
        Find,
        FindNext,
        FindPrev,
        Replace,
        GlobalSearch,
        QuickOpen,
        // 光标与选区
        MoveLeft,
        MoveRight,
        MoveUp,
        MoveDown,
        MoveHome,
        MoveEnd,
        MoveWordLeft,
        MoveWordRight,
        SelectLeft,
        SelectRight,
        SelectUp,
        SelectDown,
        SelectHome,
        SelectEnd,
        SelectWordLeft,
        SelectWordRight,
        MoveDocumentStart,
        MoveDocumentEnd,
        SelectDocumentStart,
        SelectDocumentEnd,
        PageUp,
        PageDown,
        SelectPageUp,
        SelectPageDown,
        DeleteWordBackward,
        DeleteToLineStart,
        Backspace,
        DeleteForward,
        Enter,
        InsertSoftBreak,
        Tab,
        ShiftTab,
        Escape,
        ShowCharacterPalette,
        // Typora 风格格式与段落快捷键
        FormatBold,
        FormatItalic,
        FormatInlineCode,
        FormatStrikethrough,
        FormatHighlight,
        InsertLink,
        Heading1,
        Heading2,
        Heading3,
        Heading4,
        Heading5,
        Heading6,
        Paragraph,
        ToggleBlockquote,
        ToggleBulletList,
        ToggleOrderedList,
        ToggleTaskList,
        InsertCodeBlock,
        InsertMathBlock,
        InsertTable,
        InsertHr,
        UploadLocalImages,
        // 视图与模式
        ToggleSidebar,
        ToggleSourceMode,
        ToggleFocusMode,
        ToggleTypewriterMode,
        TogglePreferences,
        ShowFilesTab,
        ShowOutlineTab,
        ShowSearchTab,
        ZoomIn,
        ZoomOut,
        ZoomReset,
    ]
);

/// 通过原生菜单切换主题（携带目标主题 ID）。
#[derive(Clone, PartialEq, Debug, gpui::Action)]
#[action(namespace = zeroview, no_json)]
pub struct SelectTheme {
    pub theme_id: String,
}

/// 通过原生「最近打开」子菜单打开历史文件。
#[derive(Clone, PartialEq, Debug, gpui::Action)]
#[action(namespace = zeroview, no_json)]
pub struct OpenRecentFile {
    pub path: PathBuf,
}

/// 全应用界面展示用的强类型快捷键提示标识（统一消除硬编码 `"Ctrl+..."`）。
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum ShortcutHint {
    // 文件与窗口
    NewTab,
    NewWindow,
    OpenFile,
    OpenFolder,
    Save,
    SaveAs,
    CloseTab,
    RenameDocument,
    Preferences,
    Quit,
    MinimizeWindow,
    HideApp,
    HideOthers,
    // 编辑与导航
    Undo,
    Redo,
    Cut,
    Copy,
    Paste,
    PasteAsPlainText,
    SelectAll,
    Find,
    FindNext,
    FindPrev,
    Replace,
    GlobalSearch,
    QuickOpen,
    LineStart,
    LineEnd,
    WordLeft,
    WordRight,
    DocumentStart,
    DocumentEnd,
    PageUp,
    PageDown,
    DeleteWordBackward,
    DeleteToLineStart,
    // 段落与格式
    Heading1,
    Heading2,
    Heading3,
    Heading4,
    Heading5,
    Heading6,
    HeadingRange,
    Paragraph,
    Blockquote,
    BulletList,
    OrderedList,
    TaskList,
    CodeBlock,
    MathBlock,
    InsertTable,
    Bold,
    Italic,
    InlineCode,
    Strikethrough,
    Highlight,
    InsertLink,
    // 视图与模式
    ToggleSidebar,
    ToggleSourceMode,
    ToggleFocusMode,
    ToggleTypewriterMode,
    ZoomIn,
    ZoomOut,
    ZoomReset,
}

/// 返回当前运行平台对应的快捷键展示文本。
pub const fn shortcut_label(hint: ShortcutHint) -> &'static str {
    shortcut_label_for_platform(hint, cfg!(target_os = "macos"))
}

/// 按指定平台（macOS vs Windows/Linux）格式化快捷键展示文本，便于跨平台单测验证。
pub const fn shortcut_label_for_platform(hint: ShortcutHint, is_macos: bool) -> &'static str {
    match (hint, is_macos) {
        // 文件与窗口
        (ShortcutHint::NewTab, true) => "⌘N",
        (ShortcutHint::NewTab, false) => "Ctrl+N",
        (ShortcutHint::NewWindow, true) => "⌘⇧N",
        (ShortcutHint::NewWindow, false) => "Ctrl+Shift+N",
        (ShortcutHint::OpenFile, true) => "⌘O",
        (ShortcutHint::OpenFile, false) => "Ctrl+O",
        (ShortcutHint::OpenFolder, true) => "⌘⇧O",
        (ShortcutHint::OpenFolder, false) => "Ctrl+Shift+O",
        (ShortcutHint::Save, true) => "⌘S",
        (ShortcutHint::Save, false) => "Ctrl+S",
        (ShortcutHint::SaveAs, true) => "⌘⇧S",
        (ShortcutHint::SaveAs, false) => "Ctrl+Shift+S",
        (ShortcutHint::CloseTab, true) => "⌘W",
        (ShortcutHint::CloseTab, false) => "Ctrl+W",
        (ShortcutHint::RenameDocument, _) => "F2",
        (ShortcutHint::Preferences, true) => "⌘,",
        (ShortcutHint::Preferences, false) => "Ctrl+,",
        (ShortcutHint::Quit, true) => "⌘Q",
        (ShortcutHint::Quit, false) => "Ctrl+Q",
        (ShortcutHint::MinimizeWindow, true) => "⌘M",
        (ShortcutHint::MinimizeWindow, false) => "",
        (ShortcutHint::HideApp, true) => "⌘H",
        (ShortcutHint::HideApp, false) => "",
        (ShortcutHint::HideOthers, true) => "⌘⌥H",
        (ShortcutHint::HideOthers, false) => "",
        // 编辑与导航
        (ShortcutHint::Undo, true) => "⌘Z",
        (ShortcutHint::Undo, false) => "Ctrl+Z",
        (ShortcutHint::Redo, true) => "⌘⇧Z",
        (ShortcutHint::Redo, false) => "Ctrl+Y",
        (ShortcutHint::Cut, true) => "⌘X",
        (ShortcutHint::Cut, false) => "Ctrl+X",
        (ShortcutHint::Copy, true) => "⌘C",
        (ShortcutHint::Copy, false) => "Ctrl+C",
        (ShortcutHint::Paste, true) => "⌘V",
        (ShortcutHint::Paste, false) => "Ctrl+V",
        (ShortcutHint::PasteAsPlainText, true) => "⌘⇧V",
        (ShortcutHint::PasteAsPlainText, false) => "Ctrl+Shift+V",
        (ShortcutHint::SelectAll, true) => "⌘A",
        (ShortcutHint::SelectAll, false) => "Ctrl+A",
        (ShortcutHint::Find, true) => "⌘F",
        (ShortcutHint::Find, false) => "Ctrl+F",
        (ShortcutHint::FindNext, true) => "⌘G",
        (ShortcutHint::FindNext, false) => "F3",
        (ShortcutHint::FindPrev, true) => "⌘⇧G",
        (ShortcutHint::FindPrev, false) => "Shift+F3",
        (ShortcutHint::Replace, true) => "⌘⌥F",
        (ShortcutHint::Replace, false) => "Ctrl+H",
        (ShortcutHint::GlobalSearch, true) => "⌘⇧F",
        (ShortcutHint::GlobalSearch, false) => "Ctrl+Shift+F",
        (ShortcutHint::QuickOpen, true) => "⌘P",
        (ShortcutHint::QuickOpen, false) => "Ctrl+P",
        (ShortcutHint::LineStart, true) => "⌘←",
        (ShortcutHint::LineStart, false) => "Home",
        (ShortcutHint::LineEnd, true) => "⌘→",
        (ShortcutHint::LineEnd, false) => "End",
        (ShortcutHint::WordLeft, true) => "⌥←",
        (ShortcutHint::WordLeft, false) => "Ctrl+←",
        (ShortcutHint::WordRight, true) => "⌥→",
        (ShortcutHint::WordRight, false) => "Ctrl+→",
        (ShortcutHint::DocumentStart, true) => "⌘↑",
        (ShortcutHint::DocumentStart, false) => "Ctrl+Home",
        (ShortcutHint::DocumentEnd, true) => "⌘↓",
        (ShortcutHint::DocumentEnd, false) => "Ctrl+End",
        (ShortcutHint::PageUp, _) => "PageUp",
        (ShortcutHint::PageDown, _) => "PageDown",
        (ShortcutHint::DeleteWordBackward, true) => "⌥⌫",
        (ShortcutHint::DeleteWordBackward, false) => "Ctrl+Backspace",
        (ShortcutHint::DeleteToLineStart, true) => "⌘⌫",
        (ShortcutHint::DeleteToLineStart, false) => "",
        // 段落与格式
        (ShortcutHint::Heading1, true) => "⌘1",
        (ShortcutHint::Heading1, false) => "Ctrl+1",
        (ShortcutHint::Heading2, true) => "⌘2",
        (ShortcutHint::Heading2, false) => "Ctrl+2",
        (ShortcutHint::Heading3, true) => "⌘3",
        (ShortcutHint::Heading3, false) => "Ctrl+3",
        (ShortcutHint::Heading4, true) => "⌘4",
        (ShortcutHint::Heading4, false) => "Ctrl+4",
        (ShortcutHint::Heading5, true) => "⌘5",
        (ShortcutHint::Heading5, false) => "Ctrl+5",
        (ShortcutHint::Heading6, true) => "⌘6",
        (ShortcutHint::Heading6, false) => "Ctrl+6",
        (ShortcutHint::HeadingRange, true) => "⌘1..6",
        (ShortcutHint::HeadingRange, false) => "Ctrl+1..6",
        (ShortcutHint::Paragraph, true) => "⌘0",
        (ShortcutHint::Paragraph, false) => "Ctrl+0",
        (ShortcutHint::Blockquote, true) => "⌘⌥Q",
        (ShortcutHint::Blockquote, false) => "Ctrl+Shift+Q",
        (ShortcutHint::BulletList, true) => "⌘⇧]",
        (ShortcutHint::BulletList, false) => "Ctrl+Shift+]",
        (ShortcutHint::OrderedList, true) => "⌘⇧[",
        (ShortcutHint::OrderedList, false) => "Ctrl+Shift+[",
        (ShortcutHint::TaskList, true) => "⌘⇧X",
        (ShortcutHint::TaskList, false) => "Ctrl+Shift+X",
        (ShortcutHint::CodeBlock, true) => "⌘⇧K",
        (ShortcutHint::CodeBlock, false) => "Ctrl+Shift+K",
        (ShortcutHint::MathBlock, true) => "⌘⇧M",
        (ShortcutHint::MathBlock, false) => "Ctrl+Shift+M",
        (ShortcutHint::InsertTable, true) => "⌘T",
        (ShortcutHint::InsertTable, false) => "Ctrl+T",
        (ShortcutHint::Bold, true) => "⌘B",
        (ShortcutHint::Bold, false) => "Ctrl+B",
        (ShortcutHint::Italic, true) => "⌘I",
        (ShortcutHint::Italic, false) => "Ctrl+I",
        (ShortcutHint::InlineCode, true) => "⌘⇧`",
        (ShortcutHint::InlineCode, false) => "Ctrl+`",
        (ShortcutHint::Strikethrough, true) => "⌥⇧5",
        (ShortcutHint::Strikethrough, false) => "Alt+Shift+5",
        (ShortcutHint::Highlight, true) => "⌘⇧H",
        (ShortcutHint::Highlight, false) => "Ctrl+Shift+H",
        (ShortcutHint::InsertLink, true) => "⌘K",
        (ShortcutHint::InsertLink, false) => "Ctrl+K",
        // 视图与模式
        (ShortcutHint::ToggleSidebar, true) => "⌘⇧L",
        (ShortcutHint::ToggleSidebar, false) => "Ctrl+Shift+L",
        (ShortcutHint::ToggleSourceMode, true) => "⌘/",
        (ShortcutHint::ToggleSourceMode, false) => "Ctrl+/",
        (ShortcutHint::ToggleFocusMode, _) => "F8",
        (ShortcutHint::ToggleTypewriterMode, _) => "F9",
        (ShortcutHint::ZoomIn, true) => "⌘=",
        (ShortcutHint::ZoomIn, false) => "Ctrl+=",
        (ShortcutHint::ZoomOut, true) => "⌘-",
        (ShortcutHint::ZoomOut, false) => "Ctrl+-",
        (ShortcutHint::ZoomReset, true) => "⌘⇧0",
        (ShortcutHint::ZoomReset, false) => "Ctrl+Shift+0",
    }
}

pub fn bind_keymaps(cx: &mut App) {
    #[cfg(target_os = "macos")]
    let mod_key = "cmd";
    #[cfg(not(target_os = "macos"))]
    let mod_key = "ctrl";

    let mut bindings = vec![
        // 文件与窗口
        KeyBinding::new(&format!("{mod_key}-n"), NewTab, None),
        KeyBinding::new(&format!("{mod_key}-shift-n"), NewWindow, None),
        KeyBinding::new("f2", RenameActiveDocument, None),
        KeyBinding::new(&format!("{mod_key}-o"), OpenFile, None),
        KeyBinding::new(&format!("{mod_key}-shift-o"), OpenFolder, None),
        KeyBinding::new(&format!("{mod_key}-s"), SaveFile, None),
        KeyBinding::new(&format!("{mod_key}-shift-s"), SaveAs, None),
        KeyBinding::new(&format!("{mod_key}-w"), CloseTab, None),
        KeyBinding::new(&format!("{mod_key}-q"), Quit, None),
        // 编辑
        KeyBinding::new(&format!("{mod_key}-z"), Undo, Some("Editor")),
        KeyBinding::new(&format!("{mod_key}-shift-z"), Redo, Some("Editor")),
        KeyBinding::new(&format!("{mod_key}-x"), Cut, Some("Editor")),
        KeyBinding::new(&format!("{mod_key}-c"), Copy, Some("Editor")),
        KeyBinding::new(&format!("{mod_key}-v"), Paste, Some("Editor")),
        KeyBinding::new(&format!("{mod_key}-a"), SelectAll, Some("Editor")),
        KeyBinding::new(&format!("{mod_key}-f"), Find, None),
        KeyBinding::new("f3", FindNext, None),
        KeyBinding::new("shift-f3", FindPrev, None),
        KeyBinding::new(&format!("{mod_key}-shift-f"), GlobalSearch, None),
        KeyBinding::new(&format!("{mod_key}-p"), QuickOpen, None),
        // 编辑器光标与选区（通用）
        KeyBinding::new("left", MoveLeft, Some("Editor")),
        KeyBinding::new("right", MoveRight, Some("Editor")),
        KeyBinding::new("up", MoveUp, Some("Editor")),
        KeyBinding::new("down", MoveDown, Some("Editor")),
        KeyBinding::new("home", MoveHome, Some("Editor")),
        KeyBinding::new("end", MoveEnd, Some("Editor")),
        KeyBinding::new("shift-left", SelectLeft, Some("Editor")),
        KeyBinding::new("shift-right", SelectRight, Some("Editor")),
        KeyBinding::new("shift-up", SelectUp, Some("Editor")),
        KeyBinding::new("shift-down", SelectDown, Some("Editor")),
        KeyBinding::new("shift-home", SelectHome, Some("Editor")),
        KeyBinding::new("shift-end", SelectEnd, Some("Editor")),
        KeyBinding::new("pageup", PageUp, Some("Editor")),
        KeyBinding::new("pagedown", PageDown, Some("Editor")),
        KeyBinding::new("shift-pageup", SelectPageUp, Some("Editor")),
        KeyBinding::new("shift-pagedown", SelectPageDown, Some("Editor")),
        KeyBinding::new("backspace", Backspace, Some("Editor")),
        KeyBinding::new("delete", DeleteForward, Some("Editor")),
        KeyBinding::new("enter", Enter, Some("Editor")),
        KeyBinding::new("shift-enter", InsertSoftBreak, Some("Editor")),
        KeyBinding::new("tab", Tab, Some("Editor")),
        KeyBinding::new("shift-tab", ShiftTab, Some("Editor")),
        KeyBinding::new("escape", Escape, None),
        // Typora 风格格式快捷键（通用部分）
        KeyBinding::new(&format!("{mod_key}-b"), FormatBold, Some("Editor")),
        KeyBinding::new(&format!("{mod_key}-i"), FormatItalic, Some("Editor")),
        KeyBinding::new("alt-shift-5", FormatStrikethrough, Some("Editor")),
        KeyBinding::new(
            &format!("{mod_key}-shift-h"),
            FormatHighlight,
            Some("Editor"),
        ),
        KeyBinding::new(&format!("{mod_key}-k"), InsertLink, Some("Editor")),
        KeyBinding::new(&format!("{mod_key}-1"), Heading1, Some("Editor")),
        KeyBinding::new(&format!("{mod_key}-2"), Heading2, Some("Editor")),
        KeyBinding::new(&format!("{mod_key}-3"), Heading3, Some("Editor")),
        KeyBinding::new(&format!("{mod_key}-4"), Heading4, Some("Editor")),
        KeyBinding::new(&format!("{mod_key}-5"), Heading5, Some("Editor")),
        KeyBinding::new(&format!("{mod_key}-6"), Heading6, Some("Editor")),
        KeyBinding::new(&format!("{mod_key}-0"), Paragraph, Some("Editor")),
        KeyBinding::new(
            &format!("{mod_key}-shift-]"),
            ToggleBulletList,
            Some("Editor"),
        ),
        KeyBinding::new(
            &format!("{mod_key}-shift-["),
            ToggleOrderedList,
            Some("Editor"),
        ),
        KeyBinding::new(
            &format!("{mod_key}-shift-x"),
            ToggleTaskList,
            Some("Editor"),
        ),
        KeyBinding::new(
            &format!("{mod_key}-shift-k"),
            InsertCodeBlock,
            Some("Editor"),
        ),
        KeyBinding::new(
            &format!("{mod_key}-shift-m"),
            InsertMathBlock,
            Some("Editor"),
        ),
        KeyBinding::new(&format!("{mod_key}-t"), InsertTable, Some("Editor")),
        // 视图快捷键
        KeyBinding::new(&format!("{mod_key}-shift-l"), ToggleSidebar, None),
        KeyBinding::new(&format!("{mod_key}-/"), ToggleSourceMode, None),
        KeyBinding::new("f8", ToggleFocusMode, None),
        KeyBinding::new("f9", ToggleTypewriterMode, None),
        KeyBinding::new(&format!("{mod_key}-,"), TogglePreferences, None),
        KeyBinding::new(&format!("{mod_key}-="), ZoomIn, None),
        KeyBinding::new(&format!("{mod_key}--"), ZoomOut, None),
        KeyBinding::new(&format!("{mod_key}-shift-0"), ZoomReset, None),
    ];

    // macOS 专属快捷键（规避 Cmd+H 隐藏 / Cmd+Shift+Q 注销 / Cmd+` 切窗等系统热键冲突）
    #[cfg(target_os = "macos")]
    bindings.extend([
        KeyBinding::new("cmd-shift-v", PasteAsPlainText, Some("Editor")),
        KeyBinding::new("cmd-g", FindNext, None),
        KeyBinding::new("cmd-shift-g", FindPrev, None),
        KeyBinding::new("cmd-alt-f", Replace, None),
        KeyBinding::new("cmd-h", HideApp, None),
        KeyBinding::new("cmd-alt-h", HideOthers, None),
        KeyBinding::new("cmd-m", MinimizeWindow, None),
        KeyBinding::new("cmd-alt-q", ToggleBlockquote, Some("Editor")),
        KeyBinding::new("cmd-shift-`", FormatInlineCode, Some("Editor")),
        KeyBinding::new("cmd-left", MoveHome, Some("Editor")),
        KeyBinding::new("cmd-right", MoveEnd, Some("Editor")),
        KeyBinding::new("cmd-shift-left", SelectHome, Some("Editor")),
        KeyBinding::new("cmd-shift-right", SelectEnd, Some("Editor")),
        KeyBinding::new("alt-left", MoveWordLeft, Some("Editor")),
        KeyBinding::new("alt-right", MoveWordRight, Some("Editor")),
        KeyBinding::new("alt-shift-left", SelectWordLeft, Some("Editor")),
        KeyBinding::new("alt-shift-right", SelectWordRight, Some("Editor")),
        KeyBinding::new("cmd-up", MoveDocumentStart, Some("Editor")),
        KeyBinding::new("cmd-down", MoveDocumentEnd, Some("Editor")),
        KeyBinding::new("cmd-shift-up", SelectDocumentStart, Some("Editor")),
        KeyBinding::new("cmd-shift-down", SelectDocumentEnd, Some("Editor")),
        KeyBinding::new("alt-backspace", DeleteWordBackward, Some("Editor")),
        KeyBinding::new("cmd-backspace", DeleteToLineStart, Some("Editor")),
        KeyBinding::new("ctrl-cmd-space", ShowCharacterPalette, Some("Editor")),
    ]);

    // Windows / Linux 专属快捷键
    #[cfg(not(target_os = "macos"))]
    bindings.extend([
        KeyBinding::new("ctrl-shift-v", PasteAsPlainText, Some("Editor")),
        KeyBinding::new("ctrl-y", Redo, Some("Editor")),
        KeyBinding::new("ctrl-h", Replace, None),
        KeyBinding::new("ctrl-shift-q", ToggleBlockquote, Some("Editor")),
        KeyBinding::new("ctrl-`", FormatInlineCode, Some("Editor")),
        KeyBinding::new("ctrl-left", MoveWordLeft, Some("Editor")),
        KeyBinding::new("ctrl-right", MoveWordRight, Some("Editor")),
        KeyBinding::new("ctrl-shift-left", SelectWordLeft, Some("Editor")),
        KeyBinding::new("ctrl-shift-right", SelectWordRight, Some("Editor")),
        KeyBinding::new("ctrl-home", MoveDocumentStart, Some("Editor")),
        KeyBinding::new("ctrl-end", MoveDocumentEnd, Some("Editor")),
        KeyBinding::new("ctrl-shift-home", SelectDocumentStart, Some("Editor")),
        KeyBinding::new("ctrl-shift-end", SelectDocumentEnd, Some("Editor")),
        KeyBinding::new("ctrl-backspace", DeleteWordBackward, Some("Editor")),
    ]);

    cx.bind_keys(bindings);
}

/// 构建「最近打开」动态子菜单（最多展示 10 条历史记录）。
#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
fn build_recent_files_submenu(recent_files: &[PathBuf]) -> MenuItem {
    let mut items = Vec::new();
    if recent_files.is_empty() {
        items.push(MenuItem::action("暂无最近打开的文件", ClearRecentFiles));
    } else {
        for path in recent_files.iter().take(10) {
            let label = path
                .file_name()
                .and_then(|n| n.to_str())
                .filter(|s| !s.is_empty())
                .map(str::to_string)
                .unwrap_or_else(|| path.display().to_string());
            items.push(MenuItem::action(
                label,
                OpenRecentFile { path: path.clone() },
            ));
        }
        items.push(MenuItem::separator());
        items.push(MenuItem::action("清空最近记录", ClearRecentFiles));
    }

    MenuItem::submenu(Menu {
        name: "最近打开".into(),
        items,
    })
}

/// 按亮色/暗色分组构建「主题」菜单项，并为当前生效主题加上 `"✓ "` 前缀。
#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
fn build_theme_menu_items(themes: &[Theme], active_theme_id: &str) -> Vec<MenuItem> {
    let light: Vec<&Theme> = themes.iter().filter(|t| !t.is_dark).collect();
    let dark: Vec<&Theme> = themes.iter().filter(|t| t.is_dark).collect();
    let mut items = Vec::with_capacity(themes.len() + 1);

    let push_theme = |items: &mut Vec<MenuItem>, theme: &Theme| {
        let is_active = theme.id.eq_ignore_ascii_case(active_theme_id);
        let label = if is_active {
            format!("✓ {}", theme.name)
        } else {
            theme.name.clone()
        };
        items.push(MenuItem::action(
            label,
            SelectTheme {
                theme_id: theme.id.clone(),
            },
        ));
    };

    for theme in &light {
        push_theme(&mut items, theme);
    }
    if !light.is_empty() && !dark.is_empty() {
        items.push(MenuItem::separator());
    }
    for theme in &dark {
        push_theme(&mut items, theme);
    }
    items
}

/// 构建完整的 9 组中文应用菜单（供 macOS 原生顶栏动态同步与单测验证）。
#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
pub fn build_app_menus(
    themes: &[Theme],
    active_theme_id: &str,
    recent_files: &[PathBuf],
) -> Vec<Menu> {
    let trash_label = if cfg!(target_os = "macos") {
        "移至废纸篓..."
    } else {
        "移至回收站..."
    };

    vec![
        Menu {
            name: "ZeroView".into(),
            items: vec![
                MenuItem::action("关于 ZeroView...", ToggleAbout),
                MenuItem::separator(),
                MenuItem::action("偏好设置...", TogglePreferences),
                MenuItem::separator(),
                MenuItem::os_submenu("服务", SystemMenuType::Services),
                MenuItem::separator(),
                MenuItem::action("隐藏 ZeroView", HideApp),
                MenuItem::action("隐藏其他", HideOthers),
                MenuItem::action("全部显示", ShowAll),
                MenuItem::separator(),
                MenuItem::action("退出 ZeroView", Quit),
            ],
        },
        Menu {
            name: "文件".into(),
            items: vec![
                MenuItem::action("新建标签页", NewTab),
                MenuItem::action("新建窗口", NewWindow),
                MenuItem::separator(),
                MenuItem::action("在工作区中新建文档...", NewWorkspaceDoc),
                MenuItem::action("在工作区中新建文件夹...", NewWorkspaceFolder),
                MenuItem::separator(),
                MenuItem::action("打开文件...", OpenFile),
                MenuItem::action("打开文件夹...", OpenFolder),
                build_recent_files_submenu(recent_files),
                MenuItem::separator(),
                MenuItem::action("保存", SaveFile),
                MenuItem::action("另存为...", SaveAs),
                MenuItem::action("从磁盘重新加载", ReloadFromDisk),
                MenuItem::separator(),
                MenuItem::action("重命名当前文档...", RenameActiveDocument),
                MenuItem::action(trash_label, DeleteActiveDocument),
                MenuItem::separator(),
                MenuItem::submenu(Menu {
                    name: "导出".into(),
                    items: vec![
                        MenuItem::action("导出 HTML...", ExportHtml),
                        MenuItem::action("导出 PDF...", ExportPdf),
                        MenuItem::action("导出 Word (.docx)...", ExportDocx),
                    ],
                }),
                MenuItem::separator(),
                MenuItem::action("关闭标签页", CloseTab),
            ],
        },
        Menu {
            name: "编辑".into(),
            items: vec![
                MenuItem::os_action("撤销", Undo, OsAction::Undo),
                MenuItem::os_action("重做", Redo, OsAction::Redo),
                MenuItem::separator(),
                MenuItem::os_action("剪切", Cut, OsAction::Cut),
                MenuItem::os_action("复制", Copy, OsAction::Copy),
                MenuItem::action("复制为纯文本", CopyAsPlainText),
                MenuItem::action("复制为 HTML", CopyAsHtml),
                MenuItem::os_action("粘贴", Paste, OsAction::Paste),
                MenuItem::action("粘贴为纯文本", PasteAsPlainText),
                MenuItem::os_action("全选", SelectAll, OsAction::SelectAll),
                MenuItem::separator(),
                MenuItem::action("查找...", Find),
                MenuItem::action("查找下一个", FindNext),
                MenuItem::action("查找上一个", FindPrev),
                MenuItem::action("替换...", Replace),
                MenuItem::separator(),
                MenuItem::action("全局搜索...", GlobalSearch),
                MenuItem::action("快速打开...", QuickOpen),
            ],
        },
        Menu {
            name: "段落".into(),
            items: vec![
                MenuItem::action("一级标题", Heading1),
                MenuItem::action("二级标题", Heading2),
                MenuItem::action("三级标题", Heading3),
                MenuItem::action("四级标题", Heading4),
                MenuItem::action("五级标题", Heading5),
                MenuItem::action("六级标题", Heading6),
                MenuItem::action("正文段落", Paragraph),
                MenuItem::separator(),
                MenuItem::action("引用块", ToggleBlockquote),
                MenuItem::action("无序列表", ToggleBulletList),
                MenuItem::action("有序列表", ToggleOrderedList),
                MenuItem::action("任务列表", ToggleTaskList),
                MenuItem::separator(),
                MenuItem::action("代码块", InsertCodeBlock),
                MenuItem::action("数学公式块", InsertMathBlock),
                MenuItem::action("插入表格", InsertTable),
                MenuItem::action("分割线", InsertHr),
            ],
        },
        Menu {
            name: "格式".into(),
            items: vec![
                MenuItem::action("加粗", FormatBold),
                MenuItem::action("斜体", FormatItalic),
                MenuItem::action("行内代码", FormatInlineCode),
                MenuItem::action("删除线", FormatStrikethrough),
                MenuItem::action("高亮", FormatHighlight),
                MenuItem::separator(),
                MenuItem::action("插入超链接", InsertLink),
                MenuItem::separator(),
                MenuItem::action("上传全部本地图片至图床", UploadLocalImages),
            ],
        },
        Menu {
            name: "视图".into(),
            items: vec![
                MenuItem::action("显示/隐藏侧边栏", ToggleSidebar),
                MenuItem::action("文件目录面板", ShowFilesTab),
                MenuItem::action("文档大纲面板", ShowOutlineTab),
                MenuItem::action("全局搜索", ShowSearchTab),
                MenuItem::separator(),
                MenuItem::action("源代码模式", ToggleSourceMode),
                MenuItem::action("专注模式", ToggleFocusMode),
                MenuItem::action("打字机模式", ToggleTypewriterMode),
                MenuItem::separator(),
                MenuItem::action("放大视图", ZoomIn),
                MenuItem::action("缩小视图", ZoomOut),
                MenuItem::action("实际大小", ZoomReset),
            ],
        },
        Menu {
            name: "主题".into(),
            items: build_theme_menu_items(themes, active_theme_id),
        },
        Menu {
            name: "窗口".into(),
            items: vec![
                MenuItem::action("最小化", MinimizeWindow),
                MenuItem::action("缩放", ZoomWindow),
            ],
        },
        Menu {
            name: "帮助".into(),
            items: vec![
                MenuItem::action("打开说明文档", OpenReadme),
                MenuItem::action("快捷键...", ToggleShortcuts),
                MenuItem::action("打开日志目录", OpenLogsDirectory),
                MenuItem::separator(),
                MenuItem::action("关于 ZeroView...", ToggleAbout),
            ],
        },
    ]
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;
    use zeroview_theme::builtin_themes;

    #[test]
    fn shortcut_labels_adapt_to_macos_and_windows_linux() {
        assert_eq!(shortcut_label_for_platform(ShortcutHint::Save, true), "⌘S");
        assert_eq!(
            shortcut_label_for_platform(ShortcutHint::Save, false),
            "Ctrl+S"
        );
        assert_eq!(
            shortcut_label_for_platform(ShortcutHint::Replace, true),
            "⌘⌥F"
        );
        assert_eq!(
            shortcut_label_for_platform(ShortcutHint::Replace, false),
            "Ctrl+H"
        );
        assert_eq!(
            shortcut_label_for_platform(ShortcutHint::InlineCode, true),
            "⌘⇧`"
        );
        assert_eq!(
            shortcut_label_for_platform(ShortcutHint::InlineCode, false),
            "Ctrl+`"
        );
        assert_eq!(
            shortcut_label_for_platform(ShortcutHint::Blockquote, true),
            "⌘⌥Q"
        );
        assert_eq!(
            shortcut_label_for_platform(ShortcutHint::Blockquote, false),
            "Ctrl+Shift+Q"
        );
        assert_eq!(shortcut_label_for_platform(ShortcutHint::Redo, true), "⌘⇧Z");
        assert_eq!(
            shortcut_label_for_platform(ShortcutHint::Redo, false),
            "Ctrl+Y"
        );
    }

    #[test]
    fn build_app_menus_contains_nine_chinese_menus_all_headings_active_theme_and_recents() {
        let themes = builtin_themes();
        let recents = vec![
            PathBuf::from("/tmp/alpha.md"),
            PathBuf::from("/tmp/beta.md"),
        ];
        let menus = build_app_menus(&themes, "github", &recents);
        let top_names: Vec<&str> = menus.iter().map(|m| m.name.as_ref()).collect();
        assert_eq!(
            top_names,
            vec![
                "ZeroView", "文件", "编辑", "段落", "格式", "视图", "主题", "窗口", "帮助"
            ]
        );

        // 段落菜单应包含完整 1~6 级标题
        let para = menus.iter().find(|m| m.name.as_ref() == "段落").unwrap();
        let para_labels: Vec<&str> = para
            .items
            .iter()
            .filter_map(|i| match i {
                MenuItem::Action { name, .. } => Some(name.as_ref()),
                _ => None,
            })
            .collect();
        for h in [
            "一级标题",
            "二级标题",
            "三级标题",
            "四级标题",
            "五级标题",
            "六级标题",
        ] {
            assert!(para_labels.contains(&h), "段落菜单缺少 {h}");
        }

        // 主题菜单应为当前活动主题标注 ✓
        let theme_menu = menus.iter().find(|m| m.name.as_ref() == "主题").unwrap();
        assert!(theme_menu.items.iter().any(|i| matches!(
            i,
            MenuItem::Action { name, .. } if name.starts_with("✓ ")
        )));

        // 文件 -> 最近打开 子菜单应包含最近文件与清空历史
        let file_menu = menus.iter().find(|m| m.name.as_ref() == "文件").unwrap();
        let recent_sub = file_menu
            .items
            .iter()
            .find_map(|i| match i {
                MenuItem::Submenu(sub) if sub.name.as_ref() == "最近打开" => Some(sub),
                _ => None,
            })
            .expect("缺少最近打开子菜单");
        assert!(recent_sub.items.iter().any(|i| matches!(
            i,
            MenuItem::Action { name, .. } if name.as_ref() == "alpha.md"
        )));
        assert!(recent_sub.items.iter().any(|i| matches!(
            i,
            MenuItem::Action { name, .. } if name.as_ref() == "清空最近记录"
        )));

        // 帮助菜单应包含打开日志目录入口
        let help_menu = menus.iter().find(|m| m.name.as_ref() == "帮助").unwrap();
        assert!(help_menu.items.iter().any(|i| matches!(
            i,
            MenuItem::Action { name, .. } if name.as_ref() == "打开日志目录"
        )));
    }

    #[test]
    fn build_app_menus_truncates_recents_handles_empty_groups_themes_and_os_items() {
        let themes = builtin_themes();
        // 超过 10 条历史记录时，仅保留前 10 条
        let twelve: Vec<PathBuf> = (1..=12)
            .map(|i| PathBuf::from(format!("/tmp/doc_{i}.md")))
            .collect();
        let menus = build_app_menus(&themes, "nord", &twelve);

        let file_menu = menus.iter().find(|m| m.name.as_ref() == "文件").unwrap();
        let recent_sub = file_menu
            .items
            .iter()
            .find_map(|i| match i {
                MenuItem::Submenu(sub) if sub.name.as_ref() == "最近打开" => Some(sub),
                _ => None,
            })
            .unwrap();
        let recent_doc_count = recent_sub
            .items
            .iter()
            .filter(|i| matches!(i, MenuItem::Action { name, .. } if name.starts_with("doc_")))
            .count();
        assert_eq!(recent_doc_count, 10);
        assert!(!recent_sub.items.iter().any(|i| matches!(
            i,
            MenuItem::Action { name, .. } if name.as_ref() == "doc_11.md"
        )));

        // 空历史记录时显示提示项
        let empty_menus = build_app_menus(&themes, "github", &[]);
        let empty_file = empty_menus
            .iter()
            .find(|m| m.name.as_ref() == "文件")
            .unwrap();
        let empty_recent = empty_file
            .items
            .iter()
            .find_map(|i| match i {
                MenuItem::Submenu(sub) if sub.name.as_ref() == "最近打开" => Some(sub),
                _ => None,
            })
            .unwrap();
        assert!(empty_recent.items.iter().any(|i| matches!(
            i,
            MenuItem::Action { name, .. } if name.as_ref() == "暂无最近打开的文件"
        )));

        // ZeroView 菜单包含系统「服务」子菜单
        let app_menu = menus
            .iter()
            .find(|m| m.name.as_ref() == "ZeroView")
            .unwrap();
        assert!(app_menu.items.iter().any(|i| matches!(
            i,
            MenuItem::SystemMenu(os)
                if os.name.as_ref() == "服务" && os.menu_type == SystemMenuType::Services
        )));

        // 编辑菜单使用 OsAction 绑定标准系统编辑项
        let edit_menu = menus.iter().find(|m| m.name.as_ref() == "编辑").unwrap();
        let os_actions: Vec<OsAction> = edit_menu
            .items
            .iter()
            .filter_map(|i| match i {
                MenuItem::Action { os_action, .. } => *os_action,
                _ => None,
            })
            .collect();
        assert!(
            os_actions
                == vec![
                    OsAction::Undo,
                    OsAction::Redo,
                    OsAction::Cut,
                    OsAction::Copy,
                    OsAction::Paste,
                    OsAction::SelectAll,
                ]
        );

        // 主题菜单仅当前激活主题有 ✓，且亮色组在暗色组之前
        let theme_menu = menus.iter().find(|m| m.name.as_ref() == "主题").unwrap();
        let checked: Vec<&str> = theme_menu
            .items
            .iter()
            .filter_map(|i| match i {
                MenuItem::Action { name, .. } if name.starts_with("✓ ") => Some(name.as_ref()),
                _ => None,
            })
            .collect();
        assert_eq!(checked, vec!["✓ Nord"]);
        let sep_idx = theme_menu
            .items
            .iter()
            .position(|i| matches!(i, MenuItem::Separator))
            .expect("主题菜单应在亮色与暗色分组之间包含分割线");
        assert!(sep_idx > 0 && sep_idx + 1 < theme_menu.items.len());
    }

    #[test]
    fn shortcut_labels_cover_navigation_and_formatting_variants() {
        assert_eq!(
            shortcut_label_for_platform(ShortcutHint::LineStart, true),
            "⌘←"
        );
        assert_eq!(
            shortcut_label_for_platform(ShortcutHint::LineStart, false),
            "Home"
        );
        assert_eq!(
            shortcut_label_for_platform(ShortcutHint::WordLeft, true),
            "⌥←"
        );
        assert_eq!(
            shortcut_label_for_platform(ShortcutHint::WordLeft, false),
            "Ctrl+←"
        );
        assert_eq!(
            shortcut_label_for_platform(ShortcutHint::DocumentStart, true),
            "⌘↑"
        );
        assert_eq!(
            shortcut_label_for_platform(ShortcutHint::DocumentStart, false),
            "Ctrl+Home"
        );
        assert_eq!(
            shortcut_label_for_platform(ShortcutHint::DeleteWordBackward, true),
            "⌥⌫"
        );
        assert_eq!(
            shortcut_label_for_platform(ShortcutHint::DeleteWordBackward, false),
            "Ctrl+Backspace"
        );
        assert_eq!(
            shortcut_label_for_platform(ShortcutHint::DeleteToLineStart, true),
            "⌘⌫"
        );
        assert_eq!(
            shortcut_label_for_platform(ShortcutHint::Strikethrough, true),
            "⌥⇧5"
        );
        assert_eq!(
            shortcut_label_for_platform(ShortcutHint::Strikethrough, false),
            "Alt+Shift+5"
        );
        assert_eq!(shortcut_label(ShortcutHint::ToggleFocusMode), "F8");
        assert_eq!(shortcut_label(ShortcutHint::ToggleTypewriterMode), "F9");
        assert_eq!(shortcut_label(ShortcutHint::RenameDocument), "F2");
    }

    #[test]
    fn search_and_global_search_shortcuts_and_menus_are_registered() {
        assert_eq!(
            shortcut_label_for_platform(ShortcutHint::GlobalSearch, true),
            "⌘⇧F"
        );
        assert_eq!(
            shortcut_label_for_platform(ShortcutHint::GlobalSearch, false),
            "Ctrl+Shift+F"
        );
        assert_eq!(
            shortcut_label_for_platform(ShortcutHint::FindNext, true),
            "⌘G"
        );
        assert_eq!(
            shortcut_label_for_platform(ShortcutHint::FindNext, false),
            "F3"
        );
        assert_eq!(
            shortcut_label_for_platform(ShortcutHint::FindPrev, true),
            "⌘⇧G"
        );
        assert_eq!(
            shortcut_label_for_platform(ShortcutHint::FindPrev, false),
            "Shift+F3"
        );

        let themes = builtin_themes();
        let menus = build_app_menus(&themes, "github", &[]);
        let edit = menus.iter().find(|m| m.name.as_ref() == "编辑").unwrap();
        let labels: Vec<&str> = edit
            .items
            .iter()
            .filter_map(|i| match i {
                MenuItem::Action { name, .. } => Some(name.as_ref()),
                _ => None,
            })
            .collect();
        assert!(labels.contains(&"查找下一个"));
        assert!(labels.contains(&"查找上一个"));
        assert!(labels.contains(&"全局搜索..."));

        let view = menus.iter().find(|m| m.name.as_ref() == "视图").unwrap();
        let view_labels: Vec<&str> = view
            .items
            .iter()
            .filter_map(|i| match i {
                MenuItem::Action { name, .. } => Some(name.as_ref()),
                _ => None,
            })
            .collect();
        assert!(view_labels.contains(&"全局搜索"));
    }

    #[test]
    fn writing_and_clipboard_actions_and_edit_menu_entries_are_registered() {
        // 确保新增的 4 个 Action 类型均已定义并可实例化
        let _ = (
            InsertSoftBreak,
            PasteAsPlainText,
            CopyAsPlainText,
            CopyAsHtml,
        );

        let themes = builtin_themes();
        let menus = build_app_menus(&themes, "github", &[]);
        let edit = menus.iter().find(|m| m.name.as_ref() == "编辑").unwrap();
        let labels: Vec<&str> = edit
            .items
            .iter()
            .filter_map(|i| match i {
                MenuItem::Action { name, .. } => Some(name.as_ref()),
                _ => None,
            })
            .collect();

        let copy_ix = labels.iter().position(|&l| l == "复制").expect("缺少复制");
        let copy_plain_ix = labels
            .iter()
            .position(|&l| l == "复制为纯文本")
            .expect("缺少复制为纯文本");
        let copy_html_ix = labels
            .iter()
            .position(|&l| l == "复制为 HTML")
            .expect("缺少复制为 HTML");
        let paste_ix = labels.iter().position(|&l| l == "粘贴").expect("缺少粘贴");
        let paste_plain_ix = labels
            .iter()
            .position(|&l| l == "粘贴为纯文本")
            .expect("缺少粘贴为纯文本");

        assert_eq!(copy_plain_ix, copy_ix + 1);
        assert_eq!(copy_html_ix, copy_ix + 2);
        assert_eq!(paste_plain_ix, paste_ix + 1);
        assert_eq!(
            shortcut_label_for_platform(ShortcutHint::PasteAsPlainText, true),
            "⌘⇧V"
        );
        assert_eq!(
            shortcut_label_for_platform(ShortcutHint::PasteAsPlainText, false),
            "Ctrl+Shift+V"
        );
    }
}
