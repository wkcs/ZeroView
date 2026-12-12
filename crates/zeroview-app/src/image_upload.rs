//! 图床上传集成模块：支持 PicGo / PicList 内置 HTTP 服务与自定义 CLI 命令，
//! 并提供文档级本地图片扫描与无损 URL 回填替换，全程零额外依赖、后台 I/O 池异步执行。

use std::collections::HashMap;
use std::ops::Range;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::Duration;
use zeroview_core::{BlockKind, InlineSpanKind, TextBuffer, parse_blocks, parse_inline_spans};
use zeroview_export::{ImageSourceKind, classify_image_source, resolve_image_path};
use zeroview_workspace::{AppConfig, ImageUploadMode};

/// 图床上传 HTTP/CLI 超时时长（秒）。
const UPLOAD_TIMEOUT_SECS: u64 = 45;

/// 图床上传运行时配置快照（可安全跨线程发送至后台 I/O 池）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ImageUploadConfig {
    pub mode: ImageUploadMode,
    pub endpoint: String,
    pub command: String,
    pub auto_upload: bool,
}

impl ImageUploadConfig {
    pub fn from_app_config(cfg: &AppConfig) -> Self {
        Self {
            mode: cfg.image_upload_mode,
            endpoint: cfg.image_upload_endpoint.trim().to_string(),
            command: cfg.image_upload_command.trim().to_string(),
            auto_upload: cfg.auto_upload_images,
        }
    }

    pub fn is_configured(&self) -> bool {
        match self.mode {
            ImageUploadMode::None => false,
            ImageUploadMode::PicGoServer => !self.endpoint.is_empty(),
            ImageUploadMode::CustomCommand => !self.command.is_empty(),
        }
    }

    pub fn should_auto_upload(&self) -> bool {
        self.auto_upload && self.is_configured()
    }
}

/// 批量上传本地图片结果。
#[derive(Debug, Clone)]
pub struct BatchUploadResult {
    pub updated_markdown: String,
    pub uploaded_count: usize,
    pub replaced_refs: usize,
    pub skipped_missing: usize,
}

/// 文档内发现的一处本地图片 URL 字节区间与已解析的绝对文件路径。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LocalImageRef {
    pub url_range: Range<usize>,
    pub raw_url: String,
    pub abs_path: PathBuf,
}

/// 将一批本地图片路径上传至已配置的图床后端，按入参顺序返回对应的远程 URL 列表。
pub fn upload_local_images(
    paths: &[PathBuf],
    cfg: &ImageUploadConfig,
) -> Result<Vec<String>, String> {
    if paths.is_empty() {
        return Ok(Vec::new());
    }
    match cfg.mode {
        ImageUploadMode::None => Err("未开启图床上传（请在「偏好设置」中配置图床）".to_string()),
        ImageUploadMode::PicGoServer => upload_via_picgo_server(paths, &cfg.endpoint),
        ImageUploadMode::CustomCommand => upload_via_custom_command(paths, &cfg.command),
    }
}

/// 通过 PicGo / PicList HTTP 服务上传（`POST {"list": ["abs_path", ...]}`）。
fn upload_via_picgo_server(paths: &[PathBuf], endpoint: &str) -> Result<Vec<String>, String> {
    let url = endpoint.trim();
    if url.is_empty() {
        return Err("PicGo / PicList 服务地址为空".to_string());
    }
    let payload = build_picgo_list_payload(paths);
    let agent_cfg = ureq::Agent::config_builder()
        .timeout_global(Some(Duration::from_secs(UPLOAD_TIMEOUT_SECS)))
        .build();
    let agent: ureq::Agent = agent_cfg.into();
    let mut resp = agent
        .post(url)
        .header("Content-Type", "application/json")
        .send(payload.as_bytes())
        .map_err(|e| format!("无法连接图床服务 ({url})：{e}"))?;

    let status = resp.status().as_u16();
    let body = resp
        .body_mut()
        .read_to_string()
        .map_err(|e| format!("读取图床服务响应失败：{e}"))?;
    if !(200..300).contains(&status) {
        return Err(format!("图床服务返回 HTTP {status}：{}", body.trim()));
    }
    let urls = parse_picgo_response(&body)?;
    if urls.len() < paths.len() {
        return Err(format!(
            "图床仅返回 {} 个链接，预期 {} 个",
            urls.len(),
            paths.len()
        ));
    }
    Ok(urls.into_iter().take(paths.len()).collect())
}

