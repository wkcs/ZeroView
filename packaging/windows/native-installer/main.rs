#![cfg_attr(not(test), windows_subsystem = "windows")]

mod win32_ffi;
mod zip_inflate;

use std::env;
use std::fs;
use std::path::{Path, PathBuf};
use std::ptr::{null, null_mut};
use std::sync::{Arc, Mutex};
use std::thread;
use win32_ffi::*;
use zip_inflate::{extract_entry, parse_zip};

const MAGIC_FOOTER: &[u8; 8] = b"ZVINST01";
/// 当安装包内置 `install-meta.txt` 缺失时使用的兜底版本号，由版本管理脚本同步维护。
const DEFAULT_VERSION: &str = "0.3.1";

const IDC_PATH_EDIT: usize = 101;
const IDC_BROWSE_BTN: usize = 102;
const IDC_CHK_DESKTOP: usize = 103;
const IDC_CHK_STARTMENU: usize = 104;
const IDC_CHK_ASSOC: usize = 105;
const IDC_CHK_PATH: usize = 106;
const IDC_CHK_CONTEXT: usize = 107;
const IDC_PROGRESS: usize = 108;
const IDC_STATUS_LBL: usize = 109;
const IDC_INSTALL_BTN: usize = 110;
const IDC_CANCEL_BTN: usize = 111;
const IDC_CHK_LAUNCH: usize = 112;

const WM_APP_PROGRESS: u32 = WM_APP + 1;
const WM_APP_DONE: u32 = WM_APP + 2;
const WM_APP_ERROR: u32 = WM_APP + 3;

struct Strings {
    zh: bool,
}

impl Strings {
    fn detect() -> Self {
        Self {
            zh: is_chinese_ui(),
        }
    }

    fn title(&self, version: &str) -> String {
        if self.zh {
            format!("ZeroView 安装向导 (v{version})")
        } else {
            format!("ZeroView Setup (v{version})")
        }
    }

    fn header(&self, version: &str) -> String {
        if self.zh {
            format!("ZeroView v{version} — 纯 Rust 高速 Markdown 编辑器")
        } else {
            format!("ZeroView v{version} — Pure-Rust Markdown Editor & Reader")
        }
    }

    fn dir_label(&self) -> &'static str {
        if self.zh { "安装目录：" } else { "Install folder:" }
    }

    fn browse(&self) -> &'static str {
        if self.zh { "浏览..." } else { "Browse..." }
    }

    fn browse_title(&self) -> &'static str {
        if self.zh { "选择 ZeroView 安装目录" } else { "Select ZeroView install folder" }
    }

    fn opt_desktop(&self) -> &'static str {
        if self.zh { "创建桌面快捷方式" } else { "Create Desktop shortcut" }
    }

    fn opt_startmenu(&self) -> &'static str {
        if self.zh { "创建开始菜单快捷方式与卸载入口" } else { "Create Start Menu shortcuts" }
    }

    fn opt_assoc(&self) -> &'static str {
        if self.zh {
            "关联 Markdown 文件 (.md / .markdown / .mkd)"
        } else {
            "Associate Markdown files (.md / .markdown / .mkd)"
        }
    }

    fn opt_context(&self) -> &'static str {
        if self.zh {
            "添加资源管理器右键菜单（通过 ZeroView 打开文件夹）"
        } else {
            "Add 'Open with ZeroView' to folder context menu"
        }
    }

    /// Windows 资源管理器右键菜单里显示的菜单项文本。
    fn context_menu_label(&self) -> &'static str {
        if self.zh {
            "通过 ZeroView 打开"
        } else {
            "Open with ZeroView"
        }
    }

    fn opt_path(&self) -> &'static str {
        if self.zh {
            "将 ZeroView 添加到当前用户 PATH 环境变量"
        } else {
            "Add ZeroView folder to user PATH"
        }
    }

    fn ready(&self) -> &'static str {
        if self.zh { "准备就绪，点击“立即安装”开始。" } else { "Ready to install." }
    }

    fn installing(&self) -> &'static str {
        if self.zh { "正在安装文件并配置系统集成..." } else { "Installing files and system integration..." }
    }

    fn done_status(&self) -> &'static str {
        if self.zh { "安装完成！" } else { "Installation complete!" }
    }

    fn install_btn(&self) -> &'static str {
        if self.zh { "立即安装" } else { "Install" }
    }

    fn cancel_btn(&self) -> &'static str {
        if self.zh { "取消" } else { "Cancel" }
    }

    fn finish_btn(&self) -> &'static str {
        if self.zh { "完成" } else { "Finish" }
    }

    fn launch_chk(&self) -> &'static str {
        if self.zh { "立即启动 ZeroView" } else { "Launch ZeroView now" }
    }

    fn err_title(&self) -> &'static str {
        if self.zh { "ZeroView 安装错误" } else { "ZeroView Setup Error" }
    }

    fn uninstall_title(&self) -> &'static str {
        if self.zh { "卸载 ZeroView" } else { "Uninstall ZeroView" }
    }

    fn uninstall_confirm(&self, dir: &Path) -> String {
        if self.zh {
            format!("确定要卸载 ZeroView 吗？\n\n将移除程序文件、快捷方式及系统文件关联：\n{}", dir.display())
        } else {
            format!("Are you sure you want to uninstall ZeroView?\n\nThis will remove application files, shortcuts, and file associations from:\n{}", dir.display())
        }
    }

    fn uninstall_done(&self) -> &'static str {
        if self.zh { "ZeroView 已成功卸载。" } else { "ZeroView has been uninstalled." }
    }
}

