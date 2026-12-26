//! `zeroview-core` 公共 API 集成测试入口（单测试二进制，按 5 个核心域分文件组织）。

#[path = "core/document_io.rs"]
mod document_io;
#[path = "core/editing_ime.rs"]
mod editing_ime;
#[path = "core/instant_render.rs"]
mod instant_render;
#[path = "core/properties.rs"]
mod properties;
#[path = "core/reorder_table.rs"]
mod reorder_table;
#[path = "core/search_replace.rs"]
mod search_replace;
