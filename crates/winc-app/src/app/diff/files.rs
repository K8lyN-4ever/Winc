//! 差异导航跨文件的移动：到达首尾后直接切换到相邻的文件。

use super::*;

impl App {
    /// 切换到下一个（`forward`）或上一个文件，从第一处改动开始显示；没有更多文件时给出提示。
    pub(in crate::app) fn step_diff_file(&mut self, forward: bool) {
        if !self.enter_diff_file(forward, false) {
            self.flash(if forward {
                t!("git-no-next-file")
            } else {
                t!("git-no-previous-file")
            });
        }
    }

    /// 打开同一批文件中的下一个（`forward`）或上一个文件，返回是否已打开。
    ///
    /// 差异由储藏、提交历史或日志打开时为同一条储藏、同一提交中的文件，否则为提交视图列出的
    /// 文件，均在当前标签中切换。`last` 为 `true` 时打开后停在最后一处改动，否则停在第一处。
    pub(super) fn enter_diff_file(&mut self, forward: bool, last: bool) -> bool {
        self.diff.land = Some(last);
        let entered = self.step_peek_file(forward)
            || self.step_log_file(forward)
            || self.step_changed_file(forward);
        if !entered {
            self.diff.land = None;
        }
        entered
    }

    /// 切换文件后的差异载入后，按 [`App::enter_diff_file`] 的要求跳转到第一处或最后一处改动。
    pub(in crate::app) fn land_diff_file(&mut self) {
        let Some(last) = self.diff.land.take() else {
            return;
        };
        let hunks = self
            .editor
            .active()
            .and_then(|d| d.diff.as_deref())
            .map_or(0, |v| v.hunks.len());
        if hunks > 0 {
            self.go_to_hunk(if last { hunks - 1 } else { 0 });
        }
    }

    /// 差异载入后已经停在第一处改动时，把它记为当前段。
    ///
    /// 打开差异时滚动到第一处改动；再按一次「下一处」应直接进入第二处，不必先按一次把第一处
    /// 重新标一遍。调用方须保证标签 `index` 已经滚动到第一处改动；已经由
    /// [`App::land_diff_file`] 跳到某一段（切换文件后停在最后一处等）时不覆盖。
    pub(in crate::app) fn mark_first_hunk(&mut self, index: usize) {
        let Some(doc) = self.editor.documents.get_mut(index) else {
            return;
        };
        let scroll = doc.scroll_line;
        if let Some(view) = doc.diff.as_deref_mut()
            && view.focus.is_none()
            && !view.hunks.is_empty()
        {
            view.focus = Some((0, scroll));
        }
    }

    /// 返回视口顶部所在的改动段。
    ///
    /// 视口第四行处或之上的最后一段就是当前段。跳转会在该段上方留出边距，代码嵌套越深固定行
    /// 越高，边距最多 8 行，所以刚跳到的那一段可能落在第四行之下：它的跳转位置正好是当前滚动
    /// 位置时也算当前段。焦点丢失（刷新、点击、编辑之后）时按这里判断，才能接着往下走，而不是
    /// 把当前段再标一遍。视口里一段改动都没有时为 `None`。
    fn hunk_at_view_top(&mut self, index: usize, scroll: f64) -> Option<usize> {
        let scroll = scroll.max(0.0);
        let here = scroll + 3.0;
        let (len, from, first) = {
            let view = self.editor.documents.get(index)?.diff.as_deref()?;
            let from = view.hunk_at_pos(here).unwrap_or(0);
            (view.hunks.len(), from, view.hunk_pos(from))
        };
        if len == 0 {
            return None;
        }
        let mut current = None;
        for hunk in from..len.min(from + 6) {
            // 顶部之下的第一段即使整体落在第四行之下也仍是当前段；其后的段只有跳转位置正好
            // 是当前滚动位置时才算同一处。
            let pinned = hunk == from && first <= here;
            match self.diff_hunk_scroll(index, hunk) {
                Some(top) if pinned || top <= scroll + 0.5 => current = Some(hunk),
                _ => break,
            }
        }
        current
    }