#[derive(Clone)]
struct InstallOptions {
    install_dir: PathBuf,
    desktop_shortcut: bool,
    start_menu: bool,
    associate_md: bool,
    add_to_path: bool,
    context_menu: bool,
}

struct PayloadInfo {
    stub_bytes: Vec<u8>,
    zip_bytes: Vec<u8>,
    version: String,
}

struct UiState {
    strings: Strings,
    payload: Arc<PayloadInfo>,
    edit_path: HWND,
    btn_browse: HWND,
    chk_desktop: HWND,
    chk_startmenu: HWND,
    chk_assoc: HWND,
    chk_path: HWND,
    chk_context: HWND,
    progress: HWND,
    lbl_status: HWND,
    btn_install: HWND,
    btn_cancel: HWND,
    chk_launch: HWND,
    installed_exe: Option<PathBuf>,
    finished: bool,
    installing: bool,
    last_error: Arc<Mutex<Option<String>>>,
}

static mut G_UI: *mut UiState = null_mut();

fn default_install_dir() -> PathBuf {
    if let Ok(local) = env::var("LOCALAPPDATA") {
        PathBuf::from(local).join("Programs").join("ZeroView")
    } else if let Ok(profile) = env::var("USERPROFILE") {
        PathBuf::from(profile).join("ZeroView")
    } else {
        PathBuf::from(r"C:\ZeroView")
    }
}

fn desktop_dir() -> Option<PathBuf> {
    env::var("USERPROFILE").ok().map(|p| PathBuf::from(p).join("Desktop"))
}

fn start_menu_dir() -> Option<PathBuf> {
    env::var("APPDATA").ok().map(|p| {
        PathBuf::from(p)
            .join("Microsoft")
            .join("Windows")
            .join("Start Menu")
            .join("Programs")
            .join("ZeroView")
    })
}

fn load_embedded_payload() -> Result<Option<PayloadInfo>, String> {
    let exe_path = env::current_exe().map_err(|e| format!("current_exe failed: {e}"))?;
    let bytes = fs::read(&exe_path).map_err(|e| format!("Failed to read installer binary: {e}"))?;
    if bytes.len() < 16 {
        return Ok(None);
    }
    let tail_magic = &bytes[bytes.len() - 8..];
    if tail_magic != MAGIC_FOOTER {
        return Ok(None);
    }
    let off_bytes: [u8; 8] = bytes[bytes.len() - 16..bytes.len() - 8]
        .try_into()
        .map_err(|_| "Invalid payload offset".to_string())?;
    let zip_offset = u64::from_le_bytes(off_bytes) as usize;
    let zip_end = bytes.len() - 16;
    if zip_offset >= zip_end {
        return Err("Corrupt installer payload offset".into());
    }
    let stub_bytes = bytes[..zip_offset].to_vec();
    let zip_bytes = bytes[zip_offset..zip_end].to_vec();

    // Read version from install-meta.txt inside ZIP if present
    let entries = parse_zip(&zip_bytes)?;
    let mut version = DEFAULT_VERSION.to_string();
    if let Some(meta) = entries.iter().find(|e| e.name == "install-meta.txt") {
        if let Ok(raw) = extract_entry(meta) {
            let text = String::from_utf8_lossy(&raw);
            for line in text.lines() {
                if let Some(v) = line.strip_prefix("version=") {
                    version = v.trim().to_string();
                }
            }
        }
    }

    Ok(Some(PayloadInfo {
        stub_bytes,
        zip_bytes,
        version,
    }))
}

