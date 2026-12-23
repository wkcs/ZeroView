//! 文档 I/O、编码检测、外部文件同步与原子保存相关公共 API 集成测试。

use zeroview_core::*;

#[test]
fn decodes_utf8_bom_utf16_and_gb18030_markdown() {
    let mut utf8_bom = vec![0xEF, 0xBB, 0xBF];
    utf8_bom.extend_from_slice("# 标题\n".as_bytes());
    assert_eq!(document::decode_markdown_bytes(&utf8_bom), "# 标题\n");

    let (gbk_bytes, _, _) = encoding_rs::GB18030.encode("# 中文笔记\n");
    assert_eq!(document::decode_markdown_bytes(&gbk_bytes), "# 中文笔记\n");
}

#[test]
fn formats_cloud_provider_error_helpfully() {
    let path = std::path::Path::new("notes/key.md");
    #[cfg(windows)]
    {
        let err = std::io::Error::from_raw_os_error(362);
        assert!(is_cloud_provider_error(&err));
        let msg = format_open_error(path, &err);
        assert!(msg.contains("362"));
        assert!(msg.contains("占位文件"));
    }
    let normal = std::io::Error::new(std::io::ErrorKind::NotFound, "missing");
    assert!(!is_cloud_provider_error(&normal));
    assert!(format_open_error(path, &normal).contains("key.md"));
}

#[test]
fn virtual_title_overrides_untitled_fallback() {
    let plain = Document::new(1, "", None);
    assert_eq!(plain.title(), "Untitled.md");

    let readme = Document::new(2, "# ZeroView", None).with_virtual_title("README.md");
    assert_eq!(readme.title(), "README.md");
    assert!(readme.path.is_none());
}

#[test]
fn dirty_flag_clears_when_content_reverts_to_saved() {
    let mut doc = Document::new(1, "first\nsecond", None);
    assert!(!doc.dirty);

    // 追加后撤销回保存点，不再算未保存；重做后又算未保存。
    doc.set_cursor(doc.buffer.len_bytes(), false);
    doc.insert_text("!");
    assert!(doc.dirty);
    assert!(doc.undo());
    assert!(!doc.dirty);
    assert!(doc.redo());
    assert!(doc.dirty);

    // 手动敲一个字再删掉，同样回到保存点。
    doc.undo();
    doc.set_cursor(0, false);
    doc.insert_text("x");
    assert!(doc.dirty);
    doc.set_cursor(0, false);
    doc.delete_forward();
    assert!(!doc.dirty);
}

