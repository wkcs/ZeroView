#![no_main]

use libfuzzer_sys::fuzz_target;
use zeroview_core::*;

const MAX_FUZZ_INPUT: usize = 256 * 1024;

fuzz_target!(|data: &[u8]| {
    let data = &data[..data.len().min(MAX_FUZZ_INPUT)];
    let text = String::from_utf8_lossy(data);

    let node = parse_latex_math(&text);
    let _ = render_math_to_html(&node, false);
    let _ = render_math_to_html(&node, true);
    let _ = math_needs_box_layout(&text);
    let _ = format_inline_math_unicode(&text);
});