fn perform_install<F: Fn(u32)>(
    payload: &PayloadInfo,
    opts: &InstallOptions,
    on_progress: F,
) -> Result<PathBuf, String> {
    on_progress(5);
    let entries = parse_zip(&payload.zip_bytes)?;
    fs::create_dir_all(&opts.install_dir).map_err(|e| {
        format!(
            "Failed to create install directory '{}': {e}",
            opts.install_dir.display()
        )
    })?;

    let total = entries.len().max(1);
    for (idx, entry) in entries.iter().enumerate() {
        if entry.name.ends_with('/') {
            continue;
        }
        let rel = entry.name.trim_start_matches('/');
        if rel.contains("..") {
            return Err(format!("Unsafe archive path: {}", entry.name));
        }
        let dest = opts.install_dir.join(rel.replace('/', "\\"));
        if let Some(parent) = dest.parent() {
            fs::create_dir_all(parent)
                .map_err(|e| format!("Failed to create directory {}: {e}", parent.display()))?;
        }
        let data = extract_entry(entry)?;
        fs::write(&dest, &data).map_err(|e| {
            format!(
                "Failed to write '{}' (close ZeroView if it is currently running): {e}",
                dest.display()
            )
        })?;
        let pct = 10 + (((idx + 1) * 65) / total) as u32;
        on_progress(pct);
    }

    let exe_path = opts.install_dir.join("zeroview.exe");
    if !exe_path.is_file() {
        return Err("Archive did not contain zeroview.exe".into());
    }

    // Write stripped uninstaller stub
    let uninstaller_path = opts.install_dir.join("uninstall.exe");
    fs::write(&uninstaller_path, &payload.stub_bytes).map_err(|e| {
        format!(
            "Failed to write uninstaller '{}': {e}",
            uninstaller_path.display()
        )
    })?;

    let mut manifest = format!(
        "install_dir={}\nversion={}\n",
        opts.install_dir.display(),
        payload.version
    );

    on_progress(80);

    // Register Windows Apps & Features Uninstall entry
    let uninstall_key = r"Software\Microsoft\Windows\CurrentVersion\Uninstall\ZeroView";
    reg_set_sz(uninstall_key, Some("DisplayName"), "ZeroView")?;
    reg_set_sz(uninstall_key, Some("DisplayVersion"), &payload.version)?;
    reg_set_sz(uninstall_key, Some("Publisher"), "ZeroView Contributors")?;
    reg_set_sz(
        uninstall_key,
        Some("DisplayIcon"),
        &format!("{},0", exe_path.display()),
    )?;
    reg_set_sz(
        uninstall_key,
        Some("InstallLocation"),
        &opts.install_dir.display().to_string(),
    )?;
    reg_set_sz(
        uninstall_key,
        Some("UninstallString"),
        &format!("\"{}\" --uninstall", uninstaller_path.display()),
    )?;
    reg_set_sz(
        uninstall_key,
        Some("QuietUninstallString"),
        &format!("\"{}\" --uninstall --silent", uninstaller_path.display()),
    )?;
    reg_set_dword(uninstall_key, "NoModify", 1)?;
    reg_set_dword(uninstall_key, "NoRepair", 1)?;

    // Shortcuts
    if opts.start_menu {
        if let Some(sm_dir) = start_menu_dir() {
            let _ = create_shortcut(
                &sm_dir.join("ZeroView.lnk"),
                &exe_path,
                None,
                Some(&opts.install_dir),
                "ZeroView",
                Some(&exe_path),
            );
            let _ = create_shortcut(
                &sm_dir.join("Uninstall ZeroView.lnk"),
                &uninstaller_path,
                Some("--uninstall"),
                Some(&opts.install_dir),
                "Uninstall ZeroView",
                Some(&uninstaller_path),
            );
            manifest.push_str(&format!("start_menu={}\n", sm_dir.display()));
        }
    }

    if opts.desktop_shortcut {
        if let Some(desk) = desktop_dir() {
            let lnk = desk.join("ZeroView.lnk");
            let _ = create_shortcut(
                &lnk,
                &exe_path,
                None,
                Some(&opts.install_dir),
                "ZeroView",
                Some(&exe_path),
            );
            manifest.push_str(&format!("desktop_lnk={}\n", lnk.display()));
        }
    }

    on_progress(90);

    // Markdown file associations (HKCU\Software\Classes)
    if opts.associate_md {
        let prog_id = "ZeroView.MarkdownFile";
        let cls_root = format!(r"Software\Classes\{prog_id}");
        reg_set_sz(&cls_root, None, "Markdown Document")?;
        reg_set_sz(
            &format!(r"{cls_root}\DefaultIcon"),
            None,
            &format!("\"{}\",0", exe_path.display()),
        )?;
        reg_set_sz(
            &format!(r"{cls_root}\shell\open\command"),
            None,
            &format!("\"{}\" \"%1\"", exe_path.display()),
        )?;

        for ext in [".md", ".markdown", ".mkd", ".mdown"] {
            reg_set_sz(
                &format!(r"Software\Classes\{ext}\OpenWithProgids"),
                Some(prog_id),
                "",
            )?;
        }

        // RegisteredApplications so Windows Default Apps shows ZeroView
        reg_set_sz(
            r"Software\ZeroView\Capabilities",
            Some("ApplicationName"),
            "ZeroView",
        )?;
        reg_set_sz(
            r"Software\ZeroView\Capabilities",
            Some("ApplicationDescription"),
            "ZeroView",
        )?;
        for ext in [".md", ".markdown", ".mkd", ".mdown"] {
            reg_set_sz(
                r"Software\ZeroView\Capabilities\FileAssociations",
                Some(ext),
                prog_id,
            )?;
        }
        reg_set_sz(
            r"Software\RegisteredApplications",
            Some("ZeroView"),
            r"Software\ZeroView\Capabilities",
        )?;

        manifest.push_str("associate_md=1\n");
        notify_shell_assoc_changed();
    }

    // 资源管理器右键菜单：对文件夹/文件夹空白处/驱动器单右键可直接用 ZeroView 打开
    if opts.context_menu {
        let label = Strings::detect().context_menu_label();
        let icon = format!("\"{}\",0", exe_path.display());
        let exe = exe_path.display();

        for (key, arg) in [
            (r"Software\Classes\Directory\shell\ZeroView", "%1"),
            (r"Software\Classes\Directory\Background\shell\ZeroView", "%V"),
            (r"Software\Classes\Drive\shell\ZeroView", "%1"),
        ] {
            reg_set_sz(key, None, label)?;
            reg_set_sz(key, Some("Icon"), &icon)?;
            reg_set_sz(
                &format!(r"{key}\command"),
                None,
                &format!("\"{exe}\" \"{arg}\""),
            )?;
        }

        manifest.push_str("context_menu=1\n");
        notify_shell_assoc_changed();
    }

    // Optional User PATH update
    if opts.add_to_path {
        let dir_str = opts.install_dir.display().to_string();
        let current = reg_query_sz("Environment", Some("Path")).unwrap_or_default();
        let already = current
            .split(';')
            .any(|p| p.trim().eq_ignore_ascii_case(&dir_str));
        if !already {
            let updated = if current.trim().is_empty() {
                dir_str.clone()
            } else {
                format!("{};{}", current.trim_end_matches(';'), dir_str)
            };
            reg_set_expand_sz("Environment", Some("Path"), &updated)?;
            broadcast_env_changed();
        }
        manifest.push_str("added_to_path=1\n");
    }

    let _ = fs::write(opts.install_dir.join("install-manifest.txt"), manifest);
    on_progress(100);
    Ok(exe_path)
}

