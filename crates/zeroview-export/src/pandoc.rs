use std::path::Path;
use std::process::Command;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PandocFormat {
    Docx,
    Latex,
    Epub,
    Rtf,
}

impl PandocFormat {
    pub fn extension(self) -> &'static str {
        match self {
            PandocFormat::Docx => "docx",
            PandocFormat::Latex => "tex",
            PandocFormat::Epub => "epub",
            PandocFormat::Rtf => "rtf",
        }
    }

    pub fn pandoc_target(self) -> &'static str {
        match self {
            PandocFormat::Docx => "docx",
            PandocFormat::Latex => "latex",
            PandocFormat::Epub => "epub",
            PandocFormat::Rtf => "rtf",
        }
    }
}

pub fn pandoc_available() -> bool {
    Command::new("pandoc")
        .arg("--version")
        .output()
        .is_ok_and(|o| o.status.success())
}

pub fn export_with_pandoc(
    source_markdown_path: &Path,
    output_path: &Path,
    format: PandocFormat,
) -> Result<(), String> {
    let out = Command::new("pandoc")
        .arg(source_markdown_path)
        .arg("-f")
        .arg("gfm")
        .arg("-t")
        .arg(format.pandoc_target())
        .arg("-s")
        .arg("-o")
        .arg(output_path)
        .output()
        .map_err(|e| format!("failed to launch pandoc: {e}"))?;

    if out.status.success() {
        Ok(())
    } else {
        Err(String::from_utf8_lossy(&out.stderr).trim().to_string())
    }
}
