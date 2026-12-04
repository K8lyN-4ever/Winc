//! 并排差异的测试：两侧的排版、滚动与点击。

use super::*;

#[test]
fn show_changes_opens_a_side_by_side_diff_and_walks_it() {
    let dir = search_folder("git-diff");
    if !long_repo(&dir) {
        return;
    }
    git_in(&dir, &["add", "src/new.rs"]);
    let mut app = app_with(&dir.join("src/main.rs"), false);
    // 模块关闭时该命令不可用。
    assert!(!app.run_action(Action::GitShowChanges));
    app.settings_toggle(Setting::GitModule);
    if git_unusable(&app) {
        return;
    }
    // 再修改一处且不保存：右侧显示编辑器中的内容。
    app.run(winc_editor::Command::Insert("// 新的一行\n".into()));
    assert!(app.run_action(Action::GitShowChanges));

    let doc = app.editor.active().unwrap();
    assert_eq!(doc.title.as_deref(), Some("main.rs · 差异"));
    let view = doc.diff.as_deref().unwrap();
    assert!(view.old.title.starts_with("HEAD · "), "{}", view.old.title);
    assert_eq!(view.new.title, "工作区 · 未保存");
    assert_eq!(view.hunks.len(), 3);
    assert!(!view.old.missing && !view.new.missing);
    assert_eq!(view.stats(), (2, 2));
    assert!(
        view.rows[RIGHT]
            .iter()
            .any(|r| matches!(r, SideRow::Fold { .. }))
    );

    // 绘制一帧后，标题栏的按钮和折叠的行都可以点击。
    paint(&mut app);
    // 「第几处」按跳转到的改动计算：整个差异能在一屏内显示、无需滚动时，同样逐处向下跳转。
    let current = |app: &App| {
        let doc = app.editor.active().unwrap();
        doc.diff.as_deref().unwrap().current_hunk(doc.scroll_line)
    };
    // 打开时位于第一处并已标好：按一次「下一处」直接进入第二处，之后依次向下。
    let focus = |app: &App| {
        let view = app.editor.active().unwrap().diff.as_deref().unwrap();
        view.focus.map(|f| f.0)
    };
    assert_eq!(current(&app), Some(0));
    assert_eq!(focus(&app), Some(0));
    app.press_diff(DiffTarget::Next);
    assert_eq!(current(&app), Some(1));
    assert!(app.run_action(Action::NextDifference));
    assert_eq!(current(&app), Some(2));
    // 到达最后一处后继续向下：第一次只提示，再按一次进入下一个有改动的文件；向回同样需要
    // 按两次，回到该文件的最后一处。
    let title = |app: &App| app.editor.active().unwrap().title.clone().unwrap();
    app.press_diff(DiffTarget::Next);
    assert!(title(&app).starts_with("main.rs"), "{}", title(&app));
    let hint = app.status.message.clone().unwrap();
    assert!(hint.starts_with("已是最后一处更改"), "{hint}");
    app.press_diff(DiffTarget::Next);
    assert!(!title(&app).starts_with("main.rs"), "{}", title(&app));
    assert!(app.run_action(Action::PreviousDifference));
    assert!(app.run_action(Action::PreviousDifference));
    assert!(title(&app).starts_with("main.rs"), "{}", title(&app));
    assert_eq!(current(&app), Some(2));
    assert!(app.run_action(Action::PreviousDifference));
    assert_eq!(current(&app), Some(1));

    paint(&mut app);
    let fold = app
        .hits
        .diff
        .iter()
        .find(|(_, t)| matches!(t, DiffTarget::Fold(_)))
        .map(|(r, _)| *r);
    if let Some(rect) = fold {
        let before = app
            .editor
            .active()
            .unwrap()
            .diff
            .as_deref()
            .unwrap()
            .row_count();
        click(&mut app, (rect.x + rect.w / 2.0, rect.y + rect.h / 2.0));
        let after = app
            .editor
            .active()
            .unwrap()
            .diff
            .as_deref()
            .unwrap()
            .row_count();
        assert!(after > before);
    }
    app.press_diff(DiffTarget::Collapse);
    let view = app.editor.active().unwrap().diff.as_deref().unwrap();
    assert!(!view.collapses());
    assert!(
        !view.rows[RIGHT]
            .iter()
            .any(|r| matches!(r, SideRow::Fold { .. }))
    );
    // 差异标签只读，编辑命令不修改任何内容。
    app.run(winc_editor::Command::Insert("x".into()));
    paint(&mut app);

    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn diff_right_side_edits_the_file_and_takes_hunks_from_the_left() {
    let dir = search_folder("git-diff-edit");
    if !long_repo(&dir) {
        return;
    }
    let file = winc_editor::canonical_path(&dir.join("src/main.rs"));
    let mut app = app_with(&dir, false);
    app.settings_toggle(Setting::GitModule);
    if git_unusable(&app) {
        return;
    }
    app.fetch_changes(&file, Target::Open);
    let tabs = app.editor.documents.len();
    assert_eq!(
        app.editor
            .active()
            .unwrap()
            .diff
            .as_deref()
            .unwrap()
            .hunks
            .len(),
        2
    );

    // 文件未打开：「»」直接修改磁盘上的文件，不新开标签。
    paint(&mut app);
    assert!(
        app.hits
            .diff
            .iter()
            .any(|(_, t)| *t == DiffTarget::Revert(0))
    );
    app.press_diff(DiffTarget::Revert(0));
    assert_eq!(app.editor.documents.len(), tabs);
    let disk = std::fs::read_to_string(&file).unwrap();
    assert!(disk.contains("let value_5 = 5;\n"));
    assert_eq!(
        app.editor
            .active()
            .unwrap()
            .diff
            .as_deref()
            .unwrap()
            .hunks
            .len(),
        1
    );

    // 在右侧点击放置光标：文件在后台打开，差异标签仍是当前标签。
    paint(&mut app);
    let view = app.editor.active().unwrap().diff.as_deref().unwrap();
    let parts = app.diff_parts(view);
    let pane = parts.panes[1];
    let at = (
        pane.text.x + 30.0,
        parts.body.y + app.fonts.line_height * 0.5,
    );
    click(&mut app, at);
    assert_eq!(app.editor.documents.len(), tabs + 1);
    assert!(app.editor.active().unwrap().diff.is_some());
    assert!(
        app.editor
            .active()
            .unwrap()
            .diff
            .as_deref()
            .unwrap()
            .editing
    );

    // 左侧：拖选一段，⌘C 复制；右侧的光标关闭。
    let lh = app.fonts.line_height;
    let left = parts.panes[0].text;
    let from = (left.x + 14.0, parts.body.y + lh * 1.5);
    let to = (left.x + 60.0, parts.body.y + lh * 2.5);
    app.on_mouse_move(from.0, from.1);
    app.on_mouse_down(MouseButton::Left);
    app.on_mouse_move(to.0, to.1);
    app.on_mouse_up(MouseButton::Left);
    let view = app.editor.active().unwrap().diff.as_deref().unwrap();
    assert!(!view.editing);
    let selected = view.read_selected().unwrap();
    assert!(
        selected.contains('\n') && selected.starts_with("et value_"),
        "{selected:?}"
    );
    assert!(app.run_action(Action::Copy));
    assert!(app.run_action(Action::SelectAll));
    let view = app.editor.active().unwrap().diff.as_deref().unwrap();
    assert_eq!(view.read_selected().unwrap(), view.old.text.to_string());
    click(&mut app, at);
    assert!(
        app.editor
            .active()
            .unwrap()
            .diff
            .as_deref()
            .unwrap()
            .read_selection
            .is_none()
    );

    // 键入的字符写入文件，差异随之重新比较；撤销也是文件的撤销。
    assert!(app.diff_edit_text("X"));
    let source = app
        .editor
        .documents
        .iter()
        .find(|d| d.path.as_deref() == Some(file.as_path()))
        .unwrap();
    assert!(source.is_dirty());
    assert!(source.text().rope().unwrap().to_string().contains('X'));
    paint(&mut app);
    let view = app.editor.active().unwrap().diff.as_deref().unwrap();
    assert_eq!(view.hunks.len(), 2);
    assert_eq!(view.new.title, "工作区 · 未保存");
    assert!(app.run_action(Action::Undo));
    paint(&mut app);
    let view = app.editor.active().unwrap().diff.as_deref().unwrap();
    assert_eq!(view.hunks.len(), 1);

    // ⌘F 查找右侧的文件：跳转到的匹配是右侧文档的选区，差异随之滚动到该处；查找条位于
    // 差异的标题栏下方。
    assert!(app.run_action(Action::Find));
    assert!(app.bars.find.open);
    assert!(app.layout.search.y >= app.layout.editor.y + crate::app::diff::DIFF_HEADER);
    app.bars.find.input.set_text("value_55 ");
    app.bars.search.query = "value_55 ".into();
    app.search_changed();
    assert!(app.editor.active().unwrap().diff.is_some());
    let source = app
        .editor
        .documents
        .iter()
        .find(|d| d.path.as_deref() == Some(file.as_path()))
        .unwrap();
    let selected = source.text_range(source.selection.from(), source.selection.to());
    assert_eq!(selected.as_deref(), Some("value_55 "));
    let line = source.text().pos_to_line_col(source.selection.head).0;
    paint(&mut app);
    let view = app.editor.active().unwrap().diff.as_deref().unwrap();
    let row = view.row_of_new(line);
    let scroll = app.editor.active().unwrap().scroll_line as usize;
    assert!(row >= scroll && row < scroll + app.visible_lines());
    app.close_search();

    // 光标不在改动上时「回滚光标处的改动」不生效；移到被删除行的位置再回滚，两侧内容一致。
    assert!(app.run_action(Action::GitRevertChange));
    assert_eq!(
        app.editor
            .active()
            .unwrap()
            .diff
            .as_deref()
            .unwrap()
            .hunks
            .len(),
        1
    );
    let source = app
        .editor
        .documents
        .iter_mut()
        .find(|d| d.path.as_deref() == Some(file.as_path()))
        .unwrap();
    let pos = source.text().line_start(50);
    source.selection = winc_core::Selection::point(pos);
    assert!(app.run_action(Action::GitRevertChange));
    let view = app.editor.active().unwrap().diff.as_deref().unwrap();
    assert!(view.is_identical());

    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn a_read_only_right_side_selects_and_copies_like_the_left() {
    use crate::app::input::context_menu::MenuCommand;
    use winc_editor::diff_view::{DiffSide, DiffView, LEFT, RIGHT};

    let dir = sample_folder("diff-read-only-right");
    let mut app = app_with(&dir.join("short.rs"), false);
    // 从日志打开的差异：两侧都是历史版本，都没有路径。
    let language = winc_syntax::detect("main.rs");
    let side = |text: &str| DiffSide::new("abc1234", text, None, language);
    let view = DiffView::new(
        side("let old = 1;\n"),
        side("let fresh = 2;\nlet more = 3;\n"),
    );
    app.editor.show_diff_in(None, "main.rs", view, None);
    paint(&mut app);

    let at = |app: &App, side: usize, line: usize, col: usize, gutter: bool| {
        let view = app.editor.active().unwrap().diff.as_deref().unwrap();
        let parts = app.diff_parts(view);
        let pane = parts.panes[side];
        let y = parts.body.y + app.fonts.line_height * (line as f32 + 0.5);
        let x = if gutter {
            pane.gutter.x + pane.gutter.w / 2.0
        } else {
            pane.text.x + crate::app::diff::DIFF_TEXT_PAD + app.metrics.cell * col as f32
        };
        (x, y)
    };
    let selected = |app: &App| {
        let view = app.editor.active().unwrap().diff.as_deref().unwrap();
        assert!(!view.editing);
        view.read_selection
            .map(|s| s.side)
            .zip(view.read_selected())
    };

    // 拖选一段。
    let (from, to) = (at(&app, RIGHT, 0, 4, false), at(&app, RIGHT, 0, 9, false));
    app.on_mouse_move(from.0, from.1);
    assert!(app.over_diff_text(from.0, from.1));
    assert!(!app.over_diff_editable(from.0, from.1));
    app.on_mouse_down(MouseButton::Left);
    app.on_mouse_move(to.0, to.1);
    app.on_mouse_up(MouseButton::Left);
    assert_eq!(selected(&app), Some((RIGHT, "fresh".to_owned())));

    // 光标位于拖动终点；选区正常绘制，⌘C 复制右侧的内容。
    let view = app.editor.active().unwrap().diff.as_deref().unwrap();
    assert_eq!(view.read_caret(), Some((RIGHT, 9)));
    paint(&mut app);
    assert!(app.run_action(Action::Copy));
    assert_eq!(app.clipboard.copied.as_deref(), Some("fresh"));

    // ⌘A 选中右侧全部。
    assert!(app.run_action(Action::SelectAll));
    let all = "let fresh = 2;\nlet more = 3;\n".to_owned();
    assert_eq!(selected(&app), Some((RIGHT, all)));
    // 光标落在末尾换行符之后：没有对应的显示行，绘制在最后一行下面。
    paint(&mut app);

    // 点击行号选中整行；右键菜单只有复制，选区保留。
    app.pointer.last_click = None;
    let number = at(&app, RIGHT, 1, 0, true);
    click(&mut app, number);
    let line = "let more = 3;\n".to_owned();
    assert_eq!(selected(&app), Some((RIGHT, line.clone())));
    let inside = at(&app, RIGHT, 1, 3, false);
    right_click(&mut app, inside);
    assert_eq!(menu_commands(&app), vec![(MenuCommand::Copy, true)]);
    assert_eq!(selected(&app), Some((RIGHT, line)));
    app.dismiss_popup();

    // 选区只有一个：双击左侧时选区切换到左侧。
    app.pointer.last_click = None;
    let left = at(&app, LEFT, 0, 4, false);
    double_click(&mut app, left);
    assert_eq!(selected(&app), Some((LEFT, "old".to_owned())));

    // 单击放置光标，没有选中内容；点击其他位置之前光标一直保留。
    app.pointer.last_click = None;
    let spot = at(&app, RIGHT, 1, 4, false);
    click(&mut app, spot);
    let view = app.editor.active().unwrap().diff.as_deref().unwrap();
    assert_eq!(view.read_selected(), None);
    assert_eq!(view.read_caret(), Some((RIGHT, 19)));

    std::fs::remove_dir_all(&dir).unwrap();
}

/// 回归：差异两侧的水平滚动条和折叠的一段上显示箭头，文字上显示文本光标。
#[test]
fn the_text_cursor_leaves_diff_scrollbars_and_folds() {
    use winc_editor::diff_view::{DiffSide, DiffView, LEFT};
    use winit::window::CursorIcon;

    let dir = sample_folder("diff-cursor");
    let mut app = app_with(&dir.join("short.rs"), false);
    // 每行宽 300 列，远超一侧文字区的宽度；两处改动之间未改动的一长段折叠成一行。
    let old: String = (0..30)
        .map(|i| format!("line {i} {}\n", "x".repeat(300)))
        .collect();
    let new = old
        .replacen("line 0 ", "line zero ", 1)
        .replacen("line 29 ", "line end ", 1);
    let language = winc_syntax::detect("long.txt");
    let view = DiffView::new(
        DiffSide::new("old", &old, None, language),
        DiffSide::new("new", &new, None, language),
    );
    app.editor.show_diff("long.txt", view);
    paint(&mut app);

    let (text, fold) = {
        let view = app.editor.active().unwrap().diff.as_deref().unwrap();
        let parts = app.diff_parts(view);
        let row = (view.rows[RIGHT].iter())
            .position(|row| matches!(row, SideRow::Fold { .. }))
            .expect("中间的一长段折叠成一行");
        let x = parts.panes[RIGHT].text.x + 40.0;
        let y = |row: usize| parts.body.y + app.fonts.line_height * (row as f32 + 0.5);
        ((x, y(0)), (x, y(row)))
    };
    let cursor = |app: &mut App, (x, y): (f32, f32)| {
        app.on_mouse_move(x, y);
        app.pointer.cursor_icon
    };
    assert_eq!(cursor(&mut app, text), CursorIcon::Text);
    assert_eq!(cursor(&mut app, fold), CursorIcon::Default);
    let left = app.diff_hscroll().unwrap().tracks[LEFT].expect("左侧有水平滚动条");
    let bar = (left.x + 8.0, left.bottom() - 4.0);
    assert_eq!(cursor(&mut app, bar), CursorIcon::Default);
    let _ = std::fs::remove_dir_all(&dir);
}