/// 构造 `{"list":["..."]}` JSON 请求体（严格转义反斜杠、双引号与控制字符）。
pub fn build_picgo_list_payload(paths: &[PathBuf]) -> String {
    let mut out = String::from("{\"list\":[");
    for (idx, p) in paths.iter().enumerate() {
        if idx > 0 {
            out.push(',');
        }
        out.push('"');
        let s = p.to_string_lossy();
        for ch in s.chars() {
            match ch {
                '\\' => out.push_str("\\\\"),
                '"' => out.push_str("\\\""),
                '\n' => out.push_str("\\n"),
                '\r' => out.push_str("\\r"),
                '\t' => out.push_str("\\t"),
                c if (c as u32) < 0x20 => out.push_str(&format!("\\u{:04x}", c as u32)),
                c => out.push(c),
            }
        }
        out.push('"');
    }
    out.push_str("]}");
    out
}

/// 解析 PicGo / PicList 响应 JSON：`{"success":true,"result":["https://..."]}`。
pub fn parse_picgo_response(body: &str) -> Result<Vec<String>, String> {
    let trimmed = body.trim();
    if trimmed.contains("\"success\":false") || trimmed.contains("\"success\": false") {
        let msg = extract_json_string_field(trimmed, "message")
            .unwrap_or_else(|| "PicGo / PicList 返回上传失败".to_string());
        return Err(msg);
    }
    if let Some(arr) = extract_json_string_array(trimmed, "result")
        && !arr.is_empty()
    {
        return Ok(arr);
    }
    // 兼容部分自定义代理直接返回 URL 文本或 `{"url": "https://..."}`
    if let Some(single) = extract_json_string_field(trimmed, "url")
        && (single.starts_with("http://") || single.starts_with("https://"))
    {
        return Ok(vec![single]);
    }
    let fallback = extract_http_urls_from_stdout(trimmed);
    if !fallback.is_empty() {
        return Ok(fallback);
    }
    Err(format!(
        "无法解析图床响应：{}",
        trimmed.chars().take(120).collect::<String>()
    ))
}

/// 通过自定义 CLI 命令上传图片（兼容 `picgo upload`、`piclist upload`、`uPic` 与自定义脚本）。
fn upload_via_custom_command(paths: &[PathBuf], template: &str) -> Result<Vec<String>, String> {
    let tokens = split_command_args(template);
    if tokens.is_empty() {
        return Err("自定义图床上传命令为空".to_string());
    }
    let program = &tokens[0];
    let rest = &tokens[1..];
    let has_placeholder = rest.iter().any(|t| t.contains("{path}"));

    let mut args: Vec<String> = Vec::with_capacity(rest.len() + paths.len());
    if has_placeholder {
        for tok in rest {
            if tok == "{path}" {
                for p in paths {
                    args.push(p.to_string_lossy().into_owned());
                }
            } else if tok.contains("{path}") {
                // 若嵌入在其他参数中，取首路径替换（多图时仍兼容批量）
                if let Some(first) = paths.first() {
                    args.push(tok.replace("{path}", &first.to_string_lossy()));
                }
            } else {
                args.push(tok.clone());
            }
        }
    } else {
        args.extend(rest.iter().cloned());
        for p in paths {
            args.push(p.to_string_lossy().into_owned());
        }
    }

    let mut cmd = Command::new(program);
    cmd.args(&args);
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        // 避免 Windows 弹出黑色控制台窗口闪烁
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        cmd.creation_flags(CREATE_NO_WINDOW);
    }

    let output = cmd
        .output()
        .map_err(|e| format!("启动图床命令 `{program}` 失败：{e}"))?;
    let stdout = String::from_utf8_lossy(&output.stdout);
    let stderr = String::from_utf8_lossy(&output.stderr);
    if !output.status.success() {
        let detail = if !stderr.trim().is_empty() {
            stderr.trim()
        } else {
            stdout.trim()
        };
        return Err(format!(
            "图床命令执行失败（退出码 {:?}）：{}",
            output.status.code(),
            detail.chars().take(160).collect::<String>()
        ));
    }
    let urls = extract_http_urls_from_stdout(&stdout);
    if urls.len() < paths.len() {
        return Err(format!(
            "图床命令输出中仅提取到 {} 个 URL（预期 {} 个）",
            urls.len(),
            paths.len()
        ));
    }
    // 对齐 Typora 习惯：取末尾 `paths.len()` 条 URL，跳过前序日志中的链接
    let skip = urls.len() - paths.len();
    Ok(urls.into_iter().skip(skip).collect())
}