fn perform_uninstall(silent: bool) -> Result<(), String> {
    let strings = Strings::detect();
    let exe_path = env::current_exe().map_err(|e| format!("current_exe failed: {e}"))?;
    let install_dir = exe_path
        .parent()
        .map(Path::to_path_buf)
        .unwrap_or_else(default_install_dir);

    if !silent {
        let ans = msg_box(
            null_mut(),
            strings.uninstall_title(),
            &strings.uninstall_confirm(&install_dir),
            MB_YESNO | MB_ICONQUESTION,
        );
        if ans != IDYES {
            return Ok(());
        }
    }

    let manifest_path = install_dir.join("install-manifest.txt");
    let manifest_raw = fs::read_to_string(&manifest_path).unwrap_or_default();
    for line in manifest_raw.lines() {
        if let Some(lnk) = line.strip_prefix("desktop_lnk=") {
            let _ = fs::remove_file(lnk.trim());
        } else if let Some(sm) = line.strip_prefix("start_menu=") {
            let _ = fs::remove_dir_all(sm.trim());
        }
    }
    if let Some(desk) = desktop_dir() {
        let _ = fs::remove_file(desk.join("ZeroView.lnk"));
    }
    if let Some(sm) = start_menu_dir() {
        let _ = fs::remove_dir_all(sm);
    }

    // Remove registry entries
    reg_delete_tree(r"Software\Microsoft\Windows\CurrentVersion\Uninstall\ZeroView");
    reg_delete_tree(r"Software\Classes\ZeroView.MarkdownFile");
    reg_delete_tree(r"Software\ZeroView");
    reg_delete_value(r"Software\RegisteredApplications", "ZeroView");
    for ext in [".md", ".markdown", ".mkd", ".mdown"] {
        reg_delete_value(
            &format!(r"Software\Classes\{ext}\OpenWithProgids"),
            "ZeroView.MarkdownFile",
        );
    }
    for key in [
        r"Software\Classes\Directory\shell\ZeroView",
        r"Software\Classes\Directory\Background\shell\ZeroView",
        r"Software\Classes\Drive\shell\ZeroView",
    ] {
        reg_delete_tree(key);
    }
    notify_shell_assoc_changed();

    // Remove from User PATH if present
    let dir_str = install_dir.display().to_string();
    if let Some(current) = reg_query_sz("Environment", Some("Path")) {
        let filtered: Vec<&str> = current
            .split(';')
            .map(str::trim)
            .filter(|p| !p.is_empty() && !p.eq_ignore_ascii_case(&dir_str))
            .collect();
        let updated = filtered.join(";");
        if updated != current {
            let _ = reg_set_expand_sz("Environment", Some("Path"), &updated);
            broadcast_env_changed();
        }
    }

    // Remove installed files (except currently running uninstall.exe)
    let _ = fs::remove_file(install_dir.join("zeroview.exe"));
    let _ = fs::remove_file(install_dir.join("README.md"));
    let _ = fs::remove_file(install_dir.join("ARCHITECTURE.md"));
    let _ = fs::remove_file(install_dir.join("install-meta.txt"));
    let _ = fs::remove_file(&manifest_path);
    let _ = fs::remove_dir_all(install_dir.join("assets"));

    // Schedule self-cleanup of uninstall.exe and directory after exit
    let cmd_line = format!(
        "ping 127.0.0.1 -n 2 >nul & del /f /q \"{}\" & rmdir \"{}\"",
        exe_path.display(),
        install_dir.display()
    );
    let _ = std::process::Command::new("cmd.exe")
        .args(["/C", &cmd_line])
        .spawn();

    if !silent {
        msg_box(
            null_mut(),
            strings.uninstall_title(),
            strings.uninstall_done(),
            MB_OK | MB_ICONINFORMATION,
        );
    }
    Ok(())
}

