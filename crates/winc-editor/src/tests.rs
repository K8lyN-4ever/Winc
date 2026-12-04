//! 编辑器状态的测试：标签的打开、移动与关闭，占位标签与尚未读取的标签，书签在改名和重试后的
//! 归属。

use super::*;

#[cfg(unix)]
#[test]
fn documents_under_a_symlinked_folder_follow_a_rename_in_the_tree() {
    let base = crate::test_util::scratch("moved-link");
    std::fs::create_dir_all(base.join("shared/docs")).unwrap();
    std::fs::create_dir_all(base.join("ws")).unwrap();
    std::fs::write(base.join("shared/docs/a.md"), "x").unwrap();
    std::os::unix::fs::symlink(base.join("shared/docs"), base.join("ws/docs")).unwrap();

    // 经文件树打开：树中的路径经过符号链接，文档的路径是链接指向的规范路径。
    let mut editor = Editor::default();
    editor.open(&base.join("ws/docs/a.md"));
    std::fs::rename(base.join("ws/docs/a.md"), base.join("ws/docs/b.md")).unwrap();
    editor.moved(&base.join("ws/docs/a.md"), &base.join("ws/docs/b.md"));

    let real = winc_config::files::canonicalize(base.join("shared/docs/b.md")).unwrap();
    assert_eq!(
        editor.active().unwrap().path.as_deref(),
        Some(real.as_path())
    );

    let _ = std::fs::remove_dir_all(&base);
}

#[test]
fn bookmarks_survive_a_placeholder_tab_until_the_file_opens() {
    let base = crate::test_util::scratch("marks-retry");
    let path = canonical_path(&base).join("a.txt");
    let marks = Bookmarks::from_lines(vec![0, 2]);

    // 文件暂时不在（例如切到了没有它的分支）：占位标签不移走书签，保存会话时也不丢。
    let mut editor = Editor::default();
    editor.bookmarks.insert(path.clone(), marks.clone());
    let index = editor.open(&path);
    assert!(editor.documents[index].unsupported.is_some());
    assert_eq!(editor.all_bookmarks().get(&path), Some(&marks));

    // 文件回来了，「重试」打开后书签移进文档。
    std::fs::write(&path, "a\nb\nc\n").unwrap();
    assert!(editor.reopen(index, false) && editor.load(index));
    assert_eq!(editor.documents[index].bookmarks(), &marks);
    assert!(editor.bookmarks.is_empty());
    assert_eq!(editor.all_bookmarks().get(&path), Some(&marks));

    let _ = std::fs::remove_dir_all(&base);
}

#[test]
fn folded_blocks_come_back_when_the_file_is_opened_again() {
    let base = crate::test_util::scratch("folds-reopen");
    std::fs::create_dir_all(&base).unwrap();
    let path = canonical_path(&base).join("notes.md");
    std::fs::write(&path, "# A\na1\n## B\nb1\nb2\n# C\nc1\n").unwrap();

    // 折叠两个标题后关闭标签：折叠的块留在编辑器中，保存会话时一并给出。
    let mut editor = Editor::default();
    let index = editor.open(&path);
    let doc = &mut editor.documents[index];
    assert!(doc.toggle_fold_at(2, 4) && doc.toggle_fold_at(5, 4));
    let folded = doc.folded();
    assert_eq!(folded.len(), 2);
    assert_eq!(editor.all_folds().get(&path), Some(&folded));
    editor.close(index);
    assert_eq!(editor.all_folds().get(&path), Some(&folded));

    // 再次打开：恢复折叠，编辑器中不再留有记录。
    let index = editor.open(&path);
    assert_eq!(editor.documents[index].folded(), folded);
    assert!(editor.folds.is_empty());

    // 全部展开后关闭：不再记录该文件。
    let doc = &mut editor.documents[index];
    assert!(doc.unfold_at(2) && doc.unfold_at(5));
    editor.close(index);
    assert!(editor.all_folds().is_empty());

    // 文件在此期间被改动：仍对得上的块恢复，对不上的丢弃。
    editor.folds.insert(path.clone(), folded.clone());
    std::fs::write(&path, "# A\na1\n## B\nb1\nb2\n# C\nc1\nc2\n").unwrap();
    let index = editor.open(&path);
    assert_eq!(editor.documents[index].folded(), [folded[0]]);

    let _ = std::fs::remove_dir_all(&base);
}

