//! 结构化运行日志与会话面包屑。
//!
//! 通过实现 `log::Log` 统一接管应用自身与 GPUI 及其依赖经 `log` facade 输出的日志，
//! 按大小轮转写入本地数据目录 `logs/app.log`，同时在内存中维护最近若干条日志面包屑，
//! 由 `crash_log` 在 panic 时一并写入崩溃报告，用于还原“崩溃前发生了什么”。
//!
//! 日志级别由环境变量 `ZEROVIEW_LOG`（`off`/`error`/`warn`/`info`/`debug`/`trace`）控制，
//! 默认 `info`；日志文件路径可由 `ZEROVIEW_LOG_FILE` 覆盖。

use log::{Level, LevelFilter, Log, Metadata, Record};
use std::collections::VecDeque;
use std::fs::{self, File, OpenOptions};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Mutex, OnceLock, TryLockError};
use std::time::{SystemTime, UNIX_EPOCH};

use crate::crash_log::format_utc_timestamp;

/// 单个日志文件的软上限（4 MiB），超出后轮转。
const MAX_LOG_BYTES: u64 = 4 * 1024 * 1024;
/// 历史日志备份份数上限（`app.1.log` ... `app.N.log`）。
const MAX_BACKUP_FILES: usize = 3;
/// 内存面包屑保留条数上限。
const BREADCRUMB_CAPACITY: usize = 200;
/// 单条日志消息最大字符数，避免超长内容撑爆日志与崩溃报告。
const MAX_MESSAGE_CHARS: usize = 4096;
/// 面包屑单条最大字符数。
const MAX_BREADCRUMB_CHARS: usize = 512;

static INITED: AtomicBool = AtomicBool::new(false);
static BREADCRUMBS: OnceLock<Mutex<VecDeque<String>>> = OnceLock::new();

fn breadcrumbs() -> &'static Mutex<VecDeque<String>> {
    BREADCRUMBS.get_or_init(|| Mutex::new(VecDeque::with_capacity(BREADCRUMB_CAPACITY)))
}

/// 返回默认日志文件路径；优先使用 `ZEROVIEW_LOG_FILE`，其次与自定义崩溃日志同目录。
fn app_log_path() -> PathBuf {
    if let Some(custom) = std::env::var_os("ZEROVIEW_LOG_FILE")
        && !custom.is_empty()
    {
        return PathBuf::from(custom);
    }
    if let Some(crash) = std::env::var_os("ZEROVIEW_CRASH_LOG")
        && !crash.is_empty()
    {
        let crash_path = PathBuf::from(crash);
        if let Some(parent) = crash_path.parent()
            && !parent.as_os_str().is_empty()
        {
            return parent.join("app.log");
        }
    }
    directories::ProjectDirs::from("io", "ZeroView", "ZeroView")
        .map(|dirs| dirs.data_local_dir().join("logs").join("app.log"))
        .unwrap_or_else(|| PathBuf::from(".zeroview").join("logs").join("app.log"))
}

/// 返回日志目录（`app.log` 与默认 `crash.log` 所在目录），供帮助菜单打开日志目录使用。
pub(crate) fn log_dir() -> PathBuf {
    let path = app_log_path();
    path.parent()
        .filter(|p| !p.as_os_str().is_empty())
        .map(Path::to_path_buf)
        .unwrap_or_else(|| PathBuf::from("."))
}

/// 解析 `ZEROVIEW_LOG` 指定的日志级别，未设置或非法值回退 `info`。
fn resolve_level() -> LevelFilter {
    let raw = std::env::var("ZEROVIEW_LOG").unwrap_or_default();
    match raw.trim().to_ascii_lowercase().as_str() {
        "off" => LevelFilter::Off,
        "error" => LevelFilter::Error,
        "warn" => LevelFilter::Warn,
        "info" => LevelFilter::Info,
        "debug" => LevelFilter::Debug,
        "trace" => LevelFilter::Trace,
        _ => LevelFilter::Info,
    }
}

/// 当前进程会话标识（pid + 启动纳秒低位），用于把日志、面包屑与崩溃报告关联到同一次运行。
pub(crate) fn session_id() -> &'static str {
    static SESSION: OnceLock<String> = OnceLock::new();
    SESSION.get_or_init(|| {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_nanos() as u64)
            .unwrap_or(0);
        format!("{:x}-{:x}", std::process::id(), nanos & 0xffff_ffff_ffff)
    })
}

/// 安装全局日志器（幂等）。安装失败时静默忽略，不影响应用启动。
pub(crate) fn init() {
    if INITED.swap(true, Ordering::SeqCst) {
        return;
    }
    let level = resolve_level();
    let logger = Box::leak(Box::new(FileLogger::new(
        app_log_path(),
        MAX_LOG_BYTES,
        MAX_BACKUP_FILES,
    )));
    if log::set_logger(logger).is_ok() {
        log::set_max_level(level);
    }
}