/// 按引号规则切分命令行参数，支持单引号、双引号与反斜杠转义引号。
pub fn split_command_args(input: &str) -> Vec<String> {
    let mut args = Vec::new();
    let mut cur = String::new();
    let mut quote: Option<char> = None;
    let mut chars = input.chars().peekable();

    while let Some(ch) = chars.next() {
        if let Some(q) = quote {
            if ch == q {
                quote = None;
            } else if ch == '\\' && q == '"' && chars.peek() == Some(&'"') {
                chars.next();
                cur.push('"');
            } else {
                cur.push(ch);
            }
            continue;
        }
        match ch {
            '"' | '\'' => quote = Some(ch),
            c if c.is_whitespace() => {
                if !cur.is_empty() {
                    args.push(std::mem::take(&mut cur));
                }
            }
            other => cur.push(other),
        }
    }
    if !cur.is_empty() {
        args.push(cur);
    }
    args
}

/// 从 CLI 输出中按行提取所有 `http://` / `https://` 图片链接。
pub fn extract_http_urls_from_stdout(stdout: &str) -> Vec<String> {
    let mut urls = Vec::new();
    for line in stdout.lines() {
        let mut rest = line;
        while let Some(pos) = rest.find("https://").or_else(|| rest.find("http://")) {
            let candidate = &rest[pos..];
            let end = candidate
                .find(|c: char| {
                    c.is_whitespace() || matches!(c, '"' | '\'' | ')' | ']' | '>' | ',')
                })
                .unwrap_or(candidate.len());
            let url = &candidate[..end];
            if url.len() > 10 {
                urls.push(url.to_string());
            }
            rest = &candidate[end..];
        }
    }
    urls
}