#[test]
fn moving_a_tab_keeps_the_active_document() {
    let mut editor = Editor::default();
    for _ in 0..4 {
        editor.new_untitled();
    }
    let ids: Vec<_> = editor.documents.iter().map(|d| d.id).collect();
    let order = |e: &Editor| e.documents.iter().map(|d| d.id).collect::<Vec<_>>();

    // 活动标签是第 2 个；把第 0 个移到末尾后，活动标签前移一位，仍指向同一个文档。
    editor.active = Some(2);
    editor.move_document(0, 3);
    assert_eq!(order(&editor), [ids[1], ids[2], ids[3], ids[0]]);
    assert_eq!(editor.active().unwrap().id, ids[2]);

    // 移动活动标签本身。
    editor.move_document(1, 0);
    assert_eq!(order(&editor), [ids[2], ids[1], ids[3], ids[0]]);
    assert_eq!(editor.active().unwrap().id, ids[2]);

    // 目标位置越界时不移动。
    editor.move_document(0, 9);
    assert_eq!(order(&editor), [ids[2], ids[1], ids[3], ids[0]]);
}

#[test]
fn reading_tabs_hold_markdown_without_editable_text() {
    let mut editor = Editor::default();
    let ready = |text: &str| Reading::Ready(text.into());
    let first = editor.show_reading("更新日志", Reading::Loading);
    let doc = &editor.documents[first];
    assert_eq!(doc.name(), "更新日志");
    assert_eq!(doc.reading, Some(Reading::Loading));
    // 没有可以编辑、查找或切换到的文本。
    assert!(doc.readonly_reason().is_some());
    assert!(!doc.shows_text() && !doc.edits_text() && !doc.can_preview());
    assert!(!doc.is_dirty());

    // 内容到达：换入同一个标签，不切换标签，`revision` 递增，按它缓存的排版结果不再使用。
    let revision = doc.revision;
    editor.new_untitled();
    let active = editor.active;
    let id = editor.documents[first].id;
    assert!(editor.update_reading(id, ready("## 1.0.0\n")));
    assert_eq!((editor.documents.len(), editor.active), (2, active));
    let doc = &editor.documents[first];
    assert_eq!(doc.reading, Some(ready("## 1.0.0\n")));
    assert!(doc.revision > revision);

    // 再次显示同名的阅读标签：复用并切换到它。标签关闭之后到达的内容不再打开标签。
    assert_eq!(editor.show_reading("更新日志", Reading::Failed), first);
    assert_eq!(editor.active, Some(first));
    editor.documents.remove(first);
    assert!(!editor.update_reading(id, ready("## 1.0.1\n")));
    assert_eq!(editor.documents.len(), 1);
}

#[test]
fn terminal_tabs_are_not_replaced_by_same_named_tool_output() {
    let mut editor = Editor::default();
    let first = editor.new_terminal("build");
    let terminal = editor.documents[first].id;
    let second = editor.new_terminal("build");
    let other = editor.documents[second].id;
    assert_ne!(terminal, other);

    let output = editor.show_output("build", "compiler output");
    assert_ne!(editor.documents[output].id, terminal);
    assert_ne!(editor.documents[output].id, other);
    editor.refresh_output("build", Some("\nfinished"), "");
    assert_eq!(
        editor.documents[output].text().rope().unwrap().to_string(),
        "compiler output\nfinished"
    );
    assert!(editor.document(terminal).unwrap().terminal);
    assert!(editor.document(other).unwrap().terminal);
    editor.document_mut(terminal).unwrap().make_untitled();
    assert!(!editor.document(terminal).unwrap().edits_text());
    assert!(
        editor
            .document(terminal)
            .unwrap()
            .unwritable_reason()
            .is_some()
    );
}

