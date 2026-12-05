use std::borrow::Cow;
use std::sync::OnceLock;
use syntect::highlighting::ThemeSet;
use syntect::parsing::{SyntaxReference, SyntaxSet};

/// 全仓唯一共享的 `two-face` 现代语法集合（基于纯 Rust `fancy-regex`，无 `onig` C 依赖）。
static SYNTAX_SET: OnceLock<SyntaxSet> = OnceLock::new();
/// 全仓唯一共享的代码高亮主题集合。
static THEME_SET: OnceLock<ThemeSet> = OnceLock::new();

/// 常用现代代码语言列表 `(lang_id, display_label)`，供代码块语言下拉选择器与模糊搜索复用。
pub const POPULAR_CODE_LANGUAGES: &[(&str, &str)] = &[
    ("rust", "Rust"),
    ("typescript", "TypeScript"),
    ("tsx", "TSX / React"),
    ("javascript", "JavaScript"),
    ("jsx", "JSX / React"),
    ("python", "Python"),
    ("go", "Go"),
    ("java", "Java"),
    ("kotlin", "Kotlin"),
    ("swift", "Swift"),
    ("dart", "Dart"),
    ("zig", "Zig"),
    ("c", "C"),
    ("cpp", "C++"),
    ("csharp", "C#"),
    ("objc", "Objective-C"),
    ("bash", "Bash / Shell"),
    ("zsh", "Zsh"),
    ("fish", "Fish Shell"),
    ("powershell", "PowerShell"),
    ("sql", "SQL"),
    ("json", "JSON"),
    ("yaml", "YAML"),
    ("toml", "TOML"),
    ("xml", "XML"),
    ("html", "HTML"),
    ("css", "CSS"),
    ("scss", "SCSS"),
    ("vue", "Vue"),
    ("svelte", "Svelte"),
    ("markdown", "Markdown"),
    ("dockerfile", "Dockerfile"),
    ("protobuf", "Protobuf"),
    ("graphql", "GraphQL"),
    ("nix", "Nix"),
    ("diff", "Diff / Patch"),
    ("ini", "INI / Config"),
    ("latex", "LaTeX"),
    ("makefile", "Makefile"),
    ("cmake", "CMake"),
    ("lua", "Lua"),
    ("ruby", "Ruby"),
    ("php", "PHP"),
    ("r", "R"),
    ("scala", "Scala"),
    ("haskell", "Haskell"),
    ("elixir", "Elixir"),
    ("erlang", "Erlang"),
    ("mermaid", "Mermaid 图表"),
];

/// 获取进程级唯一共享的 `two-face` 扩展语法集合。
pub fn shared_syntax_set() -> &'static SyntaxSet {
    SYNTAX_SET.get_or_init(two_face::syntax::extra_newlines)
}

/// 获取进程级唯一共享的 `syntect` 高亮主题集合。
pub fn shared_theme_set() -> &'static ThemeSet {
    THEME_SET.get_or_init(ThemeSet::load_defaults)
}

