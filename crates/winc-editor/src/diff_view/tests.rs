//! `diff_view` 模块的测试：两侧各自排列的显示行、滚动位置与显示行的换算、长段折叠与展开、
//! 逐词标记，以及重新比较后沿用的状态。

use super::*;

mod wrap;

fn view(old: &str, new: &str) -> DiffView {
    let language = winc_syntax::detect("a.rs");
    DiffView::new(
        DiffSide::new("old", old, None, language),
        DiffSide::new("new", new, None, language),
    )
}

fn numbered(n: usize) -> String {
    (0..n).map(|i| format!("line {i}\n")).collect()
}

#[test]
fn a_missing_side_is_shown_in_one_column() {
    // 新增或删除的文件只有一侧有版本：像 GoLand 一样整份显示，不做左右对比。
    let language = winc_syntax::detect("a.rs");
    let added = DiffView::new(
        DiffSide::new("HEAD", "", None, language).with_missing(true),
        DiffSide::new("工作区", "fn main() {}\n", None, language),
    );
    assert!(added.missing_side());
    assert!(added.is_unified());

    // 设置里切回并排也不改：没有另一侧可对比。
    let mut added = added;
    added.set_unified(false);
    assert!(added.is_unified());

    // 两侧都在的文件照旧跟随设置，默认并排。
    let both = view("a\n", "b\n");
    assert!(!both.missing_side());
    assert!(!both.is_unified());
}

#[test]
fn a_refresh_keeps_the_hunk_that_was_being_stepped() {
    // 后台刷新比较内容会重建视图；把正在看的段带过去，否则按键会在第 1、2 段之间打转。
    let old = "a\nb\nc\nd\ne\nf\ng\nh\n";
    let new = "A\nb\nc\nd\ne\nf\nG\nh\n";
    let mut before = view(old, new);
    assert_eq!(before.hunks.len(), 2);
    before.focus = Some((1, 0.0));

    let mut after = view(old, new);
    after.inherit(&before);
    assert_eq!(after.focus, Some((1, 0.0)));

    // 段数变少时钳到最后一��，也不丢回第一段。
    let mut shorter = view(old, "A\nb\nc\nd\ne\nf\ng\nh\n");
    shorter.inherit(&before);
    assert_eq!(shorter.focus, Some((0, 0.0)));
}

fn line(line: usize, hunk: Option<usize>) -> SideRow {
    SideRow::Line {
        line,
        hunk,
        part: 0,
    }
}

#[test]
fn a_long_deletion_in_the_middle_is_scrolled_through_line_by_line() {
    // 工作区删除了 HEAD 的第 30 至 79 行：滚动位置为该段保留 50 行，滚过该段时左侧逐行移动，
    // 右侧停在删除处不动。
    let old = numbered(100);
    let new: String = old
        .lines()
        .enumerate()
        .filter(|(i, _)| !(30..80).contains(i))
        .map(|(_, l)| format!("{l}\n"))
        .collect();
    let mut v = view(&old, &new);
    v.set_collapse(false, 0);
    assert_eq!(v.row_count(), 50);
    assert_eq!(v.scroll_rows(), 100);
    assert_eq!(v.hunk_span(0), 30.0..80.0);

    // 可见 20 行。
    let at = |side, pos| v.side_scroll(side, pos, 20.0);
    // 对齐点（视图中间）位于删除的段内：左侧每次移动一行，右侧不动。
    assert!((at(LEFT, 41.0) - at(LEFT, 40.0) - 1.0).abs() < 0.01);
    assert_eq!(at(RIGHT, 40.0), at(RIGHT, 41.0));
    assert!((at(RIGHT, 40.0) - 20.0).abs() < 0.01, "{}", at(RIGHT, 40.0));
    // 越过该段后两侧恢复逐行对应，右侧比左侧少 50 行。
    assert!((at(RIGHT, 90.0) - 40.0).abs() < 0.01);
    assert!((at(LEFT, 90.0) - 90.0).abs() < 0.01);
    // 逆向换算：右侧的删除点对应该段的开头，左侧的行与滚动位置一一对应。
    assert_eq!(v.pos_of(RIGHT, 30.0), 30.0);
    assert_eq!(v.pos_of(RIGHT, 40.0), 90.0);
    assert_eq!(v.pos_of(LEFT, 55.0), 55.0);
    // 屏幕第四行位于删除的段内，当前改动为该段。
    assert_eq!(v.current_hunk(40.0), Some(0));
}