unsafe extern "system" fn wnd_proc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    let ui = unsafe { G_UI.as_mut() };
    match msg {
        WM_CTLCOLORSTATIC => {
            let hdc = wparam as HDC;
            unsafe {
                SetBkMode(hdc, 1);
                return GetSysColorBrush(15) as LRESULT;
            }
        }
        WM_COMMAND => {
            let id = wparam & 0xFFFF;
            if let Some(ui) = ui {
                match id {
                    IDC_BROWSE_BTN => {
                        if let Some(chosen) = browse_folder(hwnd, ui.strings.browse_title()) {
                            let mut p = PathBuf::from(chosen);
                            if p.file_name().and_then(|n| n.to_str()).map(|s| s.eq_ignore_ascii_case("ZeroView")) != Some(true) {
                                p = p.join("ZeroView");
                            }
                            set_window_text(ui.edit_path, &p.display().to_string());
                        }
                        return 0;
                    }
                    IDC_CANCEL_BTN => {
                        if !ui.installing {
                            unsafe { DestroyWindow(hwnd) };
                        }
                        return 0;
                    }
                    IDC_INSTALL_BTN => {
                        if ui.finished {
                            let launch = unsafe {
                                SendMessageW(ui.chk_launch, BM_GETCHECK, 0, 0) as usize == BST_CHECKED
                            };
                            if launch {
                                if let Some(exe) = &ui.installed_exe {
                                    launch_exe(exe);
                                }
                            }
                            unsafe { DestroyWindow(hwnd) };
                            return 0;
                        }
                        if ui.installing {
                            return 0;
                        }

                        let raw_dir = get_window_text(ui.edit_path);
                        let install_dir = if raw_dir.trim().is_empty() {
                            default_install_dir()
                        } else {
                            PathBuf::from(raw_dir.trim())
                        };

                        let opts = unsafe {
                            InstallOptions {
                                install_dir,
                                desktop_shortcut: SendMessageW(ui.chk_desktop, BM_GETCHECK, 0, 0) as usize == BST_CHECKED,
                                start_menu: SendMessageW(ui.chk_startmenu, BM_GETCHECK, 0, 0) as usize == BST_CHECKED,
                                associate_md: SendMessageW(ui.chk_assoc, BM_GETCHECK, 0, 0) as usize == BST_CHECKED,
                                add_to_path: SendMessageW(ui.chk_path, BM_GETCHECK, 0, 0) as usize == BST_CHECKED,
                                context_menu: SendMessageW(ui.chk_context, BM_GETCHECK, 0, 0) as usize == BST_CHECKED,
                            }
                        };

                        ui.installing = true;
                        unsafe {
                            EnableWindow(ui.edit_path, 0);
                            EnableWindow(ui.btn_browse, 0);
                            EnableWindow(ui.chk_desktop, 0);
                            EnableWindow(ui.chk_startmenu, 0);
                            EnableWindow(ui.chk_assoc, 0);
                            EnableWindow(ui.chk_path, 0);
                            EnableWindow(ui.chk_context, 0);
                            EnableWindow(ui.btn_install, 0);
                            EnableWindow(ui.btn_cancel, 0);
                        }
                        set_window_text(ui.lbl_status, ui.strings.installing());

                        let payload = Arc::clone(&ui.payload);
                        let last_err = Arc::clone(&ui.last_error);
                        let hwnd_val = hwnd as usize;
                        thread::spawn(move || {
                            let target_hwnd = hwnd_val as HWND;
                            let res = perform_install(&payload, &opts, |pct| unsafe {
                                PostMessageW(target_hwnd, WM_APP_PROGRESS, pct as usize, 0);
                            });
                            match res {
                                Ok(exe) => {
                                    let boxed = Box::into_raw(Box::new(exe)) as LPARAM;
                                    unsafe { PostMessageW(target_hwnd, WM_APP_DONE, 0, boxed) };
                                }
                                Err(err) => {
                                    if let Ok(mut guard) = last_err.lock() {
                                        *guard = Some(err);
                                    }
                                    unsafe { PostMessageW(target_hwnd, WM_APP_ERROR, 0, 0) };
                                }
                            }
                        });
                        return 0;
                    }
                    _ => {}
                }
            }
        }
        WM_APP_PROGRESS => {
            if let Some(ui) = ui {
                unsafe { SendMessageW(ui.progress, PBM_SETPOS, wparam, 0) };
            }
            return 0;
        }
        WM_APP_DONE => {
            if let Some(ui) = ui {
                ui.installing = false;
                ui.finished = true;
                let exe = unsafe { *Box::from_raw(lparam as *mut PathBuf) };
                ui.installed_exe = Some(exe);
                unsafe {
                    SendMessageW(ui.progress, PBM_SETPOS, 100, 0);
                    ShowWindow(ui.btn_cancel, SW_HIDE);
                    ShowWindow(ui.chk_launch, SW_SHOW);
                    SendMessageW(ui.chk_launch, BM_SETCHECK, BST_CHECKED, 0);
                    EnableWindow(ui.btn_install, 1);
                }
                set_window_text(ui.lbl_status, ui.strings.done_status());
                set_window_text(ui.btn_install, ui.strings.finish_btn());
            }
            return 0;
        }
        WM_APP_ERROR => {
            if let Some(ui) = ui {
                ui.installing = false;
                let err_msg = ui
                    .last_error
                    .lock()
                    .ok()
                    .and_then(|mut g| g.take())
                    .unwrap_or_else(|| "Unknown installation error".to_string());
                unsafe {
                    EnableWindow(ui.edit_path, 1);
                    EnableWindow(ui.btn_browse, 1);
                    EnableWindow(ui.chk_desktop, 1);
                    EnableWindow(ui.chk_startmenu, 1);
                    EnableWindow(ui.chk_assoc, 1);
                    EnableWindow(ui.chk_path, 1);
                    EnableWindow(ui.chk_context, 1);
                    EnableWindow(ui.btn_install, 1);
                    EnableWindow(ui.btn_cancel, 1);
                    SendMessageW(ui.progress, PBM_SETPOS, 0, 0);
                }
                set_window_text(ui.lbl_status, &err_msg);
                msg_box(hwnd, ui.strings.err_title(), &err_msg, MB_OK | MB_ICONERROR);
            }
            return 0;
        }
        WM_CLOSE => {
            if let Some(ui) = ui {
                if ui.installing {
                    return 0;
                }
            }
            unsafe { DestroyWindow(hwnd) };
            return 0;
        }
        WM_DESTROY => {
            unsafe { PostQuitMessage(0) };
            return 0;
        }
        _ => {}
    }
    unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) }
}

