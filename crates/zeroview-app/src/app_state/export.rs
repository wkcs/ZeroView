//! 轻量化文档导出链路与多格式导出载荷快照。

use super::ZeroViewApp;
use crate::actions::{ExportHtml, ExportPdf};
use crate::io_pool::run_blocking_io;
use gpui::{Context, Window};
use zeroview_core::{Document, Rope};
use zeroview_export::{
    PandocFormat, export_html_file, export_pdf_file, export_with_pandoc, pandoc_available,
};

/// 统一文档导出目标类型。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ExportKind {
    Html,
    Pdf,
    Pandoc(PandocFormat),
}

/// 按导出目标裁剪的后台导出载荷快照，避免 HTML / Pandoc 导出时对整份 `Document` 做主线程深拷贝。
enum ExportPayload {
    Html { rope: Rope, title: String },
    Pdf(Box<Document>),
    Pandoc { fmt: PandocFormat, rope: Rope },
}

impl ExportPayload {
    /// 根据导出类型构建最小化的线程安全快照。
    fn from_document(doc: &Document, kind: ExportKind) -> Self {
        match kind {
            ExportKind::Html => Self::Html {
                rope: doc.buffer.rope_snapshot(),
                title: doc.title(),
            },
            ExportKind::Pandoc(fmt) => Self::Pandoc {
                fmt,
                rope: doc.buffer.rope_snapshot(),
            },
            ExportKind::Pdf => Self::Pdf(Box::new(doc.clone())),
        }
    }
}

impl ZeroViewApp {
    /// 打开系统保存对话框并在后台阻塞 I/O 池执行对应格式的导出任务。
    fn run_export_dialog(&mut self, kind: ExportKind, window: &mut Window, cx: &mut Context<Self>) {
        if !self.allow_action_closing_non_confirm_modal(cx) {
            return;
        }
        let Some(ed) = self.active_editor() else {
            return;
        };
        let (payload, dir, stem) = {
            let doc = &ed.read(cx).doc;
            let payload = ExportPayload::from_document(doc, kind);
            let dir = self.doc_parent_or_workspace_dir(doc);
            let stem = doc.title().trim_end_matches(".md").to_string();
            (payload, dir, stem)
        };
        let theme = self.export_theme();
        let (title, filter_name, filter_exts, suggested) = match kind {
            ExportKind::Html => (
                "Export HTML",
                "HTML Document",
                vec!["html", "htm"],
                format!("{stem}.html"),
            ),
            ExportKind::Pdf => (
                "Export PDF",
                "PDF Document",
                vec!["pdf"],
                format!("{stem}.pdf"),
            ),
            ExportKind::Pandoc(fmt) => {
                let ext = fmt.extension();
                (
                    "Export via Pandoc",
                    "Document",
                    vec![ext],
                    format!("{stem}.{ext}"),
                )
            }
        };
        let weak = cx.entity().downgrade();
        window
            .spawn(cx, async move |cx| {
                let mut dialog = rfd::AsyncFileDialog::new()
                    .set_title(title)
                    .set_file_name(&suggested)
                    .add_filter(filter_name, &filter_exts);
                if let Some(d) = dir {
                    dialog = dialog.set_directory(d);
                }
                let Some(file) = dialog.save_file().await else {
                    return;
                };
                let dest_bg = file.path().to_path_buf();
                let msg = run_blocking_io(move || match payload {
                    ExportPayload::Html { rope, title } => {
                        let md = rope.to_string();
                        match export_html_file(&dest_bg, &title, &md, &theme) {
                            Ok(()) => {
                                log::info!(target: "zeroview", "导出 HTML: {}", dest_bg.display());
                                format!("Exported HTML: {}", dest_bg.display())
                            }
                            Err(err) => {
                                log::warn!(
                                    target: "zeroview",
                                    "导出 HTML 失败: {}: {err}",
                                    dest_bg.display()
                                );
                                format!("Export error: {err}")
                            }
                        }
                    }
                    ExportPayload::Pdf(doc) => match export_pdf_file(&dest_bg, &doc, &theme) {
                        Ok(info) => {
                            log::info!(
                                target: "zeroview",
                                "导出 PDF: {} ({:?}, {} 字节)",
                                dest_bg.display(),
                                info.backend,
                                info.bytes_written
                            );
                            format!(
                                "Exported PDF ({:?}, {} bytes)",
                                info.backend, info.bytes_written
                            )
                        }
                        Err(err) => {
                            log::warn!(
                                target: "zeroview",
                                "导出 PDF 失败: {}: {err}",
                                dest_bg.display()
                            );
                            format!("PDF export failed: {err}")
                        }
                    },
                    ExportPayload::Pandoc { fmt, rope } => {
                        let md = rope.to_string();
                        let ext = fmt.extension();
                        let tmp_md = std::env::temp_dir()
                            .join(format!("zeroview_pandoc_{}.md", std::process::id()));
                        let res = std::fs::write(&tmp_md, md)
                            .map_err(|e| e.to_string())
                            .and_then(|_| export_with_pandoc(&tmp_md, &dest_bg, fmt));
                        let _ = std::fs::remove_file(&tmp_md);
                        match res {
                            Ok(()) => {
                                log::info!(
                                    target: "zeroview",
                                    "Pandoc 导出({ext}): {}",
                                    dest_bg.display()
                                );
                                format!("Exported {}", dest_bg.display())
                            }
                            Err(err) => {
                                log::warn!(
                                    target: "zeroview",
                                    "Pandoc 导出失败({ext}): {}: {err}",
                                    dest_bg.display()
                                );
                                format!("Pandoc error: {err}")
                            }
                        }
                    }
                })
                .await;
                let _ = cx.update(|_, cx| {
                    if let Some(entity) = weak.upgrade() {
                        entity.update(cx, |this, cx| this.notify_toast(msg, cx));
                    }
                });
            })
            .detach();
    }

