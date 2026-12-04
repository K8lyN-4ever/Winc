//! 在差异视图中编辑与移动光标的测试。

use super::*;

#[test]
fn diff_text_clicks_and_cursors_work_like_the_editor() {
    use crate::app::diff::DIFF_TEXT_PAD;
    use crate::app::input::context_menu::{MenuCommand, MenuTarget};
    use winc_editor::diff_view::LEFT;
    use winit::keyboard::ModifiersState;

    let dir = search_folder("git-diff-clicks");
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
    paint(&mut app);
    // 第 `side` 侧第 `line` 行（从 0 起）第 `col` 列的窗口坐标；`gutter` 为真时取该行行号处的坐标。
    let at = |app: &App, side: usize, line: usize, col: usize, gutter: bool| {
        let view = app.editor.active().unwrap().diff.as_deref().unwrap();
        let parts = app.diff_parts(view);
        let row = view.rows[side]
            .iter()
            .position(|r| matches!(r, SideRow::Line { line: l, .. } if *l == line))
            .unwrap();
        let lh = app.fonts.line_height;
        let pane = parts.panes[side];
        let x = if gutter {
            pane.gutter.x + pane.gutter.w / 2.0
        } else {
            pane.text.x + DIFF_TEXT_PAD + (col as f32 + 0.3) * app.metrics.cell
        };
        (x, parts.body.y + (row as f32 + 0.5) * lh)
    };
    let source = |app: &App| {
        app.editor
            .documents
            .iter()
            .position(|d| d.path.as_deref() == Some(file.as_path()))
            .unwrap()
    };
    let selected = |app: &App| {
        let doc = &app.editor.documents[source(app)];
        doc.text_range(doc.selection.from(), doc.selection.to())
            .unwrap_or_default()
    };
    // 按下、松开，按住期间鼠标轻微抖动（横向移动一个像素）。
    let press = |app: &mut App, (x, y): (f32, f32)| {
        app.on_mouse_move(x, y);
        app.on_mouse_down(MouseButton::Left);
        app.on_mouse_move(x + 1.0, y);
        app.on_mouse_up(MouseButton::Left);
    };

    // 右侧：双击选词、三击选行，按住期间轻微抖动也不会缩小选区。
    let word = at(&app, RIGHT, 5, 6, false);
    press(&mut app, word);
    press(&mut app, word);
    assert_eq!(selected(&app), "value_5");
    press(&mut app, word);
    assert_eq!(selected(&app), "let value_5 = 500;\n");

    // 点击行号选中整行，拖到下一行的行号选中两行。
    app.pointer.last_click = None;
    let (x, y) = at(&app, RIGHT, 6, 0, true);
    app.on_mouse_move(x, y);
    app.on_mouse_down(MouseButton::Left);
    let (x, y) = at(&app, RIGHT, 7, 0, true);
    app.on_mouse_move(x, y);
    app.on_mouse_up(MouseButton::Left);
    assert_eq!(selected(&app), "let value_6 = 6;\nlet value_7 = 7;\n");

    // ⌥ 单击再添加一个光标，键入的字符出现在两处；Esc 先移除多余的光标，再移除右侧的光标。
    app.pointer.last_click = None;
    let point = at(&app, RIGHT, 6, 0, false);
    click(&mut app, point);
    app.pointer.modifiers = ModifiersState::ALT;
    let point = at(&app, RIGHT, 7, 0, false);
    click(&mut app, point);
    app.pointer.modifiers = ModifiersState::empty();
    assert_eq!(app.editor.documents[source(&app)].selections().0.len(), 2);
    assert!(app.diff_edit_text("X"));
    let text = app.editor.documents[source(&app)]
        .text()
        .rope()
        .unwrap()
        .to_string();
    assert!(text.contains("Xlet value_6 = 6;\nXlet value_7"), "{text}");
    assert!(app.run_action(Action::RemoveSecondaryCursors));
    assert_eq!(app.editor.documents[source(&app)].selections().0.len(), 1);
    assert!(app.run_action(Action::Undo));
    assert!(
        app.editor
            .active()
            .unwrap()
            .diff
            .as_deref()
            .unwrap()
            .editing
    );

    // ⌘D：再选中下一处同样的词。
    app.pointer.last_click = None;
    let word = at(&app, RIGHT, 8, 1, false);
    press(&mut app, word);
    press(&mut app, word);
    assert_eq!(selected(&app), "let");
    assert!(app.run_action(Action::AddNextOccurrence));
    assert_eq!(app.editor.documents[source(&app)].selections().0.len(), 2);
    assert!(app.run_action(Action::RemoveSecondaryCursors));

    // 右键：右侧有剪切、复制、粘贴，光标在改动上时可以回滚该处。
    let point = at(&app, RIGHT, 5, 2, false);
    right_click(&mut app, point);
    assert!(matches!(
        app.overlays.context_menu.as_ref().unwrap().target,
        MenuTarget::Diff(_, true)
    ));
    let commands = menu_commands(&app);
    assert!(commands.contains(&(MenuCommand::Paste, true)));
    assert!(commands.contains(&(MenuCommand::GitRevertHunk, true)));
    let point = at(&app, RIGHT, 8, 2, false);
    right_click(&mut app, point);
    assert!(menu_commands(&app).contains(&(MenuCommand::GitRevertHunk, false)));

    // 左侧：双击选词，点击行号选中整行，右键菜单只有复制。先关闭已打开的菜单：菜单打开时，
    // 点击菜单外只关闭菜单。
    app.dismiss_popup();
    app.pointer.last_click = None;
    let word = at(&app, LEFT, 5, 6, false);
    press(&mut app, word);
    press(&mut app, word);
    let view = app.editor.active().unwrap().diff.as_deref().unwrap();
    assert!(!view.editing);
    assert_eq!(view.read_selected().unwrap(), "value_5");
    app.pointer.last_click = None;
    let point = at(&app, LEFT, 9, 0, true);
    click(&mut app, point);
    let view = app.editor.active().unwrap().diff.as_deref().unwrap();
    assert_eq!(view.read_selected().unwrap(), "let value_9 = 9;\n");
    let point = at(&app, LEFT, 9, 3, false);
    right_click(&mut app, point);
    // 左侧只读：复制，以及开关这一侧的逐行追溯。
    let menu = [(MenuCommand::Copy, true), (MenuCommand::ToggleBlame, true)];
    assert_eq!(menu_commands(&app), menu);
    let view = app.editor.active().unwrap().diff.as_deref().unwrap();
    assert_eq!(view.read_selected().unwrap(), "let value_9 = 9;\n");
}

