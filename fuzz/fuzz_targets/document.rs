#![no_main]

use libfuzzer_sys::fuzz_target;
use zeroview_core::*;

const MAX_FUZZ_INPUT: usize = 256 * 1024;

/// 与 `Document::replace_range` 一致的 CRLF 规范化模型。
fn normalized_insert(raw: &str) -> String {
    if raw.contains('\r') {
        raw.replace("\r\n", "\n")
    } else {
        raw.to_string()
    }
}

fuzz_target!(|data: &[u8]| {
    let data = &data[..data.len().min(MAX_FUZZ_INPUT)];
    let text = String::from_utf8_lossy(data);
    let mut doc = Document::new(1, &text, None);
    let mut expected = text.into_owned();

    // 每 4 字节派生一轮编辑：位置与插入内容均来自 fuzz 输入，保持完全可复现。
    let chunks: Vec<&[u8]> = data.chunks(4).take(16).collect();
    for (ix, chunk) in chunks.iter().enumerate() {
        let len = expected.len();
        let a_raw = usize::from(chunk.first().copied().unwrap_or(0)) * 257 + ix * 13;
        let b_raw = usize::from(chunk.get(1).copied().unwrap_or(0)) * 257 + ix * 7;
        let (start_raw, end_raw) = if len == 0 {
            (0, 0)
        } else {
            let a = a_raw % (len + 1);
            let b = b_raw % (len + 1);
            if a <= b { (a, b) } else { (b, a) }
        };
        let start = clamp_char_boundary(&expected, start_raw);
        let end = clamp_char_boundary(&expected, end_raw).max(start);

        let raw_insert = match chunk.get(2).copied().unwrap_or(0) % 4 {
            0 => String::new(),
            1 => format!("# h{}\n- [ ] item", chunk.get(3).copied().unwrap_or(0)),
            2 => "a\r\nb\r\n**bold**".to_string(),
            _ => format!(
                "| a | b |\n| --- | --- |\n| {} | `{}` |",
                chunk.get(3).copied().unwrap_or(0),
                chunk.get(3).copied().unwrap_or(0)
            ),
        };
        let insert = normalized_insert(&raw_insert);

        let mut next = String::with_capacity(expected.len() + insert.len());
        next.push_str(&expected[..start]);
        next.push_str(&insert);
        next.push_str(&expected[end..]);

        doc.replace_range(start..end, &insert, CoalesceKind::None);
        expected = next;

        assert_eq!(
            doc.buffer.text(),
            expected,
            "buffer diverged after edit {ix}"
        );
        let full_blocks = parse_blocks(&doc.buffer);
        assert_eq!(
            doc.blocks, full_blocks,
            "incremental blocks diverged from full reparse after edit {ix}"
        );
        assert_eq!(
            doc.outline,
            extract_outline(&doc.blocks),
            "outline diverged after edit {ix}"
        );
    }
});