/// 返回当前内存中保留的最近日志面包屑（从旧到新）；panic 钩子调用时使用 `try_lock` 避免死锁。
pub(crate) fn recent_breadcrumbs() -> Vec<String> {
    match breadcrumbs().try_lock() {
        Ok(guard) => guard.iter().cloned().collect(),
        Err(TryLockError::Poisoned(poisoned)) => poisoned.into_inner().iter().cloned().collect(),
        Err(TryLockError::WouldBlock) => Vec::new(),
    }
}

fn now_unix_secs() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

/// 裁剪超长单行文本并折叠换行，保证日志保持“一行一条”。
fn sanitize_message(message: &str, max_chars: usize) -> String {
    let mut out = String::with_capacity(message.len().min(max_chars * 2));
    for (count, ch) in message.chars().enumerate() {
        if count >= max_chars {
            out.push('…');
            break;
        }
        match ch {
            '\n' => out.push_str("\\n"),
            '\r' => out.push(' '),
            '\t' => out.push_str("\\t"),
            other => out.push(other),
        }
    }
    out
}

/// 格式化完整日志行（纯函数，便于单测校验）。
fn format_log_line(
    unix_secs: u64,
    level: Level,
    session: &str,
    thread: &str,
    target: &str,
    message: &str,
) -> String {
    let ts = format_utc_timestamp(unix_secs);
    let msg = sanitize_message(message, MAX_MESSAGE_CHARS);
    format!(
        "[{ts}] [{}] [session={session}] [thread={thread}] {target}: {msg}\n",
        level.as_str()
    )
}

/// 格式化面包屑单行摘要。
fn format_breadcrumb(unix_secs: u64, level: Level, target: &str, message: &str) -> String {
    let ts = format_utc_timestamp(unix_secs);
    let msg = sanitize_message(message, MAX_BREADCRUMB_CHARS);
    format!("{ts} {} {target}: {msg}", level.as_str())
}

/// 将一条面包屑推入有界队列（纯函数供单测覆盖容量淘汰行为）。
fn push_breadcrumb_capped(queue: &mut VecDeque<String>, entry: String, cap: usize) {
    if cap == 0 {
        return;
    }
    while queue.len() >= cap {
        queue.pop_front();
    }
    queue.push_back(entry);
}

fn record_breadcrumb(entry: String) {
    if let Ok(mut queue) = breadcrumbs().lock() {
        push_breadcrumb_capped(&mut queue, entry, BREADCRUMB_CAPACITY);
    }
}

/// 轮转后的备份文件路径：`app.log` → `app.1.log`、`app.2.log` ...
fn backup_path(path: &Path, idx: usize) -> PathBuf {
    if idx == 0 {
        return path.to_path_buf();
    }
    let stem = path
        .file_stem()
        .and_then(|s| s.to_str())
        .filter(|s| !s.is_empty())
        .unwrap_or("app");
    match path.extension().and_then(|e| e.to_str()) {
        Some(ext) if !ext.is_empty() => path.with_file_name(format!("{stem}.{idx}.{ext}")),
        _ => path.with_file_name(format!("{stem}.{idx}")),
    }
}

/// 轮转日志文件：删除最旧备份，其余编号递增，当前文件改名为 `*.1.*`。
fn rotate_log_files(path: &Path, max_backups: usize) {
    if max_backups == 0 {
        let _ = fs::remove_file(path);
        return;
    }
    let oldest = backup_path(path, max_backups);
    let _ = fs::remove_file(&oldest);
    for idx in (1..max_backups).rev() {
        let from = backup_path(path, idx);
        let to = backup_path(path, idx + 1);
        if from.exists() {
            let _ = fs::remove_file(&to);
            let _ = fs::rename(&from, &to);
        }
    }
    let first = backup_path(path, 1);
    let _ = fs::remove_file(&first);
    let _ = fs::rename(path, &first);
}

struct LogSink {
    file: Option<File>,
    written: u64,
}

struct FileLogger {
    path: PathBuf,
    max_bytes: u64,
    max_backups: usize,
    sink: Mutex<LogSink>,
}

impl FileLogger {
    fn new(path: PathBuf, max_bytes: u64, max_backups: usize) -> Self {
        Self {
            path,
            max_bytes,
            max_backups,
            sink: Mutex::new(LogSink {
                file: None,
                written: 0,
            }),
        }
    }

    fn write_entry(&self, line: &str) {
        let mut sink = match self.sink.lock() {
            Ok(guard) => guard,
            Err(poisoned) => poisoned.into_inner(),
        };
        let line_bytes = line.len() as u64;
        if self.max_bytes > 0 && sink.written > 0 && sink.written + line_bytes > self.max_bytes {
            sink.file = None;
            rotate_log_files(&self.path, self.max_backups);
            sink.written = 0;
        }
        if sink.file.is_none() {
            if let Some(parent) = self.path.parent()
                && !parent.as_os_str().is_empty()
            {
                let _ = fs::create_dir_all(parent);
            }
            match OpenOptions::new()
                .create(true)
                .append(true)
                .open(&self.path)
            {
                Ok(file) => {
                    sink.written = file.metadata().map(|m| m.len()).unwrap_or(0);
                    sink.file = Some(file);
                }
                Err(_) => return,
            }
        }
        if let Some(file) = sink.file.as_mut() {
            if file.write_all(line.as_bytes()).is_ok() {
                let _ = file.flush();
                sink.written = sink.written.saturating_add(line_bytes);
            } else {
                sink.file = None;
            }
        }
    }

