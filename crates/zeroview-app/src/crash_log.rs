//! 跨平台崩溃日志落盘模块。
//!
//! Windows 发行版启用了 `windows_subsystem = "windows"`，发生 Rust panic 时不会弹出控制台；
//! 本模块在启动阶段注册全局 `std::panic::set_hook`，将 panic 详情与完整堆栈
//! （`Backtrace::force_capture`）追加写入用户本地数据目录下的 `logs/crash.log`，
//! 以便无控制台环境下也能准确定位崩溃位置。

use directories::ProjectDirs;
use std::backtrace::Backtrace;
use std::fs::{self, OpenOptions};
use std::io::{self, Write};
use std::panic::PanicHookInfo;
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

/// 单个崩溃日志文件的软上限（1 MiB），超出后轮转至 `crash.prev.log`。
const MAX_CRASH_LOG_BYTES: u64 = 1024 * 1024;

/// 返回默认崩溃日志路径；若设置了非空环境变量 `ZEROVIEW_CRASH_LOG`，优先使用该路径。
pub(crate) fn crash_log_path() -> PathBuf {
    if let Some(custom) = std::env::var_os("ZEROVIEW_CRASH_LOG")
        && !custom.is_empty()
    {
        return PathBuf::from(custom);
    }
    ProjectDirs::from("io", "ZeroView", "ZeroView")
        .map(|dirs| dirs.data_local_dir().join("logs").join("crash.log"))
        .unwrap_or_else(|| PathBuf::from(".zeroview").join("logs").join("crash.log"))
}

/// 注册全局 panic 钩子：先将完整崩溃信息落盘，再交回原有 panic 钩子输出。
///
/// 钩子内部所有 I/O 错误均静默忽略，确保不会在 panic 途中触发二次 panic 导致进程异常中止。
pub(crate) fn install_panic_hook() {
    let prev_hook = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        let log_path = crash_log_path();
        let mut report = build_panic_report(info);
        // 附带本次会话最近日志面包屑，帮助还原崩溃前的运行轨迹。
        report.push_str(&format_breadcrumbs_section(
            &crate::app_log::recent_breadcrumbs(),
        ));
        if append_crash_report(&log_path, &report, MAX_CRASH_LOG_BYTES).is_ok() {
            let _ = writeln!(
                io::stderr(),
                "ZeroView panic 已记录至崩溃日志: {}",
                log_path.display()
            );
        }
        prev_hook(info);
    }));
}

/// 从任意 panic payload 中提取可读错误消息（供 panic 钩子与 `catch_unwind` 调用方共用）。
pub(crate) fn panic_payload_message(payload: &(dyn std::any::Any + Send)) -> String {
    if let Some(msg) = payload.downcast_ref::<&str>() {
        (*msg).to_string()
    } else if let Some(msg) = payload.downcast_ref::<String>() {
        msg.clone()
    } else {
        "<non-string panic payload>".to_string()
    }
}

/// 将最近日志面包屑列表格式化为可附加在崩溃报告末尾的文本块。
fn format_breadcrumbs_section(entries: &[String]) -> String {
    if entries.is_empty() {
        return String::new();
    }
    let mut out = String::from("Recent breadcrumbs (oldest -> newest):\n");
    for entry in entries {
        out.push_str("  ");
        out.push_str(entry);
        out.push('\n');
    }
    out
}

/// 从 `PanicHookInfo` 提取可读错误消息。
fn extract_panic_message(info: &PanicHookInfo<'_>) -> String {
    panic_payload_message(info.payload())
}

/// 根据 `PanicHookInfo` 组装单条崩溃报告文本（包含强制捕获的堆栈）。
fn build_panic_report(info: &PanicHookInfo<'_>) -> String {
    let thread = std::thread::current();
    let thread_name = thread.name().unwrap_or("<unnamed>");
    let thread_id = format!("{:?}", thread.id());
    let location = info
        .location()
        .map(|loc| format!("{}:{}:{}", loc.file(), loc.line(), loc.column()))
        .unwrap_or_else(|| "<unknown>".to_string());
    let message = extract_panic_message(info);
    let backtrace = Backtrace::force_capture();
    let now_secs = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0);

    format_crash_report(
        now_secs,
        env!("CARGO_PKG_VERSION"),
        crate::app_log::session_id(),
        std::env::consts::OS,
        std::env::consts::ARCH,
        std::process::id(),
        thread_name,
        &thread_id,
        &location,
        &message,
        current_image_base(),
        &backtrace.to_string(),
    )
}