#[test]
fn output_tabs_are_read_only_and_reused() {
    let mut editor = Editor::default();
    editor.new_untitled();
    let first = editor.show_output("格式化输出", "a\n");
    let doc = &editor.documents[first];
    assert_eq!(doc.name(), "格式化输出");
    assert!(doc.readonly_reason().is_some());
    assert!(!doc.is_dirty());

    // 再次显示同名输出：替换内容，复用同一个标签。
    editor.active = Some(0);
    assert_eq!(editor.show_output("格式化输出", "b\n"), first);
    assert_eq!(editor.active, Some(first));
    assert_eq!(editor.documents.len(), 2);
    assert_eq!(
        editor.documents[first].text_range(0, 10).as_deref(),
        Some("b\n")
    );

    // 内容替换后 `revision` 继续递增：按（`DocumentId`，`revision`）缓存的查找结果
    // 不会用于新内容。
    let mut search = Search::default();
    search.query = "c".into();
    search.update(&editor.documents[first]);
    assert!(search.matches().is_empty());
    editor.show_output("格式化输出", "c\n");
    search.update(&editor.documents[first]);
    assert_eq!(search.matches(), &[(0, 1)]);
}

#[test]
fn close_keeps_active_index_valid() {
    let mut editor = Editor::default();
    editor.new_untitled();
    editor.new_untitled();
    editor.new_untitled();
    editor.active = Some(2);
    editor.close(0);
    assert_eq!(editor.active, Some(1));
    editor.close(1);
    assert_eq!(editor.active, Some(0));
    editor.close(0);
    assert_eq!(editor.active, None);
}

#[test]
fn open_deduplicates_by_canonical_path() {
    let dir = crate::test_util::scratch("editor");
    let path = dir.join("a.txt");
    std::fs::write(&path, "x").unwrap();

    let mut editor = Editor::default();
    assert_eq!(editor.open(&path), 0);
    editor.new_untitled();
    assert_eq!(editor.open(&dir.join(".").join("a.txt")), 0);
    assert_eq!(editor.documents.len(), 2);
    assert_eq!(editor.active, Some(0));
    std::fs::remove_dir_all(&dir).unwrap();
}

#[cfg(unix)]
#[test]
fn reopening_a_file_keeps_the_spelling_it_was_opened_through() {
    let dir = crate::test_util::scratch("open-file-link");
    let target = dir.join("a.txt");
    let link = dir.join("b.txt");
    std::fs::write(&target, "x").unwrap();
    std::os::unix::fs::symlink(&target, &link).unwrap();

    let mut editor = Editor::default();
    let index = editor.open_tab(&link);
    assert_eq!(editor.documents[index].path.as_ref(), Some(&target));
    assert_eq!(editor.documents[index].opened_path.as_ref(), Some(&link));
    assert!(editor.load(index));
    assert_eq!(editor.documents[index].path.as_ref(), Some(&target));
    assert_eq!(editor.documents[index].opened_path.as_ref(), Some(&link));
    let id = editor.documents[index].id;

    // 文件内的跳转以文档路径重新打开：仍是同一个标签，选用的写法不变。
    assert_eq!(editor.open_tab(&target), index);
    assert_eq!(editor.documents[index].opened_path.as_ref(), Some(&link));
    assert_eq!(editor.documents[index].id, id);
    assert_eq!(editor.documents.len(), 1);

    // 用户选择了文档路径本身的那一项：改用文档路径；再选链接时改回链接。
    editor.choose_spelling(&target);
    assert_eq!(editor.documents[index].opened_path, None);
    editor.choose_spelling(&link);
    assert_eq!(editor.documents[index].opened_path.as_ref(), Some(&link));
    editor.choose_spelling(&target);
    assert_eq!(editor.open_tab(&link), index);
    assert_eq!(editor.documents[index].opened_path.as_ref(), Some(&link));

    std::fs::remove_dir_all(&dir).unwrap();
}

#[cfg(unix)]
#[test]
fn choosing_a_spelling_ignores_files_that_are_not_open() {
    let dir = crate::test_util::scratch("choose-unopened");
    let (target, other) = (dir.join("a.txt"), dir.join("c.txt"));
    let link = dir.join("b.txt");
    std::fs::write(&target, "x").unwrap();
    std::fs::write(&other, "y").unwrap();
    std::os::unix::fs::symlink(&target, &link).unwrap();

    let mut editor = Editor::default();
    let index = editor.open_tab(&other);
    editor.choose_spelling(&link);
    assert_eq!(editor.documents.len(), 1);
    assert_eq!(editor.documents[index].opened_path, None);

    std::fs::remove_dir_all(&dir).unwrap();
}