/// 扫描整篇 Markdown 文档中的所有可上传本地图片引用（跳过围栏代码块、远程 URL 与 `data:` 内联图），
/// 返回 `(已存在的本地图片引用列表, 文件缺失而跳过的引用数量)`。
pub fn collect_local_image_refs(
    markdown: &str,
    doc_path: Option<&Path>,
) -> (Vec<LocalImageRef>, usize) {
    let buffer = TextBuffer::from_text(markdown);
    let blocks = parse_blocks(&buffer);
    let mut refs = Vec::new();
    let mut missing = 0usize;

    let mut try_push = |url_range: Range<usize>, raw_url: &str| {
        if classify_image_source(raw_url) != ImageSourceKind::Local {
            return;
        }
        if let Some(abs_path) = resolve_image_path(doc_path, raw_url)
            && abs_path.is_file()
        {
            refs.push(LocalImageRef {
                url_range,
                raw_url: raw_url.to_string(),
                abs_path,
            });
        } else {
            missing += 1;
        }
    };

    for block in &blocks {
        match &block.kind {
            BlockKind::CodeBlock { .. }
            | BlockKind::MathBlock { .. }
            | BlockKind::Frontmatter { .. }
            | BlockKind::BlankLine
            | BlockKind::ThematicBreak
            | BlockKind::Toc => {}
            BlockKind::ImageBlock { url, url_range, .. } => {
                try_push(url_range.clone(), url);
            }
            BlockKind::LinkDef { url, url_range, .. } => {
                if zeroview_export::is_image_file(Path::new(url.split('?').next().unwrap_or(url))) {
                    try_push(url_range.clone(), url);
                }
            }
            BlockKind::HtmlBlock { raw } => {
                collect_html_img_src_ranges(raw, block.range.start, &mut try_push);
            }
            _ => {
                for line_idx in block.line_range.clone() {
                    let line_range = buffer.line_byte_range(line_idx);
                    let line_text = buffer.line_text(line_idx);
                    if !line_text.contains("![")
                        && !line_text.contains("<img")
                        && !line_text.contains("<IMG")
                    {
                        continue;
                    }
                    for span in parse_inline_spans(&line_text, line_range.start) {
                        if span.kind == InlineSpanKind::Image
                            && let Some(url) = &span.url
                        {
                            let raw_slice = &markdown[span.full_range.clone()];
                            if let Some(rel_url_range) =
                                find_url_subrange_in_image_span(raw_slice, url)
                            {
                                let abs_range = (span.full_range.start + rel_url_range.start)
                                    ..(span.full_range.start + rel_url_range.end);
                                try_push(abs_range, url);
                            }
                        }
                    }
                }
            }
        }
    }

    refs.sort_by_key(|r| r.url_range.start);
    refs.dedup_by(|a, b| a.url_range == b.url_range);
    (refs, missing)
}

/// 批量上传文档中所有本地图片并返回替换后的新 Markdown（同路径图片自动去重只上传一次）。
pub fn upload_all_local_images_in_markdown(
    markdown: &str,
    doc_path: Option<&Path>,
    cfg: &ImageUploadConfig,
) -> Result<BatchUploadResult, String> {
    if !cfg.is_configured() {
        return Err("请先在「偏好设置」中配置图床上传方式".to_string());
    }
    let (refs, skipped_missing) = collect_local_image_refs(markdown, doc_path);
    if refs.is_empty() {
        return Ok(BatchUploadResult {
            updated_markdown: markdown.to_string(),
            uploaded_count: 0,
            replaced_refs: 0,
            skipped_missing,
        });
    }

    // 同一本地文件只上传一次，所有引用共享同一个远程 URL
    let mut unique_paths: Vec<PathBuf> = Vec::new();
    let mut path_to_idx: HashMap<PathBuf, usize> = HashMap::new();
    for item in &refs {
        if !path_to_idx.contains_key(&item.abs_path) {
            let idx = unique_paths.len();
            unique_paths.push(item.abs_path.clone());
            path_to_idx.insert(item.abs_path.clone(), idx);
        }
    }

    let remote_urls = upload_local_images(&unique_paths, cfg)?;
    let mut replacements: Vec<(Range<usize>, String)> = Vec::with_capacity(refs.len());
    for item in &refs {
        if let Some(&u_idx) = path_to_idx.get(&item.abs_path)
            && let Some(remote_url) = remote_urls.get(u_idx)
        {
            replacements.push((item.url_range.clone(), remote_url.clone()));
        }
    }
    let replaced_refs = replacements.len();
    let updated_markdown = apply_non_overlapping_replacements(markdown, &replacements);
    Ok(BatchUploadResult {
        updated_markdown,
        uploaded_count: unique_paths.len(),
        replaced_refs,
        skipped_missing,
    })
}

fn apply_non_overlapping_replacements(src: &str, reps: &[(Range<usize>, String)]) -> String {
    let mut out = String::with_capacity(src.len() + 64);
    let mut cursor = 0usize;
    for (r, val) in reps {
        if r.start < cursor || r.end > src.len() {
            continue;
        }
        out.push_str(&src[cursor..r.start]);
        out.push_str(val);
        cursor = r.end;
    }
    out.push_str(&src[cursor..]);
    out
}

