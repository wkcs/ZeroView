//! 大文件性能基准（默认忽略，手动运行）：
//! `cargo test -p zeroview-core --release --test perf_probe -- --ignored --nocapture`
//! 通过环境变量 `ZEROVIEW_PERF_FILE` 指定要测量的 Markdown 文件。

use std::time::Instant;
use zeroview_core::Document;
use zeroview_core::instant_render::{LineProjectionOpts, ProjectedLine};

fn load(path: &str) -> String {
    let bytes = std::fs::read(path).expect("read file");
    String::from_utf8_lossy(&bytes).replace("\r\n", "\n")
}

#[test]
#[ignore]
fn perf_probe() {
    let Ok(path) = std::env::var("ZEROVIEW_PERF_FILE") else {
        eprintln!("skip: ZEROVIEW_PERF_FILE not set");
        return;
    };
    let text = load(&path);
    eprintln!("file: {} bytes", text.len());

    let t = Instant::now();
    let mut doc = Document::new(1, &text, None);
    eprintln!(
        "Document::new        : {:>8.2} ms",
        t.elapsed().as_secs_f64() * 1e3
    );
    eprintln!("blocks               : {}", doc.blocks.len());

    let t = Instant::now();
    doc.reparse();
    eprintln!(
        "reparse (full)       : {:>8.2} ms",
        t.elapsed().as_secs_f64() * 1e3
    );

    let t = Instant::now();
    let _ = doc.buffer.text();
    eprintln!(
        "buffer.text()        : {:>8.2} ms",
        t.elapsed().as_secs_f64() * 1e3
    );

    let t = Instant::now();
    let _ = zeroview_core::markdown::parse_blocks(&doc.buffer);
    eprintln!(
        "parse_blocks         : {:>8.2} ms",
        t.elapsed().as_secs_f64() * 1e3
    );

    let t = Instant::now();
    let _ = zeroview_core::stats::compute_stats(&text);
    eprintln!(
        "compute_stats        : {:>8.2} ms",
        t.elapsed().as_secs_f64() * 1e3
    );

    let t = Instant::now();
    let mut n = 0usize;
    for line in 0..doc.buffer.len_lines() {
        n += doc.buffer.line_text(line).len();
    }
    eprintln!(
        "line_text x{}      : {:>8.2} ms ({n} bytes)",
        doc.buffer.len_lines(),
        t.elapsed().as_secs_f64() * 1e3
    );

    let t = Instant::now();
    let mut m = 0usize;
    for line in 0..doc.buffer.len_lines() {
        let (range, text) = doc.buffer.line_info(line);
        m += range.len() + text.len();
    }
    eprintln!(
        "line_info x{}      : {:>8.2} ms ({m})",
        doc.buffer.len_lines(),
        t.elapsed().as_secs_f64() * 1e3
    );

    let t = Instant::now();
    let mut c = 0usize;
    for line in 0..doc.buffer.len_lines() {
        let (_, text) = doc.buffer.line_info(line);
        let trimmed = text.trim();
        if trimmed.starts_with('<') {
            c += 1;
        }
        if trimmed.starts_with("```") || trimmed.starts_with("~~~") {
            c += 1;
        }
        if trimmed.starts_with("#") || trimmed.starts_with('>') || trimmed.starts_with('-') {
            c += 1;
        }
    }
    eprintln!(
        "line prefix scan     : {:>8.2} ms ({c})",
        t.elapsed().as_secs_f64() * 1e3
    );

    // 单个"投影"（即时渲染的语法显隐）成本，按全文档行数外推每帧渲染开销
    let t = Instant::now();
    let mut runs = 0usize;
    let opts = LineProjectionOpts {
        reveal_prefix_on_cursor: true,
        reveal_inline_on_cursor: true,
        ..Default::default()
    };
    for line in 0..doc.buffer.len_lines() {
        let line_text = doc.buffer.line_text(line);
        let start = doc.buffer.line_byte_range(line).start;
        let p = ProjectedLine::project_with_options(&line_text, start, &doc.selection, opts);
        runs += p.runs.len();
    }
    let el = t.elapsed().as_secs_f64() * 1e3;
    eprintln!("project_live all     : {:>8.2} ms ({} runs)", el, runs);

    // 模拟一次按键：插入一个字符后重解析
    doc.set_cursor(doc.buffer.len_bytes() / 2, false);
    let t = Instant::now();
    doc.insert_text("x");
    eprintln!(
        "insert 1 char        : {:>8.2} ms",
        t.elapsed().as_secs_f64() * 1e3
    );

    // 连续按键：增量重解析路径的平均成本
    for round in ["cold", "warm"] {
        let t = Instant::now();
        for _ in 0..40 {
            doc.insert_text("x");
        }
        let avg = t.elapsed().as_secs_f64() * 1e3 / 40.0;
        eprintln!("insert x40 ({round})   : {avg:>8.2} ms/keystroke");
        std::thread::sleep(std::time::Duration::from_millis(200));
    }

    // 最长行单独测量
    let mut longest = (0usize, 0usize);
    for line in 0..doc.buffer.len_lines() {
        let range = doc.buffer.line_byte_range(line);
        if range.len() > longest.0 {
            longest = (range.len(), line);
        }
    }
    eprintln!(
        "longest line         : {} bytes @ line {}",
        longest.0, longest.1
    );
}
