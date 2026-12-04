//! 在工作区文件的差异标签之间逐个查看提交视图中列出的各个文件。

use super::*;

/// 提交视图里的相邻文件，以及它在文件列表中的位置。
pub(in crate::app) struct NextFile {
    /// 要切换过去的文件。
    pub path: PathBuf,
    /// 当前文件在列表中的位置。
    pub at: usize,
    /// 新文件在列表中的位置。
    pub next: usize,
    /// 列表中的文件数。
    pub total: usize,
    /// 当前文件不在提交视图列出的文件里，改按全部改动的顺序查找。
    pub fallback: bool,
}

impl App {
    /// 标签 `id` 是否为工作区文件的 Git 差异。
    pub(in crate::app) fn steps_changed_files(&self, id: DocumentId) -> bool {
        self.git.diff_tabs.contains_key(&id)
    }

    /// 提交视图中列出的下一个（`forward`）或上一个文件，见 [`NextFile`]。
    ///
    /// 当前标签不是工作区文件的差异，或没有更多文件时为 `None`。从标签当前显示的文件算起：
    /// 用户直接点开的文件也是如此（见 [`App::poll_git_content`]）；文件暂时无法比较（例如
    /// 没有差异）时标签保留原内容，再次切换会跳过这类文件。
    ///
    /// 同一文件同时有已暂存和未暂存改动时，提交视图会把它算进两个分组，直接按行取「下一个」
    /// 会取到它自己的副本，按键看起来永远停在原处；这里先按路径去重再找相邻的文件。
    pub(in crate::app) fn next_changed_file(&self, forward: bool) -> Option<NextFile> {
        let id = self.editor.active()?.id;
        let tab = self.git.diff_tabs.get(&id)?;
        let current = match &self.git.stepped {
            Some((doc, path)) if *doc == id => path,
            _ => &tab.path,
        };
        let mut files = unique_paths(self.commit_files());
        let mut fallback = false;
        if !files.iter().any(|p| same_path(p, current)) {
            // 列表折叠、过滤或该文件已不在列表里时退回全部改动，顺序按状态中的顺序。
            let entries = &self.git.status.as_ref()?.entries;
            files = unique_paths(entries.iter().map(|e| e.path.clone()).collect());
            fallback = true;
        }
        let total = files.len();
        let Some(at) = files.iter().position(|p| same_path(p, current)) else {
            self.diff_step_note(&format!(
                "step missing forward={forward} current={} total={total} fallback={fallback}",
                current.display()
            ));
            return None;
        };
        let next = if forward {
            at + 1
        } else {
            match at.checked_sub(1) {
                Some(next) => next,
                None => {
                    self.diff_step_note(&format!(
                        "step start forward={forward} at={at} total={total} fallback={fallback}"
                    ));
                    return None;
                }
            }
        };
        let Some(path) = files.get(next).cloned() else {
            self.diff_step_note(&format!(
                "step end forward={forward} at={at} total={total} fallback={fallback}"
            ));
            return None;
        };
        Some(NextFile {
            path,
            at,
            next,
            total,
            fallback,
        })
    }

    /// 在工作区文件的差异标签中打开提交视图中列出的下一个（`forward`）或上一个文件，返回是否已打开。
    ///
    /// 该文件在当前标签中打开，逐个查看时只占用一个标签。
    pub(in crate::app) fn step_changed_file(&mut self, forward: bool) -> bool {
        let Some(id) = self.editor.active().map(|d| d.id) else {
            return false;
        };
        let before = self.git.stepped.clone();
        let Some(NextFile {
            path,
            at,
            next,
            total,
            fallback,
        }) = self.next_changed_file(forward)
        else {
            self.diff_step_note(&format!("switch none forward={forward} stepped={before:?}"));
            return false;
        };
        if before
            .as_ref()
            .is_some_and(|(doc, old)| *doc == id && same_path(old, &path) && total > 1)
        {
            // 去重后不应再出现：留着记录，万一列表来源变化还能从日志看出来。
            self.diff_step_note(&format!(
                "switch same-path forward={forward} path={} index={next} total={total}",
                path.display()
            ));
        }
        let name = winc_editor::display_name(&path).into_owned();
        self.git.commit.preview = Some(id);
        self.git.stepped = Some((id, path.clone()));
        self.select_commit_file(path);
        let (index, name) = (next + 1, name.as_str());
        self.diff_step_note(&format!(
            "switch forward={forward} at={at} index={index}/{total} name={name} fallback={fallback}"
        ));
        self.flash(if forward {
            t!("git-next-file", name = name, index = index, total = total)
        } else {
            t!(
                "git-previous-file",
                name = name,
                index = index,
                total = total
            )
        });
        true
    }
}

/// 按出现顺序去掉重复的路径，保留第一次出现的位置。
fn unique_paths(paths: Vec<PathBuf>) -> Vec<PathBuf> {
    let mut out: Vec<PathBuf> = Vec::with_capacity(paths.len());
    for path in paths {
        if !out.iter().any(|seen| same_path(seen, &path)) {
            out.push(path);
        }
    }
    out
}

/// 两个路径是否指向同一个文件。
///
/// `git` 的状态、差异标签和记忆的位置出自同一来源，通常直接相等；Windows 上大小写或
/// 分隔符偶尔不同，比较时忽略这些差异。只剩一边是相对路径时才按后缀收容，避免把不同
/// 目录下的同名文件当成一个。
pub(super) fn same_path(a: &Path, b: &Path) -> bool {
    if a == b {
        return true;
    }
    let (a, b) = (a.to_string_lossy(), b.to_string_lossy());
    if a.replace('\\', "/")
        .eq_ignore_ascii_case(&b.replace('\\', "/"))
    {
        return true;
    }
    match (a.as_ref(), b.as_ref()) {
        (a, b) if Path::new(a).is_absolute() && !Path::new(b).is_absolute() => a
            .replace('\\', "/")
            .ends_with(&format!("/{}", b.replace('\\', "/"))),
        (a, b) if !Path::new(a).is_absolute() && Path::new(b).is_absolute() => b
            .replace('\\', "/")
            .ends_with(&format!("/{}", a.replace('\\', "/"))),
        _ => false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 同一文件在已暂存和未暂存两个分组里各出现一次时只留一份，且保持第一次出现的位置。
    #[test]
    fn duplicate_paths_are_dropped_but_the_order_stays() {
        let dir = PathBuf::from("repo");
        let files = vec![
            dir.join("src/one.rs"),
            dir.join("src/two.rs"),
            dir.join("src/one.rs"),
            dir.join("src/three.rs"),
            dir.join("src/two.rs"),
        ];
        assert_eq!(
            unique_paths(files),
            vec![
                dir.join("src/one.rs"),
                dir.join("src/two.rs"),
                dir.join("src/three.rs"),
            ]
        );
    }

    /// 大小写和分隔符不同仍算同一个文件，不同目录下的同名文件不算。
    #[test]
    fn paths_match_across_case_and_separators_only() {
        assert!(same_path(
            Path::new(r"D:\repo\src\main.rs"),
            Path::new("d:/repo/src/main.rs")
        ));
        assert!(!same_path(
            Path::new(r"D:\repo\src\main.rs"),
            Path::new(r"D:\repo\lib\main.rs")
        ));
        // 绝对路径与 git 给出的仓库内相对路径指向同一文件。
        assert!(same_path(
            Path::new(r"D:\repo\src\main.rs"),
            Path::new("src/main.rs")
        ));
        assert!(!same_path(
            Path::new("/repo/lib/main.rs"),
            Path::new("src/main.rs")
        ));
    }
}