#[test]
#[allow(clippy::single_range_in_vec_init)]
fn long_unchanged_runs_fold_and_expand() {
    let old = numbered(40);
    let new = old.replace("line 20\n", "line twenty\n");
    let mut v = view(&old, &new);
    // 开头折叠 0..16、显示 16..20；改动一行；结尾显示 21..25、折叠 25..40。
    assert_eq!(
        v.rows[RIGHT][0],
        SideRow::Fold {
            gap: 0,
            lines: 0..16
        }
    );
    assert_eq!(v.row_count(), 1 + CONTEXT + 1 + CONTEXT + 1);
    assert_eq!(v.hunk_rows[RIGHT], [1 + CONTEXT..2 + CONTEXT]);

    v.expand(0);
    assert_eq!(v.rows[RIGHT][0], line(0, None));
    assert_eq!(v.hunk_rows[RIGHT], [20..21]);

    let row = v.set_collapse(false, 20);
    assert_eq!(v.row_count(), 40);
    assert_eq!(row, 20);
    assert!(!v.collapses());
}

#[test]
fn expanded_runs_fold_again_one_by_one_or_all_at_once() {
    let old = numbered(40);
    let new = old.replace("line 20\n", "line twenty\n");
    let mut v = view(&old, &new);
    let folded = v.row_count();
    assert!(v.open_folds.is_empty());
    assert_eq!(v.gap_of(RIGHT, 3), Some(0));
    assert_eq!(v.gap_of(RIGHT, 20), None, "改动中的行不属于未改动的段");
    assert_eq!(v.gap_of(LEFT, 30), Some(1));

    // 展开第二段：收起标记位于重新折叠后第一个隐藏的行（第 25 行）。
    v.expand(1);
    assert!(v.is_open(1) && !v.is_open(0));
    let (gap, row) = v.open_folds[0];
    assert_eq!(gap, 1);
    assert_eq!(v.rows[RIGHT][row], line(25, None));

    // 重新折叠该段：显示行恢复原状，顶部的行保持不动。
    assert_eq!(v.fold(1, 0), 0);
    assert_eq!(v.row_count(), folded);
    assert!(v.open_folds.is_empty());

    // 全部展开后各段都可以重新折叠；全部折叠回到最初的状态。
    v.unfold_all(0);
    assert_eq!(v.row_count(), 40);
    assert!(v.is_open(0) && v.is_open(1) && v.collapses());
    v.fold_all(0);
    assert_eq!(v.row_count(), folded);

    // 关闭折叠时全部显示，没有可以重新折叠的段。
    v.set_collapse(false, 0);
    assert_eq!(v.row_count(), 40);
    assert!(v.open_folds.is_empty());
}

#[test]
fn navigation_walks_hunks_in_order() {
    let old = numbered(30);
    let new = old
        .replace("line 2\n", "two\n")
        .replace("line 25\n", "twenty-five\n");
    let v = view(&old, &new);
    let first = v.next_hunk(0).unwrap();
    let second = v.next_hunk(first).unwrap();
    assert_eq!(v.next_hunk(second), None);
    assert_eq!(v.previous_hunk(second), Some(first));
    assert_eq!(v.previous_hunk(first), None);
    assert_eq!(v.hunk_at(second), Some(1));
}

