//! 增量重解析的差分测试：每一次编辑后，`Document::blocks` 必须与
//! `parse_blocks(&Document::buffer)` 的全量结果逐字段一致。
//!
//! `cargo test -p zeroview-core --test incremental_reparse -- --nocapture`
//! 设置 `ZEROVIEW_PERF_FILE` 时额外对大文件做同样的差分校验。

use zeroview_core::markdown::parse_blocks;
use zeroview_core::{CoalesceKind, Document};

struct Rng(u64);

impl Rng {
    fn next(&mut self) -> u64 {
        // xorshift64*
        let mut x = self.0;
        x ^= x >> 12;
        x ^= x << 25;
        x ^= x >> 27;
        self.0 = x;
        x.wrapping_mul(0x2545_F491_4F6C_DD1D)
    }

    fn below(&mut self, n: usize) -> usize {
        if n == 0 {
            0
        } else {
            (self.next() % n as u64) as usize
        }
    }
}

fn snap(text: &str, pos: usize) -> usize {
    let mut p = pos.min(text.len());
    while p < text.len() && !text.is_char_boundary(p) {
        p += 1;
    }
    p
}

fn assert_in_sync(doc: &Document, step: usize, op: &str) {
    let full = parse_blocks(&doc.buffer);
    if doc.blocks == full {
        return;
    }
    let dump: String = (0..doc.buffer.len_lines())
        .map(|i| format!("{:>3}|{}\n", i, doc.buffer.line_text(i)))
        .collect();
    let detail = doc
        .blocks
        .iter()
        .zip(full.iter())
        .position(|(a, b)| a != b)
        .map(|ix| {
            format!(
                "first diff at {ix}:\n  incremental: {:?}\n  full       : {:?}",
                doc.blocks[ix], full[ix]
            )
        })
        .unwrap_or_else(|| {
            format!(
                "length differs: incremental {} vs full {}",
                doc.blocks.len(),
                full.len()
            )
        });
    panic!("step {step} ({op}) out of sync\n{detail}\n--- buffer ---\n{dump}");
}

const SEED_DOC: &str = r#"---
title: ZeroView
---

# Heading one

Intro paragraph with **bold** and `code`.

- [ ] task one
- [x] task two
1. ordered one
2. ordered two

> quoted line

| A | B |
| --- | --- |
| 1 | 2 |
| 3 | 4 |

```rust
fn main() {
    println!("hi");
}
```

<div align="center">
  <h2>HTML block</h2>
</div>

$$
E = mc^2
$$

---

![alt](https://example.com/x.png)

## Heading two

Tail paragraph that is long enough to wrap when the viewport is narrow.
"#;

const SNIPPETS: &[&str] = &[
    "a",
    "中",
    " ",
    "@@NL@@",
    "`",
    "|",
    "#",
    "-",
    "$",
    "@@NL@@```rust@@NL@@",
    "@@NL@@```@@NL@@",
    "@@NL@@| x | y |@@NL@@| --- | --- |@@NL@@| p | q |@@NL@@",
    "@@NL@@---@@NL@@",
    "@@NL@@<div>@@NL@@",
    "</div>@@NL@@",
    "@@NL@@@@NL@@@@NL@@",
    "~~~@@NL@@",
    "@@NL@@- [ ] new task@@NL@@",
    "@@NL@@> quote@@NL@@",
    "\t",
];

fn snippet(rng: &mut Rng) -> String {
    SNIPPETS[rng.below(SNIPPETS.len())].replace("@@NL@@", "\n")
}

#[test]
fn incremental_reparse_matches_full_parse_under_random_edits() {
    for seed in [
        0x9E37_79B9_7F4A_7C15u64,
        0xDEAD_BEEF_1234_5678,
        0x0BAD_C0DE_0BAD_C0DE,
        0x5EED_0000_0000_0001,
    ] {
        let mut doc = Document::new(1, SEED_DOC, None);
        let mut rng = Rng(seed);
        for step in 0..800 {
            let text = doc.buffer.text();
            let len = text.len();
            let (range, insert, op) = match rng.next() % 10 {
                0..=5 => {
                    let pos = snap(&text, rng.below(len + 1));
                    let s = snippet(&mut rng);
                    (pos..pos, s.clone(), format!("insert {s:?} at {pos}"))
                }
                6..=7 => {
                    let a = snap(&text, rng.below(len + 1));
                    let b = snap(&text, rng.below(len + 1));
                    let (start, end) = if a <= b { (a, b) } else { (b, a) };
                    (start..end, String::new(), format!("delete {start}..{end}"))
                }
                _ => {
                    let a = snap(&text, rng.below(len + 1));
                    let b = snap(&text, rng.below(len + 1));
                    let (start, end) = if a <= b { (a, b) } else { (b, a) };
                    let s = snippet(&mut rng);
                    (
                        start..end,
                        s.clone(),
                        format!("replace {start}..{end} with {s:?}"),
                    )
                }
            };
            doc.replace_range(range, &insert, CoalesceKind::None);
            assert_in_sync(&doc, step, &op);
        }
    }
}

#[test]
fn incremental_reparse_handles_edits_at_every_line_start() {
    let mut doc = Document::new(1, SEED_DOC, None);
    // 逐行在行首插入再删除，覆盖所有块边界的合并/拆分
    for line in 0..doc.buffer.len_lines() {
        let start = doc.buffer.line_byte_range(line).start;
        doc.replace_range(start..start, "# ", CoalesceKind::None);
        assert_in_sync(&doc, line, "insert heading marker");
        doc.replace_range(start..(start + 2), "", CoalesceKind::None);
        assert_in_sync(&doc, line, "remove heading marker");
    }
}

#[test]
#[ignore]
fn incremental_reparse_matches_full_parse_on_large_file() {
    let Ok(path) = std::env::var("ZEROVIEW_PERF_FILE") else {
        eprintln!("skip: ZEROVIEW_PERF_FILE not set");
        return;
    };
    let bytes = std::fs::read(&path).expect("read file");
    let text = String::from_utf8_lossy(&bytes).replace("\r\n", "\n");
    let mut doc = Document::new(1, &text, None);
    let mut rng = Rng(0x1234_5678_9ABC_DEF0);
    for step in 0..80 {
        let len = doc.buffer.len_bytes();
        let pos = snap(&doc.buffer.text(), rng.below(len + 1));
        let s = snippet(&mut rng);
        doc.replace_range(pos..pos, &s, CoalesceKind::None);
        assert_in_sync(&doc, step, &format!("insert {s:?} at {pos}"));
    }
}
