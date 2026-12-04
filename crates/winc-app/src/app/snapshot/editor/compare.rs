//! 当前文档与剪贴板、与已保存的版本比较：打开的差异标签、右侧随文档编辑，以及无法比较时的提示。

use winc_editor::diff_view::DiffView;

use crate::keymap::Action;

use super::*;

/// 测试目录中 `src/main.rs` 的内容（见 `sample_folder`）。
const MAIN: &str = "fn main() {\n    println!(\"hello\");\n}\n";

/// 打开测试目录中的 `src/main.rs`，返回应用和该文档的路径。
fn main_open(name: &str) -> (App, PathBuf) {
    let dir = sample_folder(name);
    let mut app = app_with(&dir, false);
    app.open_path(&dir.join("src/main.rs"));
    let file = app.editor.active().unwrap().path.clone().unwrap();
    (app, file)
}

/// 当前标签的差异视图。
fn active_view(app: &App) -> &DiffView {
    app.editor.active().unwrap().diff.as_deref().unwrap()
}

fn assert_copied_paths(app: &mut App, expected: &Path) {
    assert!(app.run_action(Action::CopyPath));
    assert_eq!(
        app.clipboard.copied.as_deref().map(Path::new),
        Some(expected)
    );
    assert!(app.run_action(Action::CopyRelativePath));
    let relative = expected.strip_prefix(app.editor.root().unwrap()).unwrap();
    assert_eq!(
        app.clipboard.copied.as_deref().map(Path::new),
        Some(relative)
    );
    assert!(app.run_action(Action::CopyActivePath));
    assert_eq!(
        app.clipboard.copied.as_deref().map(Path::new),
        Some(expected)
    );
    assert!(app.run_action(Action::CopyFileName));
    assert_eq!(
        app.clipboard.copied.as_deref().map(std::ffi::OsStr::new),
        expected.file_name()
    );
}