/// 归一化代码块语言标识。
///
/// - 先清理首尾空白并按空白、`','`、`';'`、`'{'` 截取首个语言 token（保留 `+`/`#`/`-`/`.` 以兼容 `c++`/`c#`/`f#`/`objective-c`）；
/// - 空串与 `plain` / `text` / `txt` / `plaintext` 显式返回 `None`（不着色）；
/// - 已登记的高频现代语言别名映射为 `two-face` 精确可识别的规范标识（零分配）；
/// - 其余未列出的自定义语言返回清洗后的小写标识，透传给 `SyntaxSet` 匹配。
pub fn normalize_syntax_lang(lang: &str) -> Option<Cow<'_, str>> {
    let token = extract_lang_token(lang);
    if token.is_empty() {
        return None;
    }

    let lower: Cow<'_, str> = if token.bytes().any(|b| b.is_ascii_uppercase()) {
        Cow::Owned(token.to_ascii_lowercase())
    } else {
        Cow::Borrowed(token)
    };

    let mapped = match lower.as_ref() {
        "plain" | "text" | "txt" | "plaintext" => return None,
        // TypeScript / JavaScript / React
        "ts" | "typescript" | "mts" | "cts" => "ts",
        // two-face 在纯 Rust syntect-fancy 下不包含独立 Babel JSX，统一映射至超集 TypeScriptReact (tsx)
        "tsx" | "typescriptreact" | "jsx" | "javascriptreact" => "tsx",
        "js" | "mjs" | "cjs" | "javascript" | "node" => "js",
        // 主流后端与系统语言
        "py" | "py3" | "python" | "python3" => "py",
        "rs" | "rust" => "rs",
        "go" | "golang" => "go",
        "java" => "java",
        "kt" | "kts" | "kotlin" => "kt",
        "swift" => "swift",
        "dart" => "dart",
        "zig" => "zig",
        "c" | "h" => "C",
        "cpp" | "c++" | "cc" | "cxx" | "hpp" | "hxx" | "hh" => "cpp",
        "cs" | "csharp" | "c#" => "cs",
        "fs" | "fsharp" | "f#" => "fs",
        "objc" | "obj-c" | "objective-c" | "objectivec" => "Objective-C",
        "asm" | "assembly" | "nasm" | "yasm" => "asm",
        // Shell 与脚本（two-face 纯 Rust syntect-fancy 未收录需 onig 的 PowerShell，平滑回退至 Shell 高亮）
        "sh" | "bash" | "zsh" | "shell" | "shellscript" | "console" | "ps1" | "pwsh"
        | "powershell" => "sh",
        "fish" => "fish",
        "bat" | "batch" | "cmd" => "bat",
        // 查询与数据/配置格式
        "sql" | "postgres" | "postgresql" | "pgsql" | "mysql" | "sqlite" | "tsql" | "plsql" => {
            "sql"
        }
        "json" | "jsonc" | "json5" => "json",
        "yml" | "yaml" => "yaml",
        "toml" => "toml",
        "xml" | "svg" | "plist" => "xml",
        "html" | "htm" => "html",
        "css" => "css",
        "scss" => "scss",
        // 显式指定精确名 "Sass"，避免按扩展名误命中位于前方的 Ruby Haml
        "sass" => "Sass",
        "vue" => "vue",
        "svelte" => "svelte",
        "md" | "markdown" | "mdx" => "md",
        // 容器、接口定义与构建工具
        "dockerfile" | "docker" => "Dockerfile",
        "proto" | "protobuf" => "proto",
        "graphql" | "gql" => "graphql",
        "nix" => "nix",
        "hcl" | "terraform" | "tf" => "tf",
        "diff" | "patch" => "diff",
        "ini" | "conf" | "cfg" | "properties" => "INI",
        "env" | "dotenv" => "env",
        "tex" | "latex" => "tex",
        "makefile" | "make" | "mk" => "Makefile",
        "cmake" => "cmake",
        // 其他高频脚本与函数式语言
        "lua" => "lua",
        "ruby" | "rb" => "rb",
        "php" => "php",
        "r" => "r",
        "scala" => "scala",
        "haskell" | "hs" => "hs",
        "elixir" | "ex" | "exs" => "ex",
        "erlang" | "erl" => "erl",
        _ => return Some(lower),
    };

    Some(Cow::Borrowed(mapped))
}

/// 按统一别名表与多级回退策略在 `SyntaxSet` 中查找真实高亮语法（绝不返回 `Plain Text`）。
pub fn find_syntax_for_lang<'a>(ss: &'a SyntaxSet, lang: &str) -> Option<&'a SyntaxReference> {
    let normalized = normalize_syntax_lang(lang)?;
    let plain_name = ss.find_syntax_plain_text().name.as_str();
    let is_real = |s: &&SyntaxReference| s.name != plain_name;

    if let Some(s) = lookup_exact(ss, normalized.as_ref()).filter(is_real) {
        return Some(s);
    }

    let raw_token = extract_lang_token(lang);
    if raw_token != normalized.as_ref()
        && let Some(s) = lookup_exact(ss, raw_token).filter(is_real)
    {
        return Some(s);
    }

    // 大小写不敏感兜底分两步：优先精确匹配语法名称，未命中再匹配扩展名，避免被前列扩展名误抢占。
    if let Some(s) = ss
        .syntaxes()
        .iter()
        .find(|s| s.name != plain_name && s.name.eq_ignore_ascii_case(normalized.as_ref()))
    {
        return Some(s);
    }

    ss.syntaxes().iter().find(|s| {
        s.name != plain_name
            && s.file_extensions
                .iter()
                .any(|ext| ext.eq_ignore_ascii_case(normalized.as_ref()))
    })
}

/// 从代码块 info 字符串中提取首个语言 token，剥离附加元信息（如 `rust,no_run`、`ts title=a`、`rust{1,3}`）。
fn extract_lang_token(lang: &str) -> &str {
    let trimmed = lang.trim();
    trimmed
        .split(|c: char| c.is_whitespace() || matches!(c, ',' | ';' | '{'))
        .next()
        .unwrap_or("")
}

fn lookup_exact<'a>(ss: &'a SyntaxSet, token: &str) -> Option<&'a SyntaxReference> {
    ss.find_syntax_by_name(token)
        .or_else(|| ss.find_syntax_by_token(token))
        .or_else(|| ss.find_syntax_by_extension(token))
}