#[test]
fn left_side_follows_the_right_around_hunks() {
    // 右侧在第 10 行处插入 20 行。
    let old = numbered(60);
    let mut new = String::new();
    for (i, l) in old.lines().enumerate() {
        if i == 10 {
            new.push_str(&"added\n".repeat(20));
        }
        new.push_str(l);
        new.push('\n');
    }
    let mut v = view(&old, &new);
    v.set_collapse(false, 0);
    // 改动之前两侧相同；滚过插入的段时左侧停在插入点；之后左侧比右侧少 20 行。
    assert_eq!(v.left_scroll(0.0, 10.0), 0.0);
    assert_eq!(v.left_scroll(2.0, 10.0), 2.0);
    assert_eq!(v.left_scroll(10.0, 10.0), 5.0);
    assert_eq!(v.left_scroll(40.0, 10.0), 20.0);
}

#[test]
fn pinned_lines_follow_edits_above_them() {
    let old = numbered(80);
    let changed = old
        .replace("line 5\n", "five\n")
        .replace("line 75\n", "seventy-five\n");
    let mut v = view(&old, &changed);
    v.pin_new(40..41);
    // 在上方插入两行：固定显示的行随之下移两行，仍然保持显示。
    let added = changed.replace("line 10\n", "line 10\nnew a\nnew b\n");
    v.set_new_text(Rope::from_str(&added));
    let row = v.row_of_new(42);
    assert_eq!(v.line_at(RIGHT, row), Some(42));
    assert!(matches!(
        v.rows[RIGHT][row + CONTEXT + 1],
        SideRow::Fold { .. }
    ));
}

#[test]
fn identical_texts_have_no_hunks_and_no_folds() {
    let text = numbered(50);
    let v = view(&text, &text);
    assert!(v.is_identical());
    assert_eq!(v.row_count(), 50);
}

#[test]
fn files_without_a_trailing_newline_line_up() {
    let v = view("a\nb", "a\nc");
    assert_eq!(v.row_count(), 2);
    assert_eq!(v.hunks.len(), 1);
}

#[test]
fn editing_the_right_side_rediffs_and_maps_lines() {
    let old = numbered(40);
    let mut v = view(&old, &old.replace("line 20\n", "line twenty\n"));
    assert_eq!(v.hunks.len(), 1);
    // 右侧第 2 行位于开头的折叠内，展开后才显示。
    assert!(matches!(
        v.rows[RIGHT][v.row_of_new(2)],
        SideRow::Fold { .. }
    ));
    v.reveal_line(RIGHT, 2);
    assert_eq!(v.line_at(RIGHT, v.row_of_new(2)), Some(2));

    // 还原后两侧相同。
    v.set_new_text(Rope::from_str(&old));
    assert!(v.is_identical());
    // 修改另一处。
    v.set_new_text(Rope::from_str(&old.replace("line 3\n", "line three\n")));
    assert_eq!(v.hunks.len(), 1);
    assert_eq!(v.hunks[0].new, 3..4);
    assert_eq!(v.old_lines(0), "line 3\n");
}

#[test]
fn comparing_elsewhere_then_applying_matches_comparing_in_place() {
    let old = numbered(50);
    let new = old.replace("line 3\n", "three\n").replace("line 40\n", "");
    let mut a = view(&old, &old);
    let mut b = view(&old, &old);
    a.set_new_text(Rope::from_str(&new));
    let compared = Compared::new(&b.old.text, &Rope::from_str(&new));
    b.apply(Rope::from_str(&new), compared);
    assert_eq!(
        (a.hunks.clone(), a.keys.clone()),
        (b.hunks.clone(), b.keys.clone())
    );
    assert_eq!(a.rows, b.rows);
    // 只读一侧的选区：读取选中的文本。
    let range = (b.old.text.line_to_char(2), b.old.text.line_to_char(4));
    b.read_selection = Some(ReadSelection { side: LEFT, range });
    assert_eq!(b.read_selected().as_deref(), Some("line 2\nline 3\n"));
    let range = (b.new.text.line_to_char(0), b.new.text.line_to_char(1));
    b.read_selection = Some(ReadSelection { side: RIGHT, range });
    assert_eq!(b.read_selected(), Some(b.new.text.line(0).to_string()));
    // 光标位于选区的终点；没有选中内容时同样有光标。
    assert_eq!(b.read_caret(), Some((RIGHT, range.1)));
    b.read_selection = Some(ReadSelection {
        side: RIGHT,
        range: (range.0, range.0),
    });
    assert_eq!(b.read_selected(), None);
    assert_eq!(b.read_caret(), Some((RIGHT, range.0)));
}