#[test]
fn the_inline_layout_can_be_toggled_and_edits_only_new_lines() {
    use winc_editor::diff_view::{LEFT, RIGHT};

    let dir = search_folder("git-diff-inline");
    if !long_repo(&dir) {
        return;
    }
    std::fs::remove_file(dir.join("src/new.rs")).unwrap();
    let main = winc_editor::canonical_path(&dir.join("src/main.rs"));
    let mut app = app_with(&main, false);
    app.settings_toggle(Setting::GitModule);
    if git_unusable(&app) {
        return;
    }
    app.git_refresh();
    app.fetch_changes(&main, Target::Open);
    paint(&mut app);
    let view = |app: &App| {
        let doc = app.editor.active().unwrap();
        (doc.scroll_line, doc.diff.as_deref().unwrap().is_unified())
    };
    assert!(!view(&app).1);
    assert!(!app.switch_on(Setting::DiffInline));
    let layout = app.hits.diff.iter().any(|(_, t)| *t == DiffTarget::Layout);
    assert!(layout);

    // 切换：修改的是设置，文字区占满整个宽度，两侧共用一个文字区。
    assert!(app.run_action(Action::ToggleDiffLayout));
    assert!(view(&app).1);
    assert_eq!(app.config.diff_inline, Some(true));
    assert!(app.editor.diff_unified);
    let parts = |app: &App| {
        let doc = app.editor.active().unwrap();
        app.diff_parts(doc.diff.as_deref().unwrap())
    };
    let inline = parts(&app);
    assert_eq!(inline.panes[LEFT].text, inline.panes[RIGHT].text);
    assert!(inline.panes[RIGHT].text.w > app.layout.editor.w * 0.7);
    paint(&mut app);

    // 跳转仍然正常：打开时已在第一处，前进一处再回来；第一处先显示旧行，其后是新行。
    assert!(app.run_action(Action::NextDifference));
    assert!(app.run_action(Action::PreviousDifference));
    paint(&mut app);
    let doc = app.editor.active().unwrap();
    let diff = doc.diff.as_deref().unwrap();
    assert_eq!(diff.focus.map(|f| f.0), Some(0));
    let start = diff.hunk_pos(0) as usize;
    assert_eq!(diff.unified_row(start).map(|r| r.0), Some(LEFT));
    assert_eq!(diff.unified_row(start + 1).map(|r| r.0), Some(RIGHT));

    // 第 `index` 个显示行的窗口坐标。
    let at = |app: &App, index: usize, col: usize| {
        let doc = app.editor.active().unwrap();
        let parts = parts(app);
        let y =
            parts.body.y + ((index as f64 - doc.scroll_line) as f32 + 0.5) * app.fonts.line_height;
        let x = parts.panes[RIGHT].text.x
            + crate::app::diff::DIFF_TEXT_PAD
            + app.metrics.cell * col as f32;
        (x, y)
    };
    // 点击旧行：只读，光标位于左侧。
    let old = at(&app, start, 4);
    assert!(!app.over_diff_editable(old.0, old.1));
    assert!(app.over_diff_text(old.0, old.1));
    click(&mut app, old);
    let diff = app.editor.active().unwrap().diff.as_deref().unwrap();
    assert!(!diff.editing);
    assert_eq!(diff.read_caret().map(|c| c.0), Some(LEFT));
    // 选中、复制的是旧行的内容。
    app.pointer.last_click = None;
    double_click(&mut app, old);
    let diff = app.editor.active().unwrap().diff.as_deref().unwrap();
    assert_eq!(diff.read_selected().as_deref(), Some("value_5"));

    // 点击新行：光标进入右侧的文档，键入的字符写入文件。
    app.pointer.last_click = None;
    let new = at(&app, start + 1, 0);
    assert!(app.over_diff_editable(new.0, new.1));
    click(&mut app, new);
    let diff = app.editor.active().unwrap().diff.as_deref().unwrap();
    assert!(diff.editing);
    assert!(app.diff_edit_text("X"));
    let source = app
        .editor
        .documents
        .iter()
        .find(|d| d.path.as_deref() == Some(&main));
    let text = source.unwrap().text().rope().unwrap().to_string();
    assert!(text.contains("Xlet value_5 = 500;"), "{text}");
    paint(&mut app);
    // 重新比较后仍然是单栏。
    assert!(view(&app).1);

    // 新打开的差异沿用选择；切回并排也沿用。
    app.fetch_changes(&main, Target::Open);
    paint(&mut app);
    assert!(view(&app).1);
    assert!(app.run_action(Action::ToggleDiffLayout));
    assert!(!view(&app).1);
    assert_eq!(app.config.diff_inline, Some(false));
    paint(&mut app);
    assert_eq!(view(&app).0.fract(), 0.0);

    // 设置页的开关、标题栏的按钮改的是同一项，已打开的差异随之更新。
    app.settings_toggle(Setting::DiffInline);
    assert!(view(&app).1);
    app.press_diff(DiffTarget::Layout);
    assert!(!view(&app).1);
    assert!(!app.switch_on(Setting::DiffInline));

    std::fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn typing_at_the_read_caret_opens_the_file_and_edits_there() {
    use crate::app::diff::edits_text;
    use winit::keyboard::{Key, NamedKey};

    let dir = search_folder("git-diff-type");
    if !long_repo(&dir) {
        return;
    }
    let main = winc_editor::canonical_path(&dir.join("src/main.rs"));
    let mut app = app_with(&dir, false);
    app.settings_toggle(Setting::GitModule);
    if git_unusable(&app) {
        return;
    }
    app.git_refresh();
    app.fetch_changes(&main, Target::Open);
    paint(&mut app);
    // 打开时已停在第一处；下一次跳转进入第二处，只读光标随之放在那里。
    assert!(app.run_action(Action::NextDifference));
    let tabs = app.editor.documents.len();
    let id = app.editor.active().unwrap().id;
    let view = app.editor.active().unwrap().diff.as_deref().unwrap();
    assert!(!view.editing);
    assert!(view.read_caret().is_some());

    // 修改文字的键才打开文件，方向键只移动。
    assert!(edits_text(&Key::Named(NamedKey::Backspace)));
    assert!(edits_text(&Key::Named(NamedKey::Enter)));
    assert!(!edits_text(&Key::Named(NamedKey::ArrowDown)));
    assert!(!edits_text(&Key::Named(NamedKey::PageDown)));

    // 输入文字：打开文件但不切换标签，文字写入右侧文档中光标所在的行。
    assert!(app.diff_edit_text("X"));
    assert_eq!(app.editor.documents.len(), tabs + 1);
    assert_eq!(app.editor.active().unwrap().id, id);
    let view = app.editor.active().unwrap().diff.as_deref().unwrap();
    assert!(view.editing);
    assert_eq!(view.read_selection, None);
    let source = app
        .editor
        .documents
        .iter()
        .find(|d| d.path.as_deref() == Some(&main));
    let text = source.unwrap().text().rope().unwrap().to_string();
    assert!(text.contains("Xlet value_51 = 51;"), "{text}");

    std::fs::remove_dir_all(&dir).unwrap();
}
