# ZeroView

A lightweight, fast, ultra-low-memory Markdown editor and reader written in **pure Rust + GPUI** (Zed's GPU-accelerated UI framework), designed as a cross-platform (Windows / macOS / Linux) replacement for Typora.

## Highlights

- **Instant Rendering (Live Preview)**: Single-surface Markdown editing where syntax markers (`**`, `*`, `#`, `` ` ``, `[text](url)`) collapse cleanly when inactive and reveal smoothly in-place when your cursor enters them.
- **Source Code Mode (`Ctrl+/`)**: Instant zero-copy toggle between Live Preview and full syntax-highlighted Markdown source.
- **Typora-Inspired Workspace**:
  - Collapsible Sidebar (`Ctrl+Shift+L`) with **Files Explorer** and real-time **Outline (`H1`–`H6`)**
  - **Focus Mode (`F8`)** and **Typewriter Mode (`F9`)**
  - Built-in classic themes: **GitHub**, **Vue**, **Newsprint**, **Night**, **Gothic** (plus custom `.toml` themes)
  - Real-time **Word / CJK Character / Reading Time** counter
  - **Find & Replace (`Ctrl+F` / `Ctrl+H`)** with Regex, Case-Sensitive, and Whole-Word support
  - **GFM Tables** visual editing + auto-formatting, **Interactive Task Checkboxes**, **Syntax-Highlighted Code Blocks** (`syntect`), and **Inline Images**
  - Clipboard / Drag-Drop Image Paste saving directly to `./assets/`
  - Export to self-contained **HTML**, native **PDF**, and **DOCX / LaTeX / EPUB** (via Pandoc when installed)

## Building & Running

```bash
# Run tests across headless core crates
cargo test -p zeroview-core -p zeroview-theme -p zeroview-workspace -p zeroview-export

# Run the GPUI desktop application
cargo run -p zeroview-app
```

> **Windows Release Build Note**: GPUI release builds compile Direct3D HLSL shaders using `fxc.exe` from the Windows SDK. If `fxc.exe` is not on your `PATH`, set `GPUI_FXC_PATH="C:\Program Files (x86)\Windows Kits\10\bin\<version>\x64\fxc.exe"` (or `D:\Windows Kits\...`).

> **Linux System Dependencies**: Requires `libxkbcommon-dev`, `libwayland-dev`, `libvulkan-dev`, `libfontconfig1-dev`, `libfreetype-dev`, and XCB dev headers (see `.github/workflows/ci.yml`).