#[test]
fn file_pair_copy_path_uses_the_right_file_from_either_pane() {
    use winc_editor::diff_view::{LEFT, RIGHT};

    let dir = sample_folder("compare-copy-path");
    let mut app = app_with(&dir, false);
    let root = app.editor.root().unwrap();
    let left = root.join("short.rs");
    let right = root.join("src/main.rs");
    std::fs::write(&right, "fn changed() {}\n").unwrap();
    app.compare_files(&left, &right);
    paint(&mut app);
    for side in [LEFT, RIGHT] {
        let parts = app.diff_parts(active_view(&app));
        let point = (parts.panes[side].text.x + 8.0, parts.body.y + 4.0);
        click(&mut app, point);
        assert_eq!(active_view(&app).read_selection.unwrap().side, side);
        assert_copied_paths(&mut app, &right);
    }
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn the_whole_file_is_compared_with_the_clipboard_and_stays_editable() {
    let (mut app, file) = main_open("compare-clipboard");
    let source = app.editor.active().unwrap().id;

    // 剪贴板为空：只提示，不打开标签。
    let tabs = app.editor.documents.len();
    app.run_action(Action::CompareWithClipboard);
    assert_eq!(app.editor.documents.len(), tabs);
    assert_eq!(app.status.message.as_deref(), Some("剪贴板中没有文字"));

    // 内容相同（换行符的写法不同也算相同）：只提示。
    app.clipboard.copied = Some(MAIN.replace('\n', "\r\n"));
    app.run_action(Action::CompareWithClipboard);
    assert_eq!(app.editor.documents.len(), tabs);
    assert_eq!(
        app.status.message.as_deref(),
        Some("「main.rs」与剪贴板中的文字相同")
    );

    // 左侧是剪贴板，右侧连着文档：可以编辑，随文档重新比较。
    app.clipboard.copied = Some(MAIN.replace("hello", "world"));
    app.run_action(Action::CompareWithClipboard);
    let doc = app.editor.active().unwrap();
    assert_eq!(doc.title.as_deref(), Some("剪贴板 ↔ main.rs"));
    let view = active_view(&app);
    assert_eq!(view.old.title, "剪贴板");
    // 本机路径按本机的分隔符显示。
    let relative = Path::new("src").join("main.rs");
    assert_eq!(view.new.title, relative.to_string_lossy());
    assert_eq!(view.new.path.as_deref(), Some(file.as_path()));
    assert!(!view.is_identical());

    let diff = app.editor.active.unwrap();
    let at = app.editor.index_of(source).unwrap();
    app.editor.active = Some(at);
    app.run(Command::Insert("// 新的一行\n".into()));
    app.sync_diff_source(diff);
    app.editor.active = Some(diff);
    assert!(
        active_view(&app)
            .new
            .text
            .to_string()
            .starts_with("// 新的一行")
    );

    // 再比较一次：替换同一个标签，不再新开。
    let tabs = app.editor.documents.len();
    app.editor.active = Some(at);
    app.run_action(Action::CompareWithClipboard);
    assert_eq!(app.editor.documents.len(), tabs);
}

#[test]
fn a_selection_is_compared_with_the_clipboard_as_a_snapshot() {
    let (mut app, _) = main_open("compare-selection");
    let doc = app.editor.active_mut().unwrap();
    let (from, to) = (doc.text().line_start(1), doc.text().line_start(3));
    doc.selection = winc_core::Selection::new(from, to);

    app.clipboard.copied = Some("    println!(\"hello\");\n}\n".into());
    app.run_action(Action::CompareWithClipboard);
    assert_eq!(
        app.status.message.as_deref(),
        Some("所选内容与剪贴板中的文字相同")
    );

    app.clipboard.copied = Some("    println!(\"world\");\n}\n".into());
    app.run_action(Action::CompareWithClipboard);
    let view = active_view(&app);
    assert_eq!(view.new.title, "main.rs 第 2–3 行");
    assert_eq!(view.new.path, None, "选中部分是快照，不连着文档");
    assert_eq!(view.new.text.to_string(), "    println!(\"hello\");\n}\n");
}

#[test]
fn unsaved_changes_are_compared_with_the_saved_version() {
    let (mut app, file) = main_open("compare-saved");

    // 没有修改：与已保存的版本相同。
    app.run_action(Action::CompareWithSaved);
    assert_eq!(
        app.status.message.as_deref(),
        Some("「main.rs」与已保存的版本相同")
    );

    // 有未保存的修改：左侧是磁盘上的内容，右侧连着文档。
    app.run(Command::Insert("// 未保存\n".into()));
    app.run_action(Action::CompareWithSaved);
    let doc = app.editor.active().unwrap();
    assert_eq!(doc.title.as_deref(), Some("已保存的版本 ↔ main.rs"));
    let view = active_view(&app);
    assert_eq!(view.old.title, "已保存的版本");
    assert_eq!(view.old.text.to_string(), MAIN);
    assert_eq!(view.new.path.as_deref(), Some(file.as_path()));

    // 差异标签自己没有可比较的文本。
    app.run_action(Action::CompareWithSaved);
    assert_eq!(
        app.status.message.as_deref(),
        Some("当前标签页中没有可比较的文本")
    );

    // 未命名的文档没有已保存的版本；与剪贴板比较时右侧是快照。
    app.new_file();
    app.run(Command::Insert("草稿".into()));
    app.run_action(Action::CompareWithSaved);
    assert_eq!(
        app.status.message.as_deref(),
        Some("「untitled」尚未保存过")
    );
    app.clipboard.copied = Some("定稿".into());
    app.run_action(Action::CompareWithClipboard);
    assert_eq!(active_view(&app).new.path, None);
}

/// 命令行上的 `--diff`：每对文件开一个差异标签，左侧是第一个文件；内容相同时同样打开并提示；
/// 读不了的一对说明原因，不开标签。
#[test]
fn files_given_with_diff_open_side_by_side() {
    use crate::cli::Diff;
    let dir = sample_folder("compare-cli");
    std::fs::write(dir.join("old.txt"), "a\nb\n").unwrap();
    std::fs::write(dir.join("new.txt"), "a\nc\n").unwrap();
    std::fs::write(dir.join("same.txt"), "a\nb\n").unwrap();
    std::fs::write(dir.join("binary.bin"), [0u8, 1, 2, 0]).unwrap();
    let mut app = app_with(&dir, false);
    let diff = |left: &str, right: &str| Diff {
        left: dir.join(left),
        right: dir.join(right),
    };

    app.open_diffs(&[diff("old.txt", "new.txt")]);
    let doc = app.editor.active().unwrap();
    assert_eq!(doc.title.as_deref(), Some("old.txt ↔ new.txt"));
    assert_eq!(
        (
            active_view(&app).old.title.as_str(),
            active_view(&app).new.title.as_str()
        ),
        ("old.txt", "new.txt")
    );

    app.open_diffs(&[diff("old.txt", "same.txt")]);
    let doc = app.editor.active().unwrap();
    assert_eq!(doc.title.as_deref(), Some("old.txt ↔ same.txt"));
    assert!(active_view(&app).is_identical());
    assert_eq!(
        app.status.message.as_deref(),
        Some("「old.txt」与「same.txt」相同")
    );

    // 同一文件的两种写法都能复制路径，但不能在同一文件的两侧之间转移改动。
    for right in ["old.txt", "src/../old.txt"] {
        app.open_diffs(&[diff("old.txt", right)]);
        assert!(active_view(&app).file_pair.is_none());
        assert!(!app.action_available(Action::DiffCopyToLeft));
        assert!(!app.action_available(Action::DiffCopyToRight));
        assert_copied_paths(&mut app, &dir.join("old.txt"));
    }

    let tabs = app.editor.documents.len();
    app.open_diffs(&[diff("old.txt", "binary.bin")]);
    assert_eq!(app.editor.documents.len(), tabs);
    let notice = app.notices.take_text().unwrap_or_default();
    assert!(notice.contains("binary.bin"), "{notice}");
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn file_comparison_copies_hunks_in_both_directions_as_undoable_edits() {
    use crate::app::DiffTarget;
    use crate::app::input::context_menu::{MenuCommand, MenuEntry, MenuTarget};
    use winc_editor::diff_view::{LEFT, RIGHT};

    let dir = sample_folder("compare-transfer");
    let left = dir.join("left.txt");
    let right = dir.join("right.txt");
    let left_text = "左一\n共同一\n共同行二\n左二\n";
    let right_text = "右一\n共同一\n共同行二\n右二\n";
    std::fs::write(&left, left_text).unwrap();
    std::fs::write(&right, right_text).unwrap();
    let mut app = app_with(&dir, false);
    app.open_path(&right);
    app.run(Command::Insert("未保存\n".into()));
    let right_id = app.editor.active().unwrap().id;

    app.compare_files(&left, &right);
    let compare_id = app.editor.active().unwrap().id;
    assert!(
        active_view(&app)
            .new
            .text
            .to_string()
            .starts_with("未保存\n")
    );
    paint(&mut app);
    let arrow = app
        .hits
        .diff
        .iter()
        .find(|(_, target)| *target == DiffTarget::CopyHunk(1, RIGHT))
        .unwrap()
        .0;
    click(&mut app, (arrow.x + 5.0, arrow.y + 5.0));
    let right_after = format!("未保存\n{}", right_text.replace("右二", "左二"));
    assert_eq!(active_view(&app).new.text.to_string(), right_after);
    assert_eq!(active_view(&app).hunks.len(), 1);

    app.go_to_hunk(0);
    app.open_context_menu(MenuTarget::Diff(compare_id, false), (0.0, 0.0));
    let entries = &app.overlays.context_menu.as_ref().unwrap().entries;
    for command in [MenuCommand::DiffCopyToLeft, MenuCommand::DiffCopyToRight] {
        assert!(
            entries
                .iter()
                .any(|entry| matches!(entry, MenuEntry::Item(c, true) if *c == command))
        );
    }
    app.run_menu_command(MenuCommand::DiffCopyToLeft);
    assert!(active_view(&app).is_identical());
    assert_eq!(app.editor.active().unwrap().id, compare_id);
    let left_index = app
        .editor
        .documents
        .iter()
        .position(|doc| doc.path.as_deref() == Some(left.as_path()))
        .unwrap();
    let left_id = app.editor.documents[left_index].id;
    assert!(app.editor.document(left_id).unwrap().is_dirty());
    assert!(app.editor.document(right_id).unwrap().is_dirty());
    assert_eq!(std::fs::read_to_string(&left).unwrap(), left_text);
    assert_eq!(std::fs::read_to_string(&right).unwrap(), right_text);

    app.activate_tab(left_index);
    app.run(Command::Undo);
    app.activate_tab(app.editor.index_of(compare_id).unwrap());
    paint(&mut app);
    assert_eq!(active_view(&app).side(LEFT).text.to_string(), left_text);
    app.activate_tab(app.editor.index_of(right_id).unwrap());
    app.run(Command::Undo);
    assert_eq!(
        app.editor
            .active()
            .unwrap()
            .text()
            .rope()
            .unwrap()
            .to_string(),
        format!("未保存\n{right_text}")
    );

    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn a_file_changed_after_comparison_is_refreshed_before_copying() {
    let dir = sample_folder("compare-transfer-stale");
    let left = dir.join("left.txt");
    let right = dir.join("right.txt");
    std::fs::write(&left, "左\n").unwrap();
    std::fs::write(&right, "右\n").unwrap();
    let mut app = app_with(&dir, false);
    app.compare_files(&left, &right);
    std::fs::write(&right, "在别处修改\n右\n").unwrap();

    app.go_to_hunk(0);
    assert!(app.run_action(Action::DiffCopyToRight));
    assert_eq!(active_view(&app).new.text.to_string(), "在别处修改\n右\n");
    // 为复制而打开的文件没有改动，复制被拒绝后随即关掉。
    assert!(
        !(app.editor.documents.iter()).any(|doc| doc.path.as_ref() == Some(&right)),
        "复制被拒绝后不应留下目标文件的标签"
    );

    app.go_to_hunk(0);
    assert!(app.run_action(Action::DiffCopyToRight));
    assert!(active_view(&app).is_identical());
    assert_eq!(std::fs::read_to_string(&right).unwrap(), "在别处修改\n右\n");
    std::fs::remove_dir_all(dir).unwrap();
}

/// 两个文件的换行风格不同：复制过去的行沿用目标文件的风格。
#[test]
fn copied_lines_take_the_line_endings_of_the_destination() {
    let dir = sample_folder("compare-transfer-endings");
    let left = dir.join("left.txt");
    let right = dir.join("right.txt");
    std::fs::write(&left, "同\r\n左一\r\n左二\r\n尾\r\n").unwrap();
    std::fs::write(&right, "同\n右\n尾\n").unwrap();
    let mut app = app_with(&dir, false);
    app.compare_files(&left, &right);

    app.go_to_hunk(0);
    assert!(app.run_action(Action::DiffCopyToRight));
    let doc = (app.editor.documents.iter())
        .find(|doc| doc.path.as_ref() == Some(&right))
        .unwrap();
    assert_eq!(
        doc.text().rope().unwrap().to_string(),
        "同\n左一\n左二\n尾\n"
    );
    std::fs::remove_dir_all(dir).unwrap();
}

/// 比较标签中的撤销、重做作用于从这里复制过去的改动；文件之后另有修改时不撤销，提示到文件的
/// 标签中撤销。
#[test]
fn copies_are_undone_and_redone_from_the_comparison() {
    let dir = sample_folder("compare-transfer-undo");
    let left = dir.join("left.txt");
    let right = dir.join("right.txt");
    std::fs::write(&left, "同\n左\n").unwrap();
    std::fs::write(&right, "同\n右\n").unwrap();
    let mut app = app_with(&dir, false);
    app.compare_files(&left, &right);
    let text = |app: &App| {
        let doc = (app.editor.documents.iter())
            .find(|doc| doc.path.as_ref() == Some(&right))
            .unwrap();
        doc.text().rope().unwrap().to_string()
    };

    app.go_to_hunk(0);
    assert!(app.run_action(Action::DiffCopyToRight));
    assert_eq!(text(&app), "同\n左\n");
    assert!(active_view(&app).is_identical());

    assert!(app.run_action(Action::Undo));
    assert_eq!(text(&app), "同\n右\n");
    assert_eq!(active_view(&app).hunks.len(), 1);
    assert!(app.run_action(Action::Redo));
    assert_eq!(text(&app), "同\n左\n");
    assert!(active_view(&app).is_identical());

    // 在文件的标签中又改了一处：比较标签中不再撤销那次复制。
    let compare = app.editor.active.unwrap();
    let index = (app.editor.documents.iter())
        .position(|doc| doc.path.as_ref() == Some(&right))
        .unwrap();
    app.activate_tab(index);
    app.run(Command::Insert("新".into()));
    let edited = text(&app);
    app.activate_tab(compare);
    assert!(app.file_pair_active());
    assert!(app.run_action(Action::Undo));
    assert_eq!(text(&app), edited);
    assert_eq!(
        app.status.message.as_deref(),
        Some("复制之后文件又有修改，请在文件的标签页中撤销")
    );

    std::fs::remove_dir_all(dir).unwrap();
}

/// 比较打开时停在第一处改动：按一次「下一处」直接进入第二处，不必先按一次把第一处标一遍。
#[test]
fn a_comparison_opens_on_the_first_change_and_steps_to_the_second() {
    let dir = sample_folder("compare-step");
    let left = dir.join("left.txt");
    let right = dir.join("right.txt");
    std::fs::write(&left, "一\n二\n三\n四\n五\n六\n").unwrap();
    std::fs::write(&right, "一\n二改\n三\n四\n五\n六改\n").unwrap();
    let mut app = app_with(&dir, false);
    app.compare_files(&left, &right);

    let focus = |app: &App| active_view(app).focus.map(|(hunk, _)| hunk);
    assert_eq!(active_view(&app).hunks.len(), 2);
    assert_eq!(focus(&app), Some(0));
    assert!(app.run_action(Action::NextDifference));
    assert_eq!(focus(&app), Some(1));
    assert!(app.run_action(Action::PreviousDifference));
    assert_eq!(focus(&app), Some(0));

    std::fs::remove_dir_all(dir).unwrap();
}

/// 回归：改动嵌在多层大括号里时，跳转在它上方留出的边距超过三行，按视口第四行找不到它；
/// 焦点丢失（例如在差异里点过鼠标）后按「下一处」仍应进入下一处，而不是把当前段重新标一遍。
#[test]
fn a_deeply_nested_change_still_steps_forward_after_focus_is_lost() {
    let dir = sample_folder("compare-step-margin");
    let left = dir.join("left.rs");
    let right = dir.join("right.rs");
    let body: String = (0..20)
        .map(|i| format!("                work{i}();\n"))
        .collect();
    let old = format!(
        "impl App {{\n    fn a() {{\n        if ready {{\n            for i in 0..3 {{\n\
         \x20               if i > 0 {{\n                    old();\n{body}                }}\n\
         \x20           }}\n        }}\n    }}\n    fn c() {{\n        two();\n    }}\n}}\n"
    );
    let new = old
        .replace("old();", "fresh();")
        .replace("two();", "three();");
    std::fs::write(&left, &old).unwrap();
    std::fs::write(&right, &new).unwrap();
    let mut app = app_with(&dir, false);
    app.compare_files(&left, &right);

    let focus = |app: &App| active_view(app).focus.map(|(hunk, _)| hunk);
    assert_eq!(active_view(&app).hunks.len(), 2);
    assert_eq!(focus(&app), Some(0));
    // 第一处改动嵌在多层大括号里，跳转后它仍在视口第四行之下。
    let index = app.editor.active.unwrap();
    let pos = active_view(&app).hunk_pos(0);
    let scroll = app.editor.documents[index].scroll_line;
    assert!(pos - scroll > 3.0, "边距 {} 应超过三行", pos - scroll);
    // 焦点丢失时滚动位置不变，此时按「下一处」应直接进入第二处。
    if let Some(view) = app.editor.documents[index].diff.as_deref_mut() {
        view.focus = None;
    }
    app.jump_difference(true);
    assert_eq!(focus(&app), Some(1));

    std::fs::remove_dir_all(dir).unwrap();
}