fn find_url_subrange_in_image_span(raw_span: &str, url: &str) -> Option<Range<usize>> {
    if raw_span.starts_with("![") {
        let open_paren = raw_span.find("](")?;
        let after = &raw_span[open_paren + 2..];
        let pos = after.find(url)?;
        let s = open_paren + 2 + pos;
        return Some(s..(s + url.len()));
    }
    // HTML `<img src="...">`
    let pos = raw_span.find(url)?;
    Some(pos..(pos + url.len()))
}

fn collect_html_img_src_ranges(
    raw: &str,
    base_offset: usize,
    on_found: &mut impl FnMut(Range<usize>, &str),
) {
    let bytes = raw.as_bytes();
    let mut i = 0usize;
    while i + 4 < bytes.len() {
        if bytes[i] == b'<'
            && bytes[i + 1..i + 4].eq_ignore_ascii_case(b"img")
            && bytes
                .get(i + 4)
                .is_some_and(|b| b.is_ascii_whitespace() || *b == b'>' || *b == b'/')
        {
            let rest = &raw[i..];
            if let Some(close_rel) = zeroview_core::html::find_tag_close(rest) {
                let tag = &rest[..=close_rel];
                if let Some((rel_s, rel_e)) = locate_html_src_attr_value(tag) {
                    let val = &tag[rel_s..rel_e];
                    on_found((base_offset + i + rel_s)..(base_offset + i + rel_e), val);
                }
                i += close_rel + 1;
                continue;
            }
        }
        i += 1;
    }
}

fn locate_html_src_attr_value(tag: &str) -> Option<(usize, usize)> {
    let bytes = tag.as_bytes();
    let mut i = 4usize;
    while i + 3 < bytes.len() {
        if bytes[i..i + 3].eq_ignore_ascii_case(b"src") && bytes[i - 1].is_ascii_whitespace() {
            let mut j = i + 3;
            while j < bytes.len() && bytes[j].is_ascii_whitespace() {
                j += 1;
            }
            if bytes.get(j) != Some(&b'=') {
                i += 1;
                continue;
            }
            j += 1;
            while j < bytes.len() && bytes[j].is_ascii_whitespace() {
                j += 1;
            }
            if j >= bytes.len() {
                return None;
            }
            if matches!(bytes[j], b'"' | b'\'') {
                let q = bytes[j];
                let val_start = j + 1;
                let mut k = val_start;
                while k < bytes.len() && bytes[k] != q {
                    k += 1;
                }
                if k < bytes.len() && val_start < k {
                    return Some((val_start, k));
                }
            } else {
                let val_start = j;
                let mut k = val_start;
                while k < bytes.len()
                    && !bytes[k].is_ascii_whitespace()
                    && !matches!(bytes[k], b'>' | b'/')
                {
                    k += 1;
                }
                if val_start < k {
                    return Some((val_start, k));
                }
            }
        }
        i += 1;
    }
    None
}

fn parse_json_string_at(s: &str, quote_pos: usize) -> Option<(String, usize)> {
    let bytes = s.as_bytes();
    if bytes.get(quote_pos) != Some(&b'"') {
        return None;
    }
    let mut out = String::new();
    let mut i = quote_pos + 1;
    while i < s.len() {
        let ch = s[i..].chars().next()?;
        if ch == '"' {
            return Some((out, i + 1));
        }
        if ch == '\\' {
            i += 1;
            let esc = s[i..].chars().next()?;
            match esc {
                '"' => out.push('"'),
                '\\' => out.push('\\'),
                '/' => out.push('/'),
                'n' => out.push('\n'),
                'r' => out.push('\r'),
                't' => out.push('\t'),
                'u' if i + 5 <= s.len() => {
                    if let Ok(code) = u32::from_str_radix(&s[i + 1..i + 5], 16)
                        && let Some(uc) = char::from_u32(code)
                    {
                        out.push(uc);
                    }
                    i += 4;
                }
                other => out.push(other),
            }
            i += esc.len_utf8();
            continue;
        }
        out.push(ch);
        i += ch.len_utf8();
    }
    None
}