#[cfg(unix)]
#[test]
fn renaming_the_link_a_file_was_opened_through_follows_it() {
    let dir = crate::test_util::scratch("moved-file-link");
    let target = dir.join("a.txt");
    std::fs::create_dir_all(dir.join("links")).unwrap();
    let link = dir.join("links/b.txt");
    std::fs::write(&target, "x").unwrap();
    std::os::unix::fs::symlink(&target, &link).unwrap();
    let mut editor = Editor::default();
    let index = editor.open(&link);

    let renamed = dir.join("links/c.txt");
    std::fs::rename(&link, &renamed).unwrap();
    editor.moved(&link, &renamed);
    assert_eq!(editor.documents[index].path.as_ref(), Some(&target));
    assert_eq!(editor.documents[index].opened_path.as_ref(), Some(&renamed));

    // 所在的目录改名：写法位于该目录之下，同样跟随。
    let moved = dir.join("moved");
    std::fs::rename(dir.join("links"), &moved).unwrap();
    editor.moved(&dir.join("links"), &moved);
    assert_eq!(
        editor.documents[index].opened_path,
        Some(moved.join("c.txt"))
    );

    std::fs::remove_dir_all(&dir).unwrap();
}

#[cfg(unix)]
#[test]
fn saving_as_forgets_the_spelling_a_file_was_opened_through() {
    let dir = crate::test_util::scratch("save-as-file-link");
    let target = dir.join("a.txt");
    let link = dir.join("b.txt");
    std::fs::write(&target, "x").unwrap();
    std::os::unix::fs::symlink(&target, &link).unwrap();
    let mut editor = Editor::default();
    let index = editor.open(&link);

    let copy = dir.join("copy.txt");
    editor.documents[index].save_as(copy.clone()).unwrap();
    assert_eq!(editor.documents[index].path.as_ref(), Some(&copy));
    assert_eq!(editor.documents[index].opened_path, None);

    std::fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn unopenable_files_get_a_placeholder_tab() {
    let dir = crate::test_util::scratch("placeholder");
    let binary = dir.join("a.bin");
    std::fs::write(&binary, [1u8, 0, 2]).unwrap();

    let mut editor = Editor::default();
    let index = editor.open(&binary);
    let doc = &mut editor.documents[index];
    assert_eq!(doc.unsupported, Some(Unsupported::Binary(3)));
    assert_eq!(
        doc.unsupported.as_ref().unwrap().to_string(),
        "二进制文件或不支持的文本编码（3 字节），无法显示预览"
    );
    assert_eq!(winc_core::Lines::end_pos(doc.text()), 0);

    // 占位标签不能保存，原文件不会被空内容覆盖。
    assert!(doc.save().is_err());
    assert_eq!(std::fs::read(&binary).unwrap(), [1, 0, 2]);

    // 以文本方式打开后成为只读的普通文档：标签和 `DocumentId` 不变，`revision` 大于占位标签的。
    let (id, revision) = (doc.id, doc.revision);
    assert!(editor.reopen(index, true) && editor.load(index));
    let doc = &editor.documents[index];
    assert_eq!((doc.id, doc.unsupported.clone()), (id, None));
    assert!(doc.revision > revision);
    assert_eq!(doc.encoding, Encoding::Binary);
    assert!(doc.readonly);

    // 文件不存在：占位标签记录原因；重试仍然失败时原因不变。
    let missing = editor.open(&dir.join("missing.txt"));
    let reason = Some(Unsupported::Unreadable("文件不存在".into()));
    assert_eq!(editor.documents[missing].unsupported, reason);
    // 不存在的文件，路径由规范化后的所在目录与文件名拼成。
    let expected = winc_config::files::canonicalize(&dir)
        .unwrap()
        .join("missing.txt");
    assert_eq!(editor.documents[missing].path, Some(expected));
    assert!(editor.reopen(missing, false) && editor.load(missing));
    assert_eq!(editor.documents[missing].unsupported, reason);

    std::fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn pending_tabs_read_the_file_only_when_loaded() {
    let dir = crate::test_util::scratch("pending");
    let path = canonical_path(&dir).join("a.txt");
    std::fs::write(&path, "a\nb\nc\n").unwrap();
    let marks = Bookmarks::from_lines(vec![1]);

    let mut editor = Editor::default();
    editor.bookmarks.insert(path.clone(), marks.clone());
    let index = editor.open_pending(&path);
    assert_eq!(editor.open_pending(&dir.join(".").join("a.txt")), index);
    assert_eq!(editor.active, None);

    // 尚未读取：文本为空、只读，不能保存，不随磁盘同步，书签仍留在编辑器里。
    let doc = &mut editor.documents[index];
    assert!(doc.is_pending() && doc.readonly);
    assert_eq!(winc_core::Lines::end_pos(doc.text()), 0);
    assert!(doc.save().is_err());
    std::fs::write(&path, "a\nb\nc\nd\n").unwrap();
    assert_eq!(doc.sync_with_disk().unwrap(), DiskChange::Unchanged);
    assert_eq!(std::fs::read_to_string(&path).unwrap(), "a\nb\nc\nd\n");
    assert_eq!(editor.all_bookmarks().get(&path), Some(&marks));

    // 读入后是普通文档：标识不变、版本递增，书签移进文档。
    let (id, revision) = (editor.documents[index].id, editor.documents[index].revision);
    assert!(editor.load(index));
    assert!(!editor.load(index));
    let doc = &editor.documents[index];
    assert!(!doc.is_pending() && !doc.readonly);
    assert_eq!((doc.id, winc_core::Lines::line_count(doc.text())), (id, 5));
    assert!(doc.revision > revision);
    assert_eq!(doc.bookmarks(), &marks);

    // 用 `open` 切换到尚未读取的标签时同样读入。
    let other = canonical_path(&dir).join("b.txt");
    std::fs::write(&other, "x").unwrap();
    let pending = editor.open_pending(&other);
    assert_eq!(editor.open(&other), pending);
    assert!(!editor.documents[pending].is_pending());

    std::fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn remote_paths_are_shown_in_the_remote_spelling() {
    let target = winc_backend::Target::new("alice@devbox").unwrap();
    let root = winc_backend::virtual_path(&target, b"/home/alice/project");
    let file = root.join("src").join("main.rs");

    // 在已打开的目录之下：相对路径，以 `/` 分隔；不在其下：`目标:/路径`，不缩写主目录。
    assert_eq!(display_path(&file, Some(&root)), "src/main.rs");
    assert_eq!(
        display_path(&file, None),
        "alice@devbox:/home/alice/project/src/main.rs"
    );
    let elsewhere = winc_backend::virtual_path(&target, b"/etc/hosts");
    assert_eq!(
        display_path(&elsewhere, Some(&root)),
        "alice@devbox:/etc/hosts"
    );
    // 本机已打开的目录与远端路径无关。
    assert_eq!(
        display_path(&file, Some(Path::new("/home/alice/project"))),
        "alice@devbox:/home/alice/project/src/main.rs"
    );

    // 名字按远端的写法显示：虚拟路径中为表示 `\`、`%` 所做的换算不显示出来。
    assert_eq!(display_name(&file), "main.rs");
    let odd = winc_backend::virtual_path(&target, br"/tmp/a\b%.txt");
    assert_eq!(display_name(&odd), r"a\b%.txt");
    let top = winc_backend::virtual_path(&target, b"/");
    assert_eq!(display_name(&top), "alice@devbox:/");
    // 文件名：根目录没有。
    assert_eq!(file_name(&odd).as_deref(), Some(r"a\b%.txt"));
    assert_eq!(file_name(&top), None);
    assert_eq!(file_name(Path::new("/")), None);
    assert_eq!(file_name(Path::new("dir/sub")).as_deref(), Some("sub"));

    // 本机路径的显示不变。
    assert_eq!(display_name(Path::new("dir/file.txt")), "file.txt");
    let local = Path::new("project").join("src").join("lib.rs");
    assert_eq!(
        display_path(&local, Some(Path::new("project"))),
        Path::new("src").join("lib.rs").to_string_lossy()
    );
}

/// 恢复现场时记下选过编码的尚未读取的标签，读取时按该编码解码，读好后仍记着该编码；选 UTF-8 的
/// `.properties` 显示原文的转义。
#[test]
fn pending_tabs_read_with_a_restored_encoding() {
    let dir = crate::test_util::scratch("pending-encoding");
    let gbk = Encoding::Legacy(encoding_rs::GBK);
    let short = dir.join("short.txt");
    std::fs::write(&short, gbk.encode("中文").unwrap()).unwrap();
    let properties = dir.join("app.properties");
    std::fs::write(&properties, "hi=\\u4F60\n").unwrap();

    let mut editor = Editor::default();
    for (path, encoding, text) in [
        (&short, gbk, "中文"),
        (&properties, Encoding::Utf8, "hi=\\u4F60\n"),
    ] {
        let index = editor.open_pending(path);
        editor.documents[index].restore_chosen_encoding(encoding);
        assert!(editor.load(index));
        let doc = &editor.documents[index];
        assert_eq!(
            (doc.encoding, doc.chosen_encoding()),
            (encoding, Some(encoding))
        );
        assert_eq!(doc.text_range(0, usize::MAX).unwrap(), text);
    }
    std::fs::remove_dir_all(&dir).unwrap();
}

/// 远端文件的十六进制视图不在调用的线程上等待远端：缺的块交给后台读取，取回后唤醒；文件变化后
/// 重新取回。选中的字节交给后台线程读取。
#[cfg(unix)]
#[test]
fn a_remote_hex_view_fetches_blocks_in_the_background() {
    use std::os::unix::ffi::OsStrExt;
    use std::time::Duration;

    let dir = crate::test_util::scratch("hex-remote");
    let local = dir.join("data.bin");
    std::fs::write(&local, b"MZ\x90\x00").unwrap();
    let target = crate::test_util::loopback("hex-remote");
    let far = winc_backend::virtual_path(&target, local.as_os_str().as_bytes());
    let mut editor = Editor::default();
    let index = editor.open(&far);
    assert!(editor.show_hex(index) && editor.load(index));
    let doc = &mut editor.documents[index];
    let (woke, wakes) = std::sync::mpsc::channel();
    doc.hex.as_ref().unwrap().set_wake(move || {
        let _ = woke.send(());
    });
    let fetched = |doc: &Document, expected: &[u8]| {
        let view = doc.hex.as_ref().unwrap();
        assert!(view.bytes(0, 16).is_empty());
        wakes.recv_timeout(Duration::from_secs(10)).unwrap();
        assert_eq!(view.bytes(0, 16), expected);
    };
    fetched(doc, b"MZ\x90\x00");

    std::fs::write(&local, b"PK\x03\x04more").unwrap();
    assert!(matches!(
        doc.check_disk(),
        crate::DiskSync::Done(DiskChange::Reloaded)
    ));
    winc_backend::remote::forbid_blocking();
    fetched(doc, b"PK\x03\x04more");

    let view = doc.hex.as_mut().unwrap();
    view.select_all();
    let read = view.fetch_bytes(view.selection()).unwrap();
    let copied = std::thread::spawn(read).join().unwrap().unwrap();
    assert_eq!(copied, b"PK\x03\x04more");
    std::fs::remove_dir_all(&dir).unwrap();
}

/// 大文件从十六进制视图按 UTF-8 切回文本后，文件变化时仍然重新读取，不因为「选过 UTF-8」而按
/// 只能整个读入内存的方式读。
#[test]
fn a_large_file_chosen_as_utf8_still_rereads() {
    let dir = crate::test_util::scratch("hex-large-utf8");
    let path = dir.join("big.log");
    std::fs::write(&path, "a\n".repeat(LARGE_FILE as usize / 2 + 1)).unwrap();
    let mut editor = Editor::default();
    let index = editor.open(&path);
    assert!(editor.show_hex(index) && editor.load(index));
    assert!(editor.documents[index].hex.is_some());
    assert!(editor.show_text(index, Encoding::Utf8) && editor.load(index));
    let doc = &mut editor.documents[index];
    assert!(doc.hex.is_none() && doc.is_large());

    std::fs::write(&path, "b\n".repeat(LARGE_FILE as usize / 2 + 2)).unwrap();
    let crate::DiskSync::Reread(reread) = doc.check_disk() else {
        panic!("应当重新读取");
    };
    doc.apply_reread(reread.read()).unwrap();
    assert!(doc.is_large());
    assert_eq!(
        winc_core::Lines::line_content(doc.text(), 0)
            .slice()
            .to_string(),
        "b"
    );
    std::fs::remove_dir_all(&dir).unwrap();
}

/// 打开时记录的写法：按字面消去 `.` 和 `..`，不解开符号链接。
#[cfg(unix)]
#[test]
fn given_paths_keep_links_and_drop_dots() {
    let path = Path::new("/a/./b/../c/");
    assert_eq!(given_path(path), PathBuf::from("/a/c"));
}

/// 经链接打开的目录：其下的真实路径换回链接的写法；链接指向上级目录时，旁边的目录也换，
/// 链接只指向目录本身时不换。
#[cfg(unix)]
#[test]
fn real_paths_are_respelled_under_the_link() {
    let base = canonical_path(&crate::test_util::scratch("respell"));
    let real = base.join("data/proj");
    std::fs::create_dir_all(&real).unwrap();
    std::fs::create_dir_all(base.join("data/proj.worktrees/feat")).unwrap();
    std::fs::create_dir_all(base.join("work")).unwrap();
    // `alias` 指向上级目录 `data`；`work/proj` 只指向 `data/proj`。
    std::os::unix::fs::symlink(base.join("data"), base.join("alias")).unwrap();
    std::os::unix::fs::symlink(&real, base.join("work/proj")).unwrap();
    let sibling = base.join("data/proj.worktrees/feat");

    let via_parent = base.join("alias/proj");
    assert_eq!(
        respell(&real.join("src"), &via_parent, &real),
        Some(via_parent.join("src"))
    );
    assert_eq!(
        respell(&sibling, &via_parent, &real),
        Some(base.join("alias/proj.worktrees/feat"))
    );
    let via_self = base.join("work/proj");
    assert_eq!(respell(&real, &via_self, &real), Some(via_self.clone()));
    assert_eq!(respell(&sibling, &via_self, &real), None);

    assert!(same_folder(&via_self, &real));
    assert!(!same_folder(&via_self, &sibling));
    let _ = std::fs::remove_dir_all(&base);
}

/// 经链接打开的目录中，文档路径按链接的写法记录，由哪个写法打开都是同一个标签。
#[cfg(unix)]
#[test]
fn documents_in_a_linked_folder_use_the_link() {
    let base = canonical_path(&crate::test_util::scratch("linked-docs"));
    let real = base.join("real");
    std::fs::create_dir_all(&real).unwrap();
    std::fs::write(real.join("a.txt"), "a").unwrap();
    let link = base.join("link");
    std::os::unix::fs::symlink(&real, &link).unwrap();

    let mut editor = Editor::default();
    editor.open_folder(&link).unwrap();
    assert_eq!(editor.root(), Some(link.as_path()));
    let first = editor.open_tab(&real.join("a.txt"));
    let second = editor.open_tab(&link.join("a.txt"));
    assert_eq!(first, second);
    assert_eq!(editor.documents[first].path, Some(link.join("a.txt")));
    let _ = std::fs::remove_dir_all(&base);
}

/// 命令行给出的不存在的文件打开为新文件：空白、可以编辑、按文件名识别语言、沿用
/// `.editorconfig` 的换行风格，磁盘上没有文件；保存时连同不存在的目录一起建出。
#[test]
fn missing_files_from_the_command_line_open_as_new_files() {
    let base = crate::test_util::scratch("new-file");
    std::fs::write(base.join(".editorconfig"), "[*]\nend_of_line = crlf\n").unwrap();
    let path = canonical_path(&base).join("sub/new.rs");

    let mut editor = Editor::default();
    let index = editor.open_tab_or_new(&path);
    assert!(editor.load(index));
    let doc = &mut editor.documents[index];
    assert!(doc.is_new_file() && doc.unsupported.is_none() && !doc.readonly);
    assert!(!doc.is_dirty() && doc.text().rope().is_some_and(|r| r.len_chars() == 0));
    assert_eq!(doc.highlighter.language().id, "rust");
    assert_eq!(doc.line_ending, winc_core::text::LineEnding::CrLf);
    assert!(!doc.deleted_on_disk() && !path.exists());

    doc.execute(Command::Insert("fn main() {}".into()), 10, 4);
    doc.save().unwrap();
    assert_eq!(std::fs::read_to_string(&path).unwrap(), "fn main() {}");
    assert!(!editor.documents[index].is_new_file());

    // 其他入口打开不存在的文件仍是说明原因的占位标签。
    let other = editor.open(&base.join("other.txt"));
    assert!(editor.documents[other].unsupported.is_some());
    // 命令行再给出同一个文件时改为新文件。
    let again = editor.open_tab_or_new(&base.join("other.txt"));
    assert_eq!(again, other);
    assert!(editor.load(again) && editor.documents[again].is_new_file());

    let _ = std::fs::remove_dir_all(&base);
}

/// 路径中间的一段是文件时建不出新文件：命令行给出的路径仍是说明原因的占位标签。
#[cfg(unix)]
#[test]
fn a_path_under_a_file_does_not_open_as_a_new_file() {
    let base = crate::test_util::scratch("new-file-under-file");
    std::fs::write(base.join("a.txt"), "x").unwrap();
    let path = canonical_path(&base).join("a.txt/b.txt");

    let mut editor = Editor::default();
    let index = editor.open_tab_or_new(&path);
    assert!(editor.load(index));
    let doc = &editor.documents[index];
    assert!(doc.unsupported.is_some() && !doc.is_new_file());

    let _ = std::fs::remove_dir_all(&base);
}

/// 读取已经发出之后命令行才给出同一个文件：读好后同样换成新文件。
#[test]
fn a_load_in_flight_still_opens_a_new_file() {
    let base = crate::test_util::scratch("new-file-in-flight");
    let path = canonical_path(&base).join("late.txt");

    let mut editor = Editor::default();
    let index = editor.open_tab(&path);
    let job = editor.begin_load(index).unwrap();
    assert_eq!(editor.open_tab_or_new(&path), index);
    assert_eq!(editor.finish_load(job.run()), Some(index));
    assert!(editor.documents[index].is_new_file());

    let _ = std::fs::remove_dir_all(&base);
}

/// 后台刷新比较内容会调用 [`Editor::replace_diff`]；刷新不是用户滚动，当前段和滚动位置都要留住。
#[test]
fn replacing_a_diff_keeps_the_current_hunk_and_scroll() {
    let language = winc_syntax::detect("a.rs");
    let old = "a\nb\nc\nd\ne\nf\ng\nh\n";
    let new = "A\nb\nc\nd\ne\nf\nG\nh\n";
    let view = || {
        diff_view::DiffView::new(
            diff_view::DiffSide::new("old", old, None, language),
            diff_view::DiffSide::new("new", new, None, language),
        )
    };
    let mut editor = Editor::default();
    let index = editor.show_diff("a.rs", view());
    let id = editor.documents[index].id;
    assert_eq!(
        editor.documents[index].diff.as_deref().unwrap().hunks.len(),
        2
    );
    editor.documents[index].diff.as_deref_mut().unwrap().focus = Some((1, 0.0));

    editor.replace_diff(id, "a.rs", view()).unwrap();

    let doc = &editor.documents[index];
    let view = doc.diff.as_deref().unwrap();
    assert_eq!(view.focus, Some((1, 0.0)));
    assert_eq!(doc.scroll_line, 0.0);
    // 记录的位置与恢复的滚动位置一致，刷新后仍被认作当前段。
    assert_eq!(view.current_hunk(doc.scroll_line), Some(1));
}