/// 返回当前主程序加载基址（用于把崩溃堆栈绝对地址换算为模块相对地址 / RVA）。
fn current_image_base() -> Option<usize> {
    #[cfg(target_os = "windows")]
    {
        let module =
            unsafe { windows::Win32::System::LibraryLoader::GetModuleHandleW(None) }.ok()?;
        let base = module.0 as usize;
        (base != 0).then_some(base)
    }
    #[cfg(target_os = "linux")]
    {
        linux_image_base()
    }
    #[cfg(target_os = "macos")]
    {
        unsafe extern "C" {
            fn _dyld_get_image_header(image_index: u32) -> *const std::ffi::c_void;
        }
        let base = unsafe { _dyld_get_image_header(0) } as usize;
        (base != 0).then_some(base)
    }
    #[cfg(not(any(target_os = "windows", target_os = "linux", target_os = "macos")))]
    {
        None
    }
}

/// Linux 下从 `/proc/self/maps` 的首个映射段（start - offset）推导 PIE 加载基址。
#[cfg(target_os = "linux")]
fn linux_image_base() -> Option<usize> {
    let exe = std::fs::read_link("/proc/self/exe").ok()?;
    let exe = exe.to_str()?;
    let maps = std::fs::read_to_string("/proc/self/maps").ok()?;
    for line in maps.lines() {
        let mut fields = line.split_whitespace();
        let (Some(range), Some(_perms), Some(offset), Some(_dev), Some(_inode)) = (
            fields.next(),
            fields.next(),
            fields.next(),
            fields.next(),
            fields.next(),
        ) else {
            continue;
        };
        let Some(path) = fields.next() else {
            continue;
        };
        if path != exe {
            continue;
        }
        let Some((start_hex, _end_hex)) = range.split_once('-') else {
            continue;
        };
        let Ok(start) = usize::from_str_radix(start_hex, 16) else {
            continue;
        };
        let Ok(offset) = usize::from_str_radix(offset, 16) else {
            continue;
        };
        let base = start.checked_sub(offset)?;
        if base != 0 {
            return Some(base);
        }
    }
    None
}

/// 将结构化崩溃元信息格式化为可读文本块（纯函数，便于单测验证）。
#[allow(clippy::too_many_arguments)]
fn format_crash_report(
    unix_secs: u64,
    version: &str,
    session_id: &str,
    os: &str,
    arch: &str,
    pid: u32,
    thread_name: &str,
    thread_id: &str,
    location: &str,
    message: &str,
    image_base: Option<usize>,
    backtrace: &str,
) -> String {
    let utc = format_utc_timestamp(unix_secs);
    let image_base_line = match image_base {
        Some(base) => format!("0x{base:x}"),
        None => "unknown".to_string(),
    };
    format!(
        "============================================================\n\
         Time: {utc} (unix={unix_secs})\n\
         App: ZeroView {version} ({os}/{arch}) pid={pid}\n\
         Session: {session_id}\n\
         Thread: {thread_name} ({thread_id})\n\
         Location: {location}\n\
         Message: {message}\n\
         ImageBase: {image_base_line}\n\
         Backtrace:\n\
         {backtrace}\n"
    )
}

/// 将 Unix 秒级时间戳格式化为 ISO-8601 UTC 字符串（`YYYY-MM-DDTHH:MM:SSZ`），不引入额外日期依赖。
pub(crate) fn format_utc_timestamp(unix_secs: u64) -> String {
    let days = (unix_secs / 86_400) as i64;
    let secs_of_day = unix_secs % 86_400;
    let hour = secs_of_day / 3_600;
    let minute = (secs_of_day % 3_600) / 60;
    let second = secs_of_day % 60;

    // Howard Hinnant 的公历 civil_from_days 算法（以 1970-01-01 为第 0 天）。
    let z = days + 719_468;
    let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
    let doe = (z - era * 146_097) as u64;
    let yoe = (doe - doe / 1_460 + doe / 36_524 - doe / 146_096) / 365;
    let y = yoe as i64 + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = doy - (153 * mp + 2) / 5 + 1;
    let month = if mp < 10 { mp + 3 } else { mp - 9 };
    let year = y + i64::from(month <= 2);

    format!("{year:04}-{month:02}-{day:02}T{hour:02}:{minute:02}:{second:02}Z")
}

/// 将崩溃报告追加写入 `path`；若原文件已达到 `max_bytes`，先轮转为同目录 `crash.prev.log`。
fn append_crash_report(path: &Path, report: &str, max_bytes: u64) -> io::Result<()> {
    if let Some(parent) = path.parent()
        && !parent.as_os_str().is_empty()
    {
        fs::create_dir_all(parent)?;
    }

    if max_bytes > 0
        && let Ok(meta) = fs::metadata(path)
        && meta.len() >= max_bytes
    {
        let prev_path = rotated_log_path(path);
        let _ = fs::remove_file(&prev_path);
        let _ = fs::rename(path, &prev_path);
    }

    let mut file = OpenOptions::new().create(true).append(true).open(path)?;
    file.write_all(report.as_bytes())?;
    file.flush()?;
    let _ = file.sync_all();
    Ok(())
}