#[test]
fn saving_moves_the_dirty_baseline() {
    let dir = std::env::temp_dir().join(format!("zeroview-dirty-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join("dirty.md");
    std::fs::write(&path, "hello").unwrap();

    let mut doc = Document::open_file(1, &path).unwrap();
    assert!(!doc.dirty);
    doc.set_cursor(doc.buffer.len_bytes(), false);
    doc.insert_text(" world");
    assert!(doc.dirty);

    doc.save().unwrap();
    assert!(!doc.dirty);
    assert_eq!(std::fs::read_to_string(&path).unwrap(), "hello world");

    // 保存后再撤销回上一次内容，依然算未保存。
    assert!(doc.undo());
    assert_eq!(doc.buffer.text(), "hello");
    assert!(doc.dirty);

    std::fs::remove_dir_all(&dir).ok();
}

#[test]
fn follows_external_file_modifications() {
    let dir = std::env::temp_dir().join(format!("zeroview-reload-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join("external.md");
    std::fs::write(&path, "first\n").unwrap();

    let mut doc = Document::open_file(1, &path).unwrap();
    assert_eq!(doc.reload_if_changed(), ReloadOutcome::Unchanged);

    // 外部改写：没有本地修改时直接跟随磁盘内容。
    std::fs::write(&path, "second\n").unwrap();
    assert_eq!(doc.reload_if_changed(), ReloadOutcome::Reloaded);
    assert_eq!(doc.buffer.text(), "second\n");
    assert!(!doc.dirty);

    // 自己保存写盘后不能被当成外部修改。
    doc.set_cursor(doc.buffer.len_bytes(), false);
    doc.insert_text("local\n");
    doc.save().unwrap();
    assert_eq!(doc.reload_if_changed(), ReloadOutcome::Unchanged);
    assert!(!doc.dirty);

    // 有未保存修改时保留本地内容，只报告一次冲突。
    doc.set_cursor(doc.buffer.len_bytes(), false);
    doc.insert_text("edit\n");
    std::fs::write(&path, "external change\n").unwrap();
    assert_eq!(doc.reload_if_changed(), ReloadOutcome::Conflict);
    assert!(doc.buffer.text().ends_with("edit\n"));
    assert!(doc.dirty);
    assert_eq!(doc.reload_if_changed(), ReloadOutcome::Unchanged);

    std::fs::remove_dir_all(&dir).ok();
}

#[test]
fn tracks_external_deletion_and_restoration() {
    let dir = std::env::temp_dir().join(format!("zeroview-missing-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join("note.md");
    std::fs::write(&path, "hello\n").unwrap();

    let mut doc = Document::open_file(1, &path).unwrap();
    assert!(!doc.disk_missing);
    assert!(!doc.dirty);

    // 磁盘文件被外部删除：首次返回 Missing 并标脏，重复轮询不再刷屏。
    std::fs::remove_file(&path).unwrap();
    assert_eq!(doc.reload_if_changed(), ReloadOutcome::Missing);
    assert!(doc.disk_missing);
    assert!(doc.dirty);
    assert_eq!(doc.reload_if_changed(), ReloadOutcome::Unchanged);

    // 缺失期间即便本地编辑后撤销回原点，dirty 仍保持 true。
    doc.set_cursor(doc.buffer.len_bytes(), false);
    doc.insert_text("!");
    assert!(doc.undo());
    assert!(doc.disk_missing);
    assert!(doc.dirty);

    // 磁盘文件以原内容恢复：自动清除缺失标记并回到干净态。
    std::fs::write(&path, "hello\n").unwrap();
    assert_eq!(doc.reload_if_changed(), ReloadOutcome::Restored);
    assert!(!doc.disk_missing);
    assert!(!doc.dirty);

    // 再次删除后由外部以新内容写回（且本地无未保存修改）：直接重载并清标。
    std::fs::remove_file(&path).unwrap();
    assert_eq!(doc.reload_if_changed(), ReloadOutcome::Missing);
    std::fs::write(&path, "recreated\n").unwrap();
    assert_eq!(doc.reload_if_changed(), ReloadOutcome::Reloaded);
    assert!(!doc.disk_missing);
    assert!(!doc.dirty);
    assert_eq!(doc.buffer.text(), "recreated\n");

    // 再次删除后本地也做了修改：新版本出现时报 Conflict 并保留本地内容；手动保存可写回。
    std::fs::remove_file(&path).unwrap();
    assert_eq!(doc.reload_if_changed(), ReloadOutcome::Missing);
    doc.set_cursor(doc.buffer.len_bytes(), false);
    doc.insert_text("mine\n");
    std::fs::write(&path, "theirs\n").unwrap();
    assert_eq!(doc.reload_if_changed(), ReloadOutcome::Conflict);
    assert!(!doc.disk_missing);
    assert!(doc.dirty);
    assert!(doc.buffer.text().ends_with("mine\n"));

    std::fs::remove_file(&path).unwrap();
    assert_eq!(doc.reload_if_changed(), ReloadOutcome::Missing);
    assert!(doc.disk_missing);
    doc.save().unwrap();
    assert!(!doc.disk_missing);
    assert!(!doc.dirty);
    assert!(path.exists());

    // 删除后本地存在未撤销修改，若磁盘又以删除前原内容恢复（与本地缓冲不一致），
    // 必须报 Conflict、清除缺失标记、保持 dirty 且保留本地修改，后续轮询返回 Unchanged。
    let original_content = doc.buffer.text();
    std::fs::remove_file(&path).unwrap();
    assert_eq!(doc.reload_if_changed(), ReloadOutcome::Missing);
    assert!(doc.disk_missing);
    doc.set_cursor(doc.buffer.len_bytes(), false);
    doc.insert_text("unsaved\n");
    assert!(doc.dirty);
    std::fs::write(&path, &original_content).unwrap();
    assert_eq!(doc.reload_if_changed(), ReloadOutcome::Conflict);
    assert!(!doc.disk_missing);
    assert!(doc.dirty);
    assert_eq!(doc.buffer.text(), format!("{original_content}unsaved\n"));
    assert_eq!(doc.reload_if_changed(), ReloadOutcome::Unchanged);

    std::fs::remove_dir_all(&dir).ok();
}

#[test]
fn async_save_preserves_dirty_flag_when_edited_in_flight() {
    let dir = std::env::temp_dir().join(format!("zeroview-async-save-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join("async.md");
    std::fs::write(&path, "initial").unwrap();

    let mut doc = Document::open_file(1, &path).unwrap();
    doc.set_cursor(doc.buffer.len_bytes(), false);
    doc.insert_text(" v1");
    assert!(doc.dirty);

    let payload = doc.prepare_async_save().expect("should build payload");
    // 模拟后台写盘期间用户继续编辑文档
    doc.insert_text(" v2");
    let stamp = save_rope_to_disk(&payload.path, &payload.rope, payload.file_format).unwrap();
    doc.finish_async_save(
        payload.revision,
        payload.saved_len,
        payload.saved_hash,
        Some(stamp),
    );

    assert_eq!(std::fs::read_to_string(&path).unwrap(), "initial v1");
    assert!(doc.dirty, "写盘期间新增编辑必须继续保持未保存标记");

    // 无并发新编辑时提交写盘应清除 dirty
    let payload2 = doc.prepare_async_save().expect("should build payload2");
    let stamp2 = save_rope_to_disk(&payload2.path, &payload2.rope, payload2.file_format).unwrap();
    doc.finish_async_save(
        payload2.revision,
        payload2.saved_len,
        payload2.saved_hash,
        Some(stamp2),
    );
    assert!(!doc.dirty);
    assert_eq!(std::fs::read_to_string(&path).unwrap(), "initial v1 v2");

    std::fs::remove_dir_all(&dir).ok();
}

#[test]
fn async_disk_probe_detects_change_and_missing() {
    let dir = std::env::temp_dir().join(format!("zeroview-async-probe-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join("probe.md");
    std::fs::write(&path, "hello").unwrap();

    let mut doc = Document::open_file(1, &path).unwrap();
    let (p, stamp, was_missing) = doc.disk_probe_args().unwrap();
    assert!(matches!(
        probe_external_file_change(&p, stamp, was_missing),
        DiskProbeResult::Unchanged
    ));

    std::fs::write(&path, "updated\r\nline").unwrap();
    let res = probe_external_file_change(&p, stamp, was_missing);
    assert_eq!(doc.apply_disk_probe(res), ReloadOutcome::Reloaded);
    assert_eq!(doc.buffer.text(), "updated\nline");

    std::fs::remove_file(&path).unwrap();
    let (p2, stamp2, was_missing2) = doc.disk_probe_args().unwrap();
    let res2 = probe_external_file_change(&p2, stamp2, was_missing2);
    assert_eq!(doc.apply_disk_probe(res2), ReloadOutcome::Missing);
    assert!(doc.disk_missing);

    std::fs::remove_dir_all(&dir).ok();
}

#[test]
fn staged_large_file_open_protects_until_full_snapshot_loaded() {
    let tmp_dir = std::env::temp_dir();
    let path = tmp_dir.join(format!(
        "zeroview_staged_test_{}_{}.md",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap_or_default()
            .as_nanos()
    ));

    // 构造略大于 STAGED_OPEN_THRESHOLD_BYTES（4MB）的 Markdown 测试文件
    let unit = "## Section Title\n这是一段用于测试超大文件两阶段流式秒开的中文段落内容。\n\n";
    let repeat_n = (STAGED_OPEN_THRESHOLD_BYTES as usize) / unit.len() + 16;
    let mut full_content = String::with_capacity(repeat_n * unit.len() + 64);
    for _ in 0..repeat_n {
        full_content.push_str(unit);
    }
    full_content.push_str("## TAIL_MARKER_END\n");
    std::fs::write(&path, &full_content).unwrap();

    let opened = Document::open_file_staged(7, &path).unwrap();
    let (mut doc, total_bytes) = match opened {
        StagedOpenResult::Preview { doc, total_bytes } => (doc, total_bytes),
        StagedOpenResult::Complete(_) => panic!("4MB+ 文件应触发两阶段首屏预览"),
    };
    assert_eq!(total_bytes as usize, full_content.len());
    assert!(doc.is_loading_full);
    assert_eq!(doc.loading_total_bytes, Some(total_bytes));
    assert!(doc.buffer.len_bytes() <= STAGED_OPEN_PREVIEW_BYTES);
    assert!(!doc.buffer.text().contains("TAIL_MARKER_END"));

    // 预览加载阶段严禁写盘、禁止修改正文、跳过外部变更探针
    assert!(doc.prepare_async_save().is_none());
    assert!(doc.disk_probe_args().is_none());
    assert!(doc.save().is_err());
    let preview_len = doc.buffer.len_bytes();
    doc.insert_text("SHOULD_NOT_INSERT");
    assert_eq!(doc.buffer.len_bytes(), preview_len);

    // 模拟阶段 2：I/O 池读字节 + 计算池解析 + 主线程 O(1) 切换
    let (stamp, raw_bytes) = read_disk_bytes_with_stamp(&path).unwrap();
    let snapshot = parse_disk_snapshot_bytes(&raw_bytes);
    doc.finish_staged_load(stamp, snapshot);

    assert!(!doc.is_loading_full);
    assert!(doc.loading_total_bytes.is_none());
    assert_eq!(doc.buffer.len_bytes(), full_content.len());
    assert!(doc.buffer.text().ends_with("## TAIL_MARKER_END\n"));
    assert!(doc.prepare_async_save().is_some());

    // 恢复编辑能力
    doc.selection = Selection::collapsed(0);
    doc.insert_text("OK ");
    assert!(doc.buffer.text().starts_with("OK "));

    let _ = std::fs::remove_file(&path);
}

#[test]
fn preserves_all_encodings_and_line_endings_on_save_roundtrip() {
    let dir = std::env::temp_dir().join(format!("zeroview-fmt-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();

    let sample = "# 标题 Title\n第二行 🚀\n第三行 end";
    let formats = [
        FileFormat {
            encoding: FileEncoding::Utf8,
            line_ending: LineEnding::Lf,
        },
        FileFormat {
            encoding: FileEncoding::Utf8,
            line_ending: LineEnding::Crlf,
        },
        FileFormat {
            encoding: FileEncoding::Utf8Bom,
            line_ending: LineEnding::Lf,
        },
        FileFormat {
            encoding: FileEncoding::Utf8Bom,
            line_ending: LineEnding::Crlf,
        },
        FileFormat {
            encoding: FileEncoding::Utf16Le,
            line_ending: LineEnding::Lf,
        },
        FileFormat {
            encoding: FileEncoding::Utf16Le,
            line_ending: LineEnding::Crlf,
        },
        FileFormat {
            encoding: FileEncoding::Utf16Be,
            line_ending: LineEnding::Lf,
        },
        FileFormat {
            encoding: FileEncoding::Utf16Be,
            line_ending: LineEnding::Crlf,
        },
        FileFormat {
            encoding: FileEncoding::Gb18030,
            line_ending: LineEnding::Lf,
        },
        FileFormat {
            encoding: FileEncoding::Gb18030,
            line_ending: LineEnding::Crlf,
        },
    ];

    for (ix, fmt) in formats.iter().enumerate() {
        let path = dir.join(format!("case_{ix}.md"));
        let rope = ropey::Rope::from_str(sample);
        save_rope_to_disk(&path, &rope, *fmt).unwrap();

        let raw = std::fs::read(&path).unwrap();
        let (decoded, detected) = decode_markdown_bytes_with_format(&raw);
        assert_eq!(detected, *fmt, "case {ix} format mismatch");
        assert_eq!(decoded, sample, "case {ix} content mismatch");

        // 通过 Document::open_file 修改后再保存，验证格式仍保持不变
        let mut doc = Document::open_file(ix as u64 + 1, &path).unwrap();
        assert_eq!(doc.file_format, *fmt);
        doc.set_cursor(doc.buffer.len_bytes(), false);
        doc.insert_text("\n第四行");
        doc.save().unwrap();
        let raw2 = std::fs::read(&path).unwrap();
        let (decoded2, detected2) = decode_markdown_bytes_with_format(&raw2);
        assert_eq!(detected2, *fmt);
        assert_eq!(decoded2, format!("{sample}\n第四行"));
    }
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn atomic_save_leaves_no_temp_files_and_preserves_symlink() {
    let dir = std::env::temp_dir().join(format!("zeroview-atomic-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();

    let real_file = dir.join("real.md");
    std::fs::write(&real_file, "v1\n").unwrap();

    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&real_file, std::fs::Permissions::from_mode(0o640)).unwrap();
        let link_file = dir.join("link.md");
        std::os::unix::fs::symlink(&real_file, &link_file).unwrap();

        let rope = ropey::Rope::from_str("v2\n");
        save_rope_to_disk(&link_file, &rope, FileFormat::default()).unwrap();

        assert!(
            std::fs::symlink_metadata(&link_file)
                .unwrap()
                .file_type()
                .is_symlink()
        );
        assert_eq!(std::fs::read_to_string(&real_file).unwrap(), "v2\n");
        let mode = std::fs::metadata(&real_file).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode, 0o640);
    }

    #[cfg(not(unix))]
    {
        let rope = ropey::Rope::from_str("v2\n");
        save_rope_to_disk(&real_file, &rope, FileFormat::default()).unwrap();
        assert_eq!(std::fs::read_to_string(&real_file).unwrap(), "v2\n");
    }

    // 目录中不应残留 .zvtmp. 临时文件
    let leftovers: Vec<_> = std::fs::read_dir(&dir)
        .unwrap()
        .filter_map(|e| e.ok())
        .filter(|e| e.file_name().to_string_lossy().contains(".zvtmp."))
        .collect();
    assert!(leftovers.is_empty());
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn external_conflict_flag_sets_and_clears_properly() {
    let dir = std::env::temp_dir().join(format!("zeroview-conflict-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join("note.md");
    std::fs::write(&path, "base\n").unwrap();

    let mut doc = Document::open_file(1, &path).unwrap();
    doc.set_cursor(doc.buffer.len_bytes(), false);
    doc.insert_text("local\n");
    assert!(doc.dirty);
    assert!(!doc.external_conflict);

    std::fs::write(&path, "external\r\n").unwrap();
    assert_eq!(doc.reload_if_changed(), ReloadOutcome::Conflict);
    assert!(doc.external_conflict);
    assert!(!doc.conflict_banner_dismissed);

    // 冲突态下撤销回原保存点，dirty 与 external_conflict 必须仍保持 true
    doc.conflict_banner_dismissed = true;
    assert!(doc.undo());
    assert_eq!(doc.buffer.text(), "base\n");
    assert!(doc.external_conflict);
    assert!(doc.dirty, "冲突态下撤销回原基线也不得误清 dirty");

    // 存在本地未保存修改且已收起提示条时，二次外部改写再次触发 Conflict 应重新展开提示条
    doc.set_cursor(doc.buffer.len_bytes(), false);
    doc.insert_text("local2\n");
    assert!(doc.conflict_banner_dismissed);
    std::fs::write(&path, "external_v2\r\n").unwrap();
    assert_eq!(doc.reload_if_changed(), ReloadOutcome::Conflict);
    assert!(doc.external_conflict);
    assert!(!doc.conflict_banner_dismissed);

    // 强制重载磁盘版本后，清除冲突标记、恢复磁盘内容并同步新换行格式
    let (stamp, snap) = load_full_disk_snapshot(&path).unwrap();
    doc.force_replace_with_disk_snapshot(stamp, snap);
    assert!(!doc.external_conflict);
    assert!(!doc.conflict_banner_dismissed);
    assert!(!doc.dirty);
    assert_eq!(doc.buffer.text(), "external_v2\n");
    assert_eq!(doc.file_format.line_ending, LineEnding::Crlf);

    // 再次制造冲突并通过手动保存清除冲突
    doc.set_cursor(doc.buffer.len_bytes(), false);
    doc.insert_text("mine\n");
    std::fs::write(&path, "external2\r\n").unwrap();
    assert_eq!(doc.reload_if_changed(), ReloadOutcome::Conflict);
    assert!(doc.external_conflict);
    doc.save().unwrap();
    assert!(!doc.external_conflict);
    assert!(!doc.dirty);

    // 再次制造冲突并通过异步写盘 finish_async_save 清除冲突标记
    doc.set_cursor(doc.buffer.len_bytes(), false);
    doc.insert_text("async_mine\n");
    std::fs::write(&path, "external3\r\n").unwrap();
    assert_eq!(doc.reload_if_changed(), ReloadOutcome::Conflict);
    assert!(doc.external_conflict);
    doc.conflict_banner_dismissed = true;
    let payload = doc.prepare_async_save().unwrap();
    let async_stamp = save_rope_to_disk(&payload.path, &payload.rope, payload.file_format).unwrap();
    doc.finish_async_save(
        payload.revision,
        payload.saved_len,
        payload.saved_hash,
        Some(async_stamp),
    );
    assert!(!doc.external_conflict);
    assert!(!doc.conflict_banner_dismissed);
    assert!(!doc.dirty);

    // 冲突态异步写盘期间产生并发新编辑：finish_async_save 应清除旧冲突标记但保留 dirty
    doc.set_cursor(doc.buffer.len_bytes(), false);
    doc.insert_text("inflight_base\n");
    std::fs::write(&path, "external4\r\n").unwrap();
    assert_eq!(doc.reload_if_changed(), ReloadOutcome::Conflict);
    assert!(doc.external_conflict);
    let payload2 = doc.prepare_async_save().unwrap();
    doc.insert_text("inflight_extra\n");
    let async_stamp2 =
        save_rope_to_disk(&payload2.path, &payload2.rope, payload2.file_format).unwrap();
    doc.finish_async_save(
        payload2.revision,
        payload2.saved_len,
        payload2.saved_hash,
        Some(async_stamp2),
    );
    assert!(!doc.external_conflict);
    assert!(!doc.conflict_banner_dismissed);
    assert!(doc.dirty);

    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn atomic_save_handles_long_multibyte_filename_without_nametoolong() {
    let dir = std::env::temp_dir().join(format!("zeroview-longname-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();

    // 覆盖接近 255 字符/字节上限的超长 ASCII 文件名（拼接临时后缀后将超出 255）及多字节中文文件名
    for long_name in [
        format!("{}.md", "a".repeat(240)),
        format!("{}.md", "长".repeat(78)),
    ] {
        let path = dir.join(&long_name);
        let rope = ropey::Rope::from_str("# 长文件名测试\n");
        save_rope_to_disk(&path, &rope, FileFormat::default()).unwrap();
        assert_eq!(std::fs::read_to_string(&path).unwrap(), "# 长文件名测试\n");
    }

    let leftovers: Vec<_> = std::fs::read_dir(&dir)
        .unwrap()
        .filter_map(|e| e.ok())
        .filter(|e| e.file_name().to_string_lossy().contains(".zvtmp."))
        .collect();
    assert!(leftovers.is_empty());

    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn gb18030_large_multibyte_crlf_handles_output_full_cleanly() {
    let dir = std::env::temp_dir().join(format!("zeroview-gb-large-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join("large_gb18030.md");

    // 构造超过 8192 字节输出缓冲区的多字节中文 + Emoji + 换行文本，覆盖多 chunk 与 OutputFull 分段写盘
    let unit = "中文多字节内容 🚀 测试行\n";
    let large_text = unit.repeat(900);
    let rope = ropey::Rope::from_str(&large_text);
    let fmt = FileFormat {
        encoding: FileEncoding::Gb18030,
        line_ending: LineEnding::Crlf,
    };
    save_rope_to_disk(&path, &rope, fmt).unwrap();

    let raw = std::fs::read(&path).unwrap();
    assert!(raw.len() > 8192 * 2);
    let (decoded, detected) = decode_markdown_bytes_with_format(&raw);
    assert_eq!(detected, fmt);
    assert_eq!(decoded, large_text);

    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn restore_unsaved_draft_marks_dirty_against_disk_baseline() {
    // 草稿与磁盘原文不同：恢复后必须显示为未保存。
    let mut doc = Document::new(1, "# Title\n\ndraft body\n", None);
    let revision = doc.edit_revision;
    doc.restore_unsaved_draft(Some("# Title\n\ndisk body\n"));
    assert!(doc.dirty);
    assert_ne!(doc.edit_revision, revision);

    // 把草稿改回磁盘原文，脏标记应能正确清除。
    doc.select_all();
    doc.insert_text("# Title\n\ndisk body\n");
    assert!(!doc.dirty);
}

#[test]
fn restore_unsaved_draft_without_baseline_is_always_dirty() {
    // 未命名文档或原文件已读不到：没有基线，草稿一律视为未保存。
    let mut doc = Document::new(1, "hello", None);
    doc.restore_unsaved_draft(None);
    assert!(doc.dirty);

    let mut empty = Document::new(2, "", None);
    empty.restore_unsaved_draft(None);
    assert!(empty.dirty);
}

#[test]
fn restore_unsaved_draft_identical_to_disk_stays_clean() {
    // 草稿恰好与磁盘原文一致（例如编辑后又改回再崩溃）：无需提示未保存。
    let mut doc = Document::new(1, "same\n", None);
    doc.restore_unsaved_draft(Some("same\n"));
    assert!(!doc.dirty);
}