fn extract_json_string_field(json: &str, key: &str) -> Option<String> {
    let needle = format!("\"{key}\"");
    let pos = json.find(&needle)?;
    let rest = &json[pos + needle.len()..];
    let colon = rest.find(':')?;
    let after = rest[colon + 1..].trim_start();
    let offset = json.len() - after.len();
    parse_json_string_at(json, offset).map(|(v, _)| v)
}

fn extract_json_string_array(json: &str, key: &str) -> Option<Vec<String>> {
    let needle = format!("\"{key}\"");
    let pos = json.find(&needle)?;
    let rest = &json[pos + needle.len()..];
    let colon = rest.find(':')?;
    let after_colon = &rest[colon + 1..];
    let open_bracket = after_colon.find('[')?;
    let mut idx = (json.len() - after_colon.len()) + open_bracket + 1;
    let bytes = json.as_bytes();
    let mut items = Vec::new();
    while idx < bytes.len() {
        while idx < bytes.len() && (bytes[idx].is_ascii_whitespace() || bytes[idx] == b',') {
            idx += 1;
        }
        if idx >= bytes.len() || bytes[idx] == b']' {
            break;
        }
        if bytes[idx] == b'"' {
            let (val, next_i) = parse_json_string_at(json, idx)?;
            items.push(val);
            idx = next_i;
        } else {
            break;
        }
    }
    Some(items)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn picgo_payload_and_response_parser_handle_windows_paths_and_errors() {
        let payload = build_picgo_list_payload(&[PathBuf::from(r"C:\Users\nick\a b\1.png")]);
        assert_eq!(payload, r#"{"list":["C:\\Users\\nick\\a b\\1.png"]}"#);

        let ok = r#"{"success":true,"result":["https://cdn.example.com/a.png","https://cdn.example.com/b.png"]}"#;
        let urls = parse_picgo_response(ok).expect("应成功解析 PicGo result 数组");
        assert_eq!(
            urls,
            vec![
                "https://cdn.example.com/a.png",
                "https://cdn.example.com/b.png"
            ]
        );

        let err = r#"{"success":false,"message":"token expired"}"#;
        assert_eq!(parse_picgo_response(err).unwrap_err(), "token expired");
    }

    #[test]
    fn cli_arg_splitting_and_stdout_url_extraction_match_picgo_output() {
        let args = split_command_args(r#""C:\Program Files\PicGo\picgo.exe" upload "{path}""#);
        assert_eq!(
            args,
            vec![r"C:\Program Files\PicGo\picgo.exe", "upload", "{path}"]
        );

        let stdout = "[PicGo INFO]: Uploading...\n[PicGo SUCCESS]:\nhttps://img.cdn.io/1.png\nhttps://img.cdn.io/2.webp\n";
        let urls = extract_http_urls_from_stdout(stdout);
        assert_eq!(
            urls,
            vec!["https://img.cdn.io/1.png", "https://img.cdn.io/2.webp"]
        );
    }

    #[test]
    fn collect_local_image_refs_finds_markdown_html_and_skips_code_and_remote() {
        let tmp = std::env::temp_dir().join(format!("zv_upload_test_{}", std::process::id()));
        let _ = std::fs::create_dir_all(&tmp);
        let img = tmp.join("demo.png");
        let _ = std::fs::write(&img, b"fake");
        let doc_path = tmp.join("note.md");

        let md = "![图1](./demo.png)\n\n```md\n![跳过](./demo.png)\n```\n\n<img src=\"./demo.png\" style=\"zoom:50%;\" />\n\n![远程](https://example.com/x.png)\n\n![缺失](./missing.png)\n";
        let (refs, missing) = collect_local_image_refs(md, Some(&doc_path));
        assert_eq!(refs.len(), 2);
        assert_eq!(missing, 1);
        assert_eq!(&md[refs[0].url_range.clone()], "./demo.png");
        assert_eq!(&md[refs[1].url_range.clone()], "./demo.png");

        let _ = std::fs::remove_dir_all(&tmp);
    }
}