/// 生成轮转后的历史崩溃日志路径（例如 `crash.log` → `crash.prev.log`）。
fn rotated_log_path(path: &Path) -> PathBuf {
    let stem = path
        .file_stem()
        .and_then(|s| s.to_str())
        .filter(|s| !s.is_empty())
        .unwrap_or("crash");
    match path.extension().and_then(|e| e.to_str()) {
        Some(ext) if !ext.is_empty() => path.with_file_name(format!("{stem}.prev.{ext}")),
        _ => path.with_file_name(format!("{stem}.prev")),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn utc_timestamp_formats_epoch_and_leap_dates() {
        assert_eq!(format_utc_timestamp(0), "1970-01-01T00:00:00Z");
        // 2024-02-29T12:34:56Z
        assert_eq!(format_utc_timestamp(1_709_210_096), "2024-02-29T12:34:56Z");
        // 2026-12-23T00:00:00Z
        assert_eq!(format_utc_timestamp(1_797_984_000), "2026-12-23T00:00:00Z");
    }

    #[test]
    fn crash_report_contains_all_diagnostic_fields() {
        let report = format_crash_report(
            1_709_210_096,
            "0.5.2",
            "abc-123",
            "windows",
            "x86_64",
            4321,
            "main",
            "ThreadId(1)",
            "crates/zeroview-app/src/text_input.rs:236:9",
            "byte index 1 is not a char boundary",
            Some(0x1_4000_0000),
            "   0: zeroview::main",
        );
        assert!(report.contains("2024-02-29T12:34:56Z (unix=1709210096)"));
        assert!(report.contains("ZeroView 0.5.2 (windows/x86_64) pid=4321"));
        assert!(report.contains("Session: abc-123"));
        assert!(report.contains("Thread: main (ThreadId(1))"));
        assert!(report.contains("Location: crates/zeroview-app/src/text_input.rs:236:9"));
        assert!(report.contains("Message: byte index 1 is not a char boundary"));
        assert!(report.contains("ImageBase: 0x140000000"));
        assert!(report.contains("0: zeroview::main"));
    }

    #[test]
    fn crash_report_marks_unknown_image_base() {
        let report = format_crash_report(
            0,
            "0.5.2",
            "s",
            "linux",
            "x86_64",
            1,
            "main",
            "ThreadId(1)",
            "<unknown>",
            "boom",
            None,
            "   0: ??",
        );
        assert!(report.contains("ImageBase: unknown"));
    }

    #[test]
    fn breadcrumb_section_lists_entries_in_order_and_empty_when_absent() {
        assert_eq!(format_breadcrumbs_section(&[]), "");
        let section = format_breadcrumbs_section(&[
            "2024-02-29T12:00:00Z INFO first".to_string(),
            "2024-02-29T12:00:01Z WARN second".to_string(),
        ]);
        assert!(section.starts_with("Recent breadcrumbs (oldest -> newest):\n"));
        assert!(section.contains("  2024-02-29T12:00:00Z INFO first\n"));
        assert!(section.contains("  2024-02-29T12:00:01Z WARN second\n"));
        assert!(section.find("first").unwrap() < section.find("second").unwrap());
    }

    #[test]
    fn panic_payload_message_reads_static_and_owned_strings() {
        let owned: Box<dyn std::any::Any + Send> = Box::new("boom");
        assert_eq!(panic_payload_message(owned.as_ref()), "boom");
        let owned: Box<dyn std::any::Any + Send> = Box::new(String::from("动态消息"));
        assert_eq!(panic_payload_message(owned.as_ref()), "动态消息");
        let owned: Box<dyn std::any::Any + Send> = Box::new(42u32);
        assert_eq!(
            panic_payload_message(owned.as_ref()),
            "<non-string panic payload>"
        );
    }

    #[test]
    fn append_crash_report_creates_dirs_appends_and_rotates() {
        let base = std::env::temp_dir().join(format!(
            "zeroview_crash_log_test_{}_{}",
            std::process::id(),
            SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .map(|d| d.as_nanos())
                .unwrap_or(0)
        ));
        let _ = fs::remove_dir_all(&base);
        let log_path = base.join("logs").join("crash.log");

        append_crash_report(&log_path, "first panic\n", 32).unwrap();
        append_crash_report(&log_path, "second panic\n", 32).unwrap();
        let combined = fs::read_to_string(&log_path).unwrap();
        assert_eq!(combined, "first panic\nsecond panic\n");

        // 已有内容 25B < 32B，再写入一条超过阈值后，下一次写入触发轮转
        append_crash_report(&log_path, "third panic\n", 32).unwrap();
        assert!(fs::metadata(&log_path).unwrap().len() >= 32);

        append_crash_report(&log_path, "fourth panic\n", 32).unwrap();
        let current = fs::read_to_string(&log_path).unwrap();
        let prev = fs::read_to_string(base.join("logs").join("crash.prev.log")).unwrap();
        assert_eq!(current, "fourth panic\n");
        assert!(prev.contains("first panic"));
        assert!(prev.contains("third panic"));

        let _ = fs::remove_dir_all(&base);
    }
}