fn run_gui_installer(payload: PayloadInfo) -> Result<(), String> {
    let strings = Strings::detect();
    let dpi = get_dpi();
    let s = |v: i32| -> i32 { (v * dpi + 48) / 96 };

    unsafe {
        let icc = INITCOMMONCONTROLSEX {
            dwSize: std::mem::size_of::<INITCOMMONCONTROLSEX>() as u32,
            dwICC: 0x0000_0020 | 0x0000_4000, // ICC_PROGRESS_CLASS | ICC_STANDARD_CLASSES
        };
        InitCommonControlsEx(&icc);
    }

    let hinstance = unsafe { GetModuleHandleW(null()) };
    let class_name = to_wide("ZeroViewSetupWindow");
    let app_icon = unsafe { LoadIconW(hinstance, 1usize as *const u16) };
    let cursor = unsafe { LoadCursorW(null_mut(), 32512usize as *const u16) }; // IDC_ARROW

    let wc = WNDCLASSEXW {
        cbSize: std::mem::size_of::<WNDCLASSEXW>() as u32,
        style: 0,
        lpfnWndProc: Some(wnd_proc),
        cbClsExtra: 0,
        cbWndExtra: 0,
        hInstance: hinstance,
        hIcon: app_icon,
        hCursor: cursor,
        hbrBackground: unsafe { GetSysColorBrush(15) },
        lpszMenuName: null(),
        lpszClassName: class_name.as_ptr(),
        hIconSm: app_icon,
    };
    if unsafe { RegisterClassExW(&wc) } == 0 {
        return Err("RegisterClassExW failed".into());
    }

    let win_w = s(520);
    let win_h = s(432);
    let screen_w = unsafe { GetSystemMetrics(0) };
    let screen_h = unsafe { GetSystemMetrics(1) };
    let pos_x = (screen_w - win_w) / 2;
    let pos_y = (screen_h - win_h) / 2;

    let title_w = to_wide(&strings.title(&payload.version));
    let style = WS_OVERLAPPED | WS_CAPTION | WS_SYSMENU | WS_MINIMIZEBOX | WS_VISIBLE;
    let hwnd = unsafe {
        CreateWindowExW(
            0,
            class_name.as_ptr(),
            title_w.as_ptr(),
            style,
            pos_x,
            pos_y,
            win_w,
            win_h,
            null_mut(),
            null_mut(),
            hinstance,
            null_mut(),
        )
    };
    if hwnd.is_null() {
        return Err("CreateWindowExW failed".into());
    }

    let font_face = to_wide("Segoe UI");
    let font_normal = unsafe {
        CreateFontW(
            -s(13), 0, 0, 0, 400, 0, 0, 0, 1, 0, 0, 5, 0, font_face.as_ptr(),
        )
    };
    let font_bold = unsafe {
        CreateFontW(
            -s(17), 0, 0, 0, 600, 0, 0, 0, 1, 0, 0, 5, 0, font_face.as_ptr(),
        )
    };

    let make_ctrl = |cls: &str, text: &str, ex: u32, st: u32, x: i32, y: i32, w: i32, h: i32, id: usize, font: HFONT| -> HWND {
        let wc_cls = to_wide(cls);
        let wc_txt = to_wide(text);
        let c = unsafe {
            CreateWindowExW(
                ex,
                wc_cls.as_ptr(),
                wc_txt.as_ptr(),
                WS_CHILD | WS_VISIBLE | st,
                s(x),
                s(y),
                s(w),
                s(h),
                hwnd,
                id as HMENU,
                hinstance,
                null_mut(),
            )
        };
        if !font.is_null() {
            unsafe { SendMessageW(c, WM_SETFONT, font as WPARAM, 1) };
        }
        c
    };

    // Icon badge + Header
    let icon_ctrl = make_ctrl("STATIC", "", 0, SS_ICON, 20, 16, 36, 36, 0, null_mut());
    if !app_icon.is_null() {
        unsafe { SendMessageW(icon_ctrl, 0x0170 /* STM_SETICON */, app_icon as WPARAM, 0) };
    }
    make_ctrl("STATIC", &strings.header(&payload.version), 0, SS_LEFT, 68, 22, 420, 26, 0, font_bold);
    make_ctrl("STATIC", "", 0, SS_ETCHEDHORZ, 20, 58, 464, 2, 0, font_normal);

    // Install folder row
    make_ctrl("STATIC", strings.dir_label(), 0, SS_LEFT, 20, 74, 460, 20, 0, font_normal);
    let default_dir = default_install_dir().display().to_string();
    let edit_path = make_ctrl(
        "EDIT",
        &default_dir,
        WS_EX_CLIENTEDGE,
        WS_TABSTOP | ES_AUTOHSCROLL,
        20,
        98,
        366,
        26,
        IDC_PATH_EDIT,
        font_normal,
    );
    let btn_browse = make_ctrl(
        "BUTTON",
        strings.browse(),
        0,
        WS_TABSTOP | BS_PUSHBUTTON,
        396,
        97,
        88,
        28,
        IDC_BROWSE_BTN,
        font_normal,
    );

    // Checkboxes
    let chk_desktop = make_ctrl(
        "BUTTON",
        strings.opt_desktop(),
        0,
        WS_TABSTOP | BS_AUTOCHECKBOX,
        22,
        140,
        460,
        24,
        IDC_CHK_DESKTOP,
        font_normal,
    );
    let chk_startmenu = make_ctrl(
        "BUTTON",
        strings.opt_startmenu(),
        0,
        WS_TABSTOP | BS_AUTOCHECKBOX,
        22,
        168,
        460,
        24,
        IDC_CHK_STARTMENU,
        font_normal,
    );
    let chk_assoc = make_ctrl(
        "BUTTON",
        strings.opt_assoc(),
        0,
        WS_TABSTOP | BS_AUTOCHECKBOX,
        22,
        196,
        460,
        24,
        IDC_CHK_ASSOC,
        font_normal,
    );
    let chk_context = make_ctrl(
        "BUTTON",
        strings.opt_context(),
        0,
        WS_TABSTOP | BS_AUTOCHECKBOX,
        22,
        224,
        460,
        24,
        IDC_CHK_CONTEXT,
        font_normal,
    );
    let chk_path = make_ctrl(
        "BUTTON",
        strings.opt_path(),
        0,
        WS_TABSTOP | BS_AUTOCHECKBOX,
        22,
        252,
        460,
        24,
        IDC_CHK_PATH,
        font_normal,
    );

    unsafe {
        SendMessageW(chk_desktop, BM_SETCHECK, BST_CHECKED, 0);
        SendMessageW(chk_startmenu, BM_SETCHECK, BST_CHECKED, 0);
        SendMessageW(chk_assoc, BM_SETCHECK, BST_CHECKED, 0);
        SendMessageW(chk_context, BM_SETCHECK, BST_CHECKED, 0);
        SendMessageW(chk_path, BM_SETCHECK, BST_UNCHECKED, 0);
    }

    // Status + Progress bar
    let lbl_status = make_ctrl("STATIC", strings.ready(), 0, SS_LEFT, 20, 288, 464, 20, IDC_STATUS_LBL, font_normal);
    let progress = make_ctrl(
        "msctls_progress32",
        "",
        0,
        0,
        20,
        312,
        464,
        18,
        IDC_PROGRESS,
        font_normal,
    );
    unsafe { SendMessageW(progress, PBM_SETRANGE32, 0, 100) };

    // Launch checkbox (hidden until completion)
    let chk_launch = make_ctrl(
        "BUTTON",
        strings.launch_chk(),
        0,
        WS_TABSTOP | BS_AUTOCHECKBOX,
        20,
        356,
        240,
        26,
        IDC_CHK_LAUNCH,
        font_normal,
    );
    unsafe { ShowWindow(chk_launch, SW_HIDE) };

    let btn_install = make_ctrl(
        "BUTTON",
        strings.install_btn(),
        0,
        WS_TABSTOP | BS_DEFPUSHBUTTON,
        286,
        354,
        96,
        30,
        IDC_INSTALL_BTN,
        font_normal,
    );
    let btn_cancel = make_ctrl(
        "BUTTON",
        strings.cancel_btn(),
        0,
        WS_TABSTOP | BS_PUSHBUTTON,
        390,
        354,
        94,
        30,
        IDC_CANCEL_BTN,
        font_normal,
    );

    let mut state = Box::new(UiState {
        strings,
        payload: Arc::new(payload),
        edit_path,
        btn_browse,
        chk_desktop,
        chk_startmenu,
        chk_assoc,
        chk_path,
        chk_context,
        progress,
        lbl_status,
        btn_install,
        btn_cancel,
        chk_launch,
        installed_exe: None,
        finished: false,
        installing: false,
        last_error: Arc::new(Mutex::new(None)),
    });
    unsafe {
        G_UI = &mut *state;
        ShowWindow(hwnd, SW_SHOW);
        UpdateWindow(hwnd);
    }

    let mut msg: MSG = unsafe { std::mem::zeroed() };
    while unsafe { GetMessageW(&mut msg, null_mut(), 0, 0) } > 0 {
        unsafe {
            TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }
    }

    unsafe {
        G_UI = null_mut();
        if !font_normal.is_null() {
            DeleteObject(font_normal);
        }
        if !font_bold.is_null() {
            DeleteObject(font_bold);
        }
    }
    Ok(())
}

