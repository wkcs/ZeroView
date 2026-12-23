pub mod buffer;
pub mod document;
pub mod emoji;
pub mod html;
pub mod html_to_md;
pub mod instant_render;
pub mod layout_index;
pub mod markdown;
pub mod math;
pub mod outline;
pub mod reorder;
pub mod search;
pub mod smart_edit;
pub mod stats;
pub mod table_edit;

pub use buffer::{
    CoalesceKind, CompositionSession, Selection, TextBuffer, clamp_char_boundary,
    utf16_offset_in_str,
};
pub use document::{
    AsyncSavePayload, BlockEditDelta, DiskProbeResult, DiskStamp, Document, FileEncoding,
    FileFormat, FootnoteDefMeta, LineEnding, ParsedDiskSnapshot, ReloadOutcome,
    STAGED_OPEN_PREVIEW_BYTES, STAGED_OPEN_THRESHOLD_BYTES, STATS_ASYNC_THRESHOLD_BYTES,
    StagedOpenResult, ViewMode, decode_markdown_bytes_with_format, extract_footnote_defs,
    extract_link_defs, format_open_error, is_cloud_provider_error, load_full_disk_snapshot,
    parse_disk_snapshot_bytes, probe_external_file_change, read_disk_bytes_with_stamp,
    save_rope_to_disk,
};
pub use emoji::{
    expand_emoji_shortcodes_in_text, lookup_emoji_shortcode, match_emoji_shortcode_at,
};
pub use html::{HtmlAlign, HtmlNode, parse_html_nodes};
pub use html_to_md::{
    detect_paste_url, html_to_markdown, html_to_markdown_if_rich, is_semantic_rich_html,
};
pub use instant_render::{
    DISPLAY_LINE_MAX_BYTES, InlineStyle, LineProjectionOpts, OffsetSegment, ProjectedLine,
    StyledRun, map_html_display_to_projected_line, split_styled_runs, try_to_unicode_subscript,
    try_to_unicode_superscript,
};
pub use layout_index::VirtualHeightIndex;
pub use markdown::{
    BlockKind, CalloutKind, EMBEDDED_MEDIA_LINE_MAX_BYTES, INLINE_PARSE_MAX_BYTES, InlineSpan,
    InlineSpanKind, MarkdownBlock, ParsedFootnoteDefPrefix, ParsedListPrefix,
    is_footnote_continuation_line, is_thematic_break, normalize_ref_label, parse_atx_heading,
    parse_blockquote_prefix, parse_blocks, parse_callout_header, parse_footnote_def_prefix,
    parse_inline_spans, parse_inline_spans_with_refs, parse_list_item_prefix,
    parse_markdown_link_dest, parse_standalone_ref_image,
};
pub use math::{
    AccentKind, MathNode, MathTextStyle, MatrixAlign, format_inline_math_unicode,
    math_needs_box_layout, parse_latex_math, render_math_to_html,
};
pub use outline::{
    OutlineFilterRow, OutlineItem, active_outline_index, extract_outline, filter_outline_indices,
    remap_collapsed_offsets, shift_collapsed_offsets, strip_inline_markdown,
    update_outline_incremental,
};
pub use reorder::{
    EditorBlockDropTarget, EditorBlockMoveOutcome, EditorDragKind, EditorDragSource,
    EditorDragUnit, EditorDropItem, LineRangeMovePlan, OutlineDropPosition, OutlineMoveOutcome,
    OutlineMovePreview, OutlineSectionMovePlan, build_editor_drop_items, editor_drag_unit_at_block,
    frontmatter_end_line, is_block_aligned_line, is_outline_item_draggable,
    normalize_editor_drop_target, outline_subtree_end, permute_outline_index, plan_move_line_range,
    plan_outline_section_move, preview_editor_block_move, preview_outline_section_move,
    resolve_editor_drag_source,
};
pub use ropey::Rope;
pub use search::{
    FindMatch, FindOptions, FuzzyMatch, QuickOpenCandidate, compile_find_regex,
    expand_replacement_for_match, find_matches, find_matches_rope, fuzzy_match_subsequence,
    rank_quick_open_paths, replace_all_in_rope, replace_all_in_text, replace_all_with_options,
    validate_find_options,
};
pub use smart_edit::{
    extract_image_zoom_percent, rewrite_image_zoom_markdown, strip_markdown_to_plain_text,
    visible_line_content_start,
};
pub use stats::{DocumentStats, compute_stats, compute_stats_rope};
pub use table_edit::{
    TableAlign, TableModel, parse_tsv_grid_for_cell, parse_tsv_grid_for_document,
    split_table_row_ranges,
};