    /// 当前改动之后（`forward`）或之前没有更多改动时，切换到相邻文件。
    ///
    /// 换文件时停在下一个文件的第一处、上一个文件的最后一处；没有更多文件时提示 `none`。
    pub(super) fn cross_diff_file(&mut self, forward: bool, none: &str) {
        if !self.enter_diff_file(forward, !forward) {
            self.flash(none);
        }
    }

    /// 当前差异标签是否可以切换文件：由日志、提交视图、储藏或提交历史打开，或为工作区文件的
    /// Git 差异。
    pub(crate) fn diff_steps_files(&self) -> bool {
        let Some(id) = self.editor.active().map(|d| d.id) else {
            return false;
        };
        let peek = self.git.commit.peek.is_some() && self.git.commit.peek_preview == Some(id);
        peek || self.steps_log_files(id) || self.steps_changed_files(id)
    }

    /// 滚动到下一处（`forward`）或上一处改动。
    ///
    /// 没有更多改动时按 [`App::cross_diff_file`] 切换文件。
    pub(in crate::app) fn jump_difference(&mut self, forward: bool) {
        let Some(index) = self.editor.active else {
            return;
        };
        let Some(doc) = self.editor.documents.get(index) else {
            return;
        };
        let Some(view) = doc.diff.as_deref() else {
            return;
        };
        let scroll = doc.scroll_line;
        let len = view.hunks.len();
        let identical = view.is_identical();
        let path = doc
            .path
            .as_deref()
            .map(|p| p.display().to_string())
            .unwrap_or_default();
        // 焦点记着上一次跳到的段。滚动位置会因固定行边距、末段的钳制和平滑滚动而有小数
        // 差异，不能要求它与记住的位置完全相等，否则每次刷新或点击之后都会退回按视口猜测。
        // 编辑、重新比较改动数变化时焦点才被清掉，此时按视口顶部反查。
        let focused = view.focus.map(|(hunk, _)| hunk).filter(|&hunk| hunk < len);
        let shown = view.focus;
        let current = focused.or_else(|| self.hunk_at_view_top(index, scroll));
        let target = match current {
            Some(current) if forward => Some(current + 1).filter(|&hunk| hunk < len),
            Some(current) => current.checked_sub(1),
            // 视口里还没有改动（第一处改动在视口下方）：下一处就是第一处。
            None if forward => (len > 0).then_some(0),
            None => None,
        };
        match target {
            // 跳转成功，清除上一次「没有更多改动」的提示。
            Some(hunk) => {
                self.diff_step_note(&format!(
                    "step forward={forward} doc={path} scroll={scroll} hunks={len} \
                     focus={shown:?} current={current:?} -> {hunk}"
                ));
                self.clear_flash();
                self.go_to_hunk(hunk);
            }
            None => {
                self.diff_step_note(&format!(
                    "step forward={forward} doc={path} scroll={scroll} hunks={len} \
                     focus={shown:?} current={current:?} -> cross"
                ));
                let message = if identical {
                    t!("git-diff-identical-sides")
                } else if forward {
                    t!("git-change-no-next")
                } else {
                    t!("git-change-no-previous")
                };
                self.cross_diff_file(forward, message);
            }
        }
    }

    /// 把一次差异导航的判断结果追加到 `%LOCALAPPDATA%\winc\diff-step.log`。
    ///
    /// 只在按键时写一行，用于在 GUI 里复现「切不了文件」后直接看现场；写入失败时忽略。
    #[allow(
        clippy::disallowed_methods,
        reason = "本机诊断日志：桌面进程直接写本地文件，不经过远端的 winc_backend::fs"
    )]
    pub(in crate::app) fn diff_step_note(&self, line: &str) {
        use std::io::Write;
        let base = std::env::var_os("LOCALAPPDATA")
            .or_else(|| std::env::var_os("XDG_STATE_HOME"))
            .map(std::path::PathBuf::from)
            .unwrap_or_else(std::env::temp_dir);
        let dir = base.join("winc");
        if std::fs::create_dir_all(&dir).is_err() {
            return;
        }
        let Ok(mut file) = std::fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(dir.join("diff-step.log"))
        else {
            return;
        };
        let at = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |d| d.as_secs());
        let _ = writeln!(file, "{at} {line}");
    }
}