#[test]
fn first_difference_counts_lines_across_chunks() {
    let a = Rope::from_str(&"汉字\n".repeat(2000));
    let mut b = a.clone();
    b.insert(a.line_to_char(1500) + 1, "x");
    assert_eq!(first_difference(&a, &b), 1500);
    assert_eq!(first_difference(&a, &a.clone()), a.len_lines() - 1);
}

mod measure {
    //! 重新比较的耗时测量：右侧每修改一个字符即重新比较一次。

    use super::*;

    /// 测量右侧修改一个字符后重新比较的耗时。
    ///
    /// `cargo test -p winc-editor measure_rediff -- --ignored --nocapture`
    #[test]
    #[ignore]
    fn measure_rediff() {
        let language = winc_syntax::detect("a.rs");
        for n in [2_000, 10_000, 50_000] {
            let old: String = (0..n)
                .map(|i| format!("    let value_{i} = compute(value_{i}, \"text {i}\");\n"))
                .collect();
            let mut new = old.replace("value_7 ", "value_seven ");
            new = new.replace("value_1500 ", "value_x ");
            let mut v = DiffView::new(
                DiffSide::new("a", &old, None, language),
                DiffSide::new("b", &new, None, language),
            );
            let mut rope = Rope::from_str(&new);
            let start = std::time::Instant::now();
            for i in 0..20 {
                rope.insert(
                    rope.line_to_char(n / 2) + 4,
                    if i % 2 == 0 { "x" } else { "y" },
                );
                v.set_new_text(rope.clone());
            }
            eprintln!("{n} 行：{:?} / 次", start.elapsed() / 20);
        }
    }
}

#[test]
fn the_unified_layout_lists_old_rows_before_new_rows() {
    let old = "same\nold 1\nold 2\nsame\ngone\nsame\n";
    let new = "same\nnew 1\nsame\nsame\nadded\n";
    let mut v = view(old, new);
    v.set_unified(true);
    assert!(v.is_unified());
    let rows: Vec<_> = (0..v.scroll_rows())
        .map(|i| v.unified_row(i).unwrap())
        .collect();
    assert_eq!(v.unified_row(rows.len()), None);
    // 每一行只出现一次，两侧各自按顺序排列；改动中左侧的行排在右侧的行之前。
    for side in [LEFT, RIGHT] {
        let of_side: Vec<_> = rows.iter().filter(|r| r.0 == side).map(|r| r.1).collect();
        assert!(of_side.windows(2).all(|w| w[0] < w[1]), "{of_side:?}");
    }
    let first = &v.hunk_rows;
    let at = v.hunk_pos(0) as usize;
    let old_rows = first[LEFT][0].len();
    assert_eq!(rows[at], (LEFT, first[LEFT][0].start));
    assert_eq!(rows[at + old_rows], (RIGHT, first[RIGHT][0].start));
    // 未改动的行计入右侧，只显示一次：总行数为右侧的行数加上左侧改动中的行数。
    let changed: usize = first[LEFT].iter().map(|r| r.len()).sum();
    assert_eq!(rows.len(), v.rows[RIGHT].len() + changed);

    // 滚动位置与显示行可以互相换算。
    let map = v.unified_map();
    for (index, &(side, row)) in rows.iter().enumerate() {
        assert_eq!(v.pos_of(side, row as f64), index as f64, "{side} {row}");
        assert_eq!(map.pos_of(side, row as f64), index as f64, "{side} {row}");
        assert_eq!(v.row_at(side, index as f64), row as f64, "{side} {row}");
        assert_eq!(v.row_under(side, 0.0, 10.0, index as f64), row);
    }

    // 切换回并排显示后排列恢复原状。
    let side_by_side = view(old, new);
    v.set_unified(false);
    assert_eq!(v.scroll_rows(), side_by_side.scroll_rows());
    assert_eq!(v.rows, side_by_side.rows);
}