fn main() {
    unsafe {
        let _ = CoInitializeEx(null_mut(), 2); // COINIT_APARTMENTTHREADED
    }

    let args: Vec<String> = env::args().skip(1).collect();
    let silent = args.iter().any(|a| a.eq_ignore_ascii_case("/S") || a.eq_ignore_ascii_case("--silent"));
    let uninstall_flag = args.iter().any(|a| a.eq_ignore_ascii_case("--uninstall"));

    let mut custom_dir: Option<PathBuf> = None;
    let mut desktop = true;
    let mut start_menu = true;
    let mut assoc = true;
    let mut add_path = false;
    let mut context_menu = true;
    for a in &args {
        if let Some(d) = a.strip_prefix("/D=").or_else(|| a.strip_prefix("--dir=")) {
            custom_dir = Some(PathBuf::from(d));
        } else if a.eq_ignore_ascii_case("--no-desktop") {
            desktop = false;
        } else if a.eq_ignore_ascii_case("--no-startmenu") {
            start_menu = false;
        } else if a.eq_ignore_ascii_case("--no-assoc") {
            assoc = false;
        } else if a.eq_ignore_ascii_case("--add-path") {
            add_path = true;
        } else if a.eq_ignore_ascii_case("--no-context-menu") {
            context_menu = false;
        } else if a.eq_ignore_ascii_case("--context-menu") {
            context_menu = true;
        }
    }

    let result = match load_embedded_payload() {
        Ok(Some(payload)) if !uninstall_flag => {
            if silent {
                let opts = InstallOptions {
                    install_dir: custom_dir.unwrap_or_else(default_install_dir),
                    desktop_shortcut: desktop,
                    start_menu,
                    associate_md: assoc,
                    add_to_path: add_path,
                    context_menu,
                };
                perform_install(&payload, &opts, |_| {}).map(|_| ())
            } else {
                run_gui_installer(payload)
            }
        }
        Ok(_) => perform_uninstall(silent),
        Err(e) => Err(e),
    };

    unsafe { CoUninitialize() };

    if let Err(err) = result {
        if !silent {
            let strings = Strings::detect();
            msg_box(null_mut(), strings.err_title(), &err, MB_OK | MB_ICONERROR);
        }
        std::process::exit(1);
    }
}