    fn flush_file(&self) {
        let mut sink = match self.sink.lock() {
            Ok(guard) => guard,
            Err(poisoned) => poisoned.into_inner(),
        };
        if let Some(file) = sink.file.as_mut() {
            let _ = file.flush();
        }
    }
}

impl Log for FileLogger {
    fn enabled(&self, metadata: &Metadata<'_>) -> bool {
        metadata.level() <= log::max_level()
    }

    fn log(&self, record: &Record<'_>) {
        if !self.enabled(record.metadata()) {
            return;
        }
        let message = record.args().to_string();
        let target = record.target();
        let thread_name = std::thread::current()
            .name()
            .unwrap_or("unnamed")
            .to_string();
        let unix_secs = now_unix_secs();
        let session = session_id();
        let line = format_log_line(
            unix_secs,
            record.level(),
            session,
            &thread_name,
            target,
            &message,
        );
        record_breadcrumb(format_breadcrumb(
            unix_secs,
            record.level(),
            target,
            &message,
        ));
        self.write_entry(&line);
    }

    fn flush(&self) {
        self.flush_file();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp_log_base(tag: &str) -> PathBuf {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0);
        std::env::temp_dir().join(format!(
            "zeroview_app_log_test_{tag}_{}_{nanos}",
            std::process::id()
        ))
    }

    #[test]
    fn format_log_line_contains_all_diagnostic_fields_and_sanitizes_newlines() {
        let line = format_log_line(
            1_709_210_096,
            Level::Warn,
            "abc-123",
            "zv-cpu-0",
            "zeroview::mermaid",
            "line1\nline2\tend",
        );
        assert!(line.contains("[2024-02-29T12:34:56Z]"));
        assert!(line.contains("[WARN]"));
        assert!(line.contains("[session=abc-123]"));
        assert!(line.contains("[thread=zv-cpu-0]"));
        assert!(line.contains("zeroview::mermaid: line1\\nline2\\tend"));
        assert!(line.ends_with('\n'));
        assert_eq!(line.matches('\n').count(), 1, "单条日志必须保持单行");
    }

    #[test]
    fn sanitize_message_truncates_long_messages() {
        let long = "x".repeat(MAX_MESSAGE_CHARS + 100);
        let out = sanitize_message(&long, MAX_MESSAGE_CHARS);
        assert!(out.ends_with('…'));
        assert_eq!(out.chars().count(), MAX_MESSAGE_CHARS + 1);
    }

    #[test]
    fn breadcrumb_queue_keeps_latest_items_within_capacity() {
        let mut queue = VecDeque::new();
        for i in 0..5 {
            push_breadcrumb_capped(&mut queue, format!("e{i}"), 3);
        }
        let items: Vec<&str> = queue.iter().map(String::as_str).collect();
        assert_eq!(items, vec!["e2", "e3", "e4"]);
    }

    #[test]
    fn file_logger_appends_and_rotates_backups() {
        let base = temp_log_base("rotate");
        let _ = fs::remove_dir_all(&base);
        let log_path = base.join("logs").join("app.log");
        let logger = FileLogger::new(log_path.clone(), 24, 2);

        logger.write_entry("1111111111\n"); // 11B
        logger.write_entry("2222222222\n"); // 11B -> 累计 22B
        assert_eq!(
            fs::read_to_string(&log_path).unwrap(),
            "1111111111\n2222222222\n"
        );

        // 22B + 11B > 24B，触发轮转后再写入
        logger.write_entry("3333333333\n");
        assert_eq!(fs::read_to_string(&log_path).unwrap(), "3333333333\n");
        assert_eq!(
            fs::read_to_string(backup_path(&log_path, 1)).unwrap(),
            "1111111111\n2222222222\n"
        );

        // 再次轮转并验证备份编号顺移：app.2 保留更早批次，app.1 保留上一批次
        logger.write_entry("4444444444\n");
        logger.write_entry("5555555555\n");
        assert_eq!(fs::read_to_string(&log_path).unwrap(), "5555555555\n");
        assert_eq!(
            fs::read_to_string(backup_path(&log_path, 1)).unwrap(),
            "3333333333\n4444444444\n"
        );
        assert_eq!(
            fs::read_to_string(backup_path(&log_path, 2)).unwrap(),
            "1111111111\n2222222222\n"
        );
        assert!(!backup_path(&log_path, 3).exists());

        let _ = fs::remove_dir_all(&base);
    }
}