    pub fn export_html_action(
        &mut self,
        _: &ExportHtml,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.run_export_dialog(ExportKind::Html, window, cx);
    }

    pub fn export_pdf_action(
        &mut self,
        _: &ExportPdf,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.run_export_dialog(ExportKind::Pdf, window, cx);
    }

    pub fn export_pandoc_format(
        &mut self,
        fmt: PandocFormat,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !self.allow_action_closing_non_confirm_modal(cx) {
            return;
        }
        if !pandoc_available() {
            log::warn!(target: "zeroview", "Pandoc 不可用，取消导出: {fmt:?}");
            self.notify_toast("Pandoc is not installed in PATH", cx);
            return;
        }
        self.run_export_dialog(ExportKind::Pandoc(fmt), window, cx);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use zeroview_core::Document;

    #[test]
    fn export_payload_snapshots_lightweight_rope_for_html_and_pandoc_and_full_doc_for_pdf() {
        let doc = Document::new(7, "# 标题\n\n正文内容\n", None).with_virtual_title("导出示例");

        match ExportPayload::from_document(&doc, ExportKind::Html) {
            ExportPayload::Html { rope, title } => {
                assert_eq!(title, "导出示例");
                assert_eq!(rope.to_string(), "# 标题\n\n正文内容\n");
            }
            _ => panic!("HTML 导出应生成轻量 Rope + 标题快照"),
        }

        match ExportPayload::from_document(&doc, ExportKind::Pandoc(PandocFormat::Docx)) {
            ExportPayload::Pandoc { fmt, rope } => {
                assert_eq!(fmt, PandocFormat::Docx);
                assert_eq!(rope.to_string(), "# 标题\n\n正文内容\n");
            }
            _ => panic!("Pandoc 导出应生成轻量 Rope 快照"),
        }

        match ExportPayload::from_document(&doc, ExportKind::Pdf) {
            ExportPayload::Pdf(cloned) => {
                assert_eq!(cloned.title(), "导出示例");
                assert_eq!(cloned.buffer.text(), "# 标题\n\n正文内容\n");
            }
            _ => panic!("PDF 导出应保留完整 Document 快照"),
        }
    }
}
