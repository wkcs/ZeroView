#![no_main]

use libfuzzer_sys::fuzz_target;
use zeroview_core::*;

const MAX_FUZZ_INPUT: usize = 256 * 1024;

fuzz_target!(|data: &[u8]| {
    let data = &data[..data.len().min(MAX_FUZZ_INPUT)];
    let text = String::from_utf8_lossy(data);

    let nodes = parse_html_nodes(&text);
    let _ = is_semantic_rich_html(&nodes);
    for node in nodes.iter().take(64) {
        let _ = node.plain_text();
        let _ = node.align();
        let _ = node.raw_svg();
    }

    let _ = html_to_markdown(&text);
    let _ = html_to_markdown_if_rich(&text);
    let _ = strip_markdown_to_plain_text(&text);
    let _ = expand_emoji_shortcodes_in_text(&text);
    let _ = detect_paste_url(&text);
});
