//! 无界面编辑器：管理打开的文档与工作区，并提供编辑命令、查找、格式化、Git 操作和跳转。
//!
//! 核心类型是 [`Editor`]（打开的 [`Document`] 与可选的 [`Workspace`]），界面层通过它的方法读写
//! 状态，本 crate 不做绘制。所有位置都是 `char` 偏移（从 0 起），行号、列号从 0 起。
//!
//! 模块分工见各模块的 `//!`：`document`、`editing`、`workspace`、`navigation`、`git`、`tools`。

// 测试直接在本机的临时目录中准备和检查文件。
#![cfg_attr(test, allow(clippy::disallowed_methods))]

pub mod background;
pub mod backup;
pub mod diff_view;
mod document;
mod editing;
mod file_kind;
pub mod git;
pub mod hex;
mod navigation;
pub mod panes;
pub mod proxy;
mod tools;
mod workspace;

#[cfg(test)]
mod test_util;

pub use document::content::Content;
pub use document::disk::{
    DiskRead, DiskSync, DiskTake, DiskTaken, EncodingRead, EncodingReread, HandedSave, Opened,
    Reread, SaveJob, Saved, saved_text,
};
pub use document::encoding::Encoding;
pub use document::large::LargeText;
pub use document::lsp::ProblemLines;
pub use document::progress::ReadProgress;
pub use document::{
    ByteEdit, COPY_LIMIT, DiskChange, Document, DocumentId, EDIT_LIMIT, LARGE_FILE, OpenError,
    PictureState, PreviewKind, PreviewMode, Reading, TableState, TableView, Unsupported,
    line_highlight_states, looks_binary, opens_as_large, size_text,
};
pub use document::{editorconfig, encoding};
pub use editing::command::Command;
pub use editing::cursors::MAX_CURSORS;
pub use editing::folding::{Fold, FoldCommand, Folds, LineWindow, WrapJob, WrapResult};
pub use editing::long_lines::LineSpan;
pub use editing::modal::ModalPattern;
pub use editing::search::{MAX_MATCHES, Search, TextSearch};
pub use editing::{paste, scopes};
pub use file_kind::{
    FileKind, GENERATED_HEAD_LINES, document_kind, file_kind, head_says_generated,
};
pub use navigation::bookmarks::{BookmarkMap, Bookmarks};
pub use navigation::{bookmarks, definition, goto, keypath, links, symbols, usages};
pub use tools::{ai, format, host, http, latex, remote_env, shell, wsl};
pub use winc_search::{DEFAULT_EXCLUDE, rules_for, set_exclude};
pub use workspace::copying::Copying;
pub use workspace::picker::{FileIndex, IndexedFile, MAX_RESULTS as PICKER_MAX_RESULTS};
pub use workspace::project_search::{
    FileResult, LineMatch, MAX_RESULTS, MAX_THREADS as MAX_SEARCH_THREADS, ProjectSearch, Query,
    ReplacePreview, Untitled, replace_in_document, replace_in_file, untitled_id, untitled_key,
};
pub use workspace::prompt::{
    MAX_PROMPT_BYTES, MAX_PROMPT_FILES, Prompt, PromptFile, prompt, prompt_folder_paths,
};
pub use workspace::tree::{
    DirEntry, DirFetch, DirFetched, DirListing, DirScan, EXPAND_DIRS, Entry, EntryKind, Expansion,
    FolderLinks, Workspace, copy_entry, create_at, list_dir, list_dir_sorted, move_at, natural_cmp,
    rename_at, segment_name, sort_entries,
};
pub use workspace::watch::{Changes, Watcher};

use std::borrow::Cow;
use std::path::{Path, PathBuf};

/// 编辑器状态：打开的文档（每个对应一个标签）和工作区。
pub struct Editor {
    /// 已打开的文档：前一段是前台窗格的标签，按标签栏中的顺序排列（见 [`Self::tabs`]）；其后是
    /// 只在其他窗格里打开的文档。
    pub documents: Vec<Document>,
    /// 活动标签在 `documents` 中的下标（从 0 起），在前台窗格的标签之内。
    pub active: Option<usize>,
    /// 编辑区的窗格。
    pub panes: panes::Panes,
    /// 打开的工作区（目录）；没有打开目录时为 `None`。
    pub workspace: Option<Workspace>,
    /// 是否把全部文档设为只读。
    all_locked: bool,
    /// CSV、TSV 是否按列对齐显示（见 [`Self::set_align_columns`]）。
    align_columns: bool,
    /// 默认的制表符显示宽度（列）。
    ///
    /// 只作用于未设置制表符宽度的文档；文档可经状态栏或 `.editorconfig` 覆盖，见
    /// [`Self::active_tab_width`]。
    pub tab_width: usize,
    /// 新打开的差异是否单栏显示。
    pub diff_unified: bool,
    /// 新打开的差异是否折叠较长的未更改内容。
    pub diff_collapse: bool,
    /// 未打开文件的书签，键为文件的规范路径。
    ///
    /// 打开文件时移入对应文档，关闭标签时从文档取回。无法打开的文件（占位标签）没有文本，
    /// 其书签保留在此处，「重试」打开成功后再移入。
    pub bookmarks: BookmarkMap,
    /// 未打开文件中折叠的块，键为文件的规范路径；打开文件时移入文档，关闭标签时取回。
    pub folds: FoldMap,
    /// 各类可预览的文件读取完成时采用的显示方式（[`Editor::finish_load`]），按
    /// [`PreviewKind::ALL`] 的顺序；默认为源代码。
    pub preview_defaults: [PreviewMode; PreviewKind::ALL.len()],
    next_id: u64,
}

impl Default for Editor {
    fn default() -> Self {
        Self {
            documents: Vec::new(),
            active: None,
            panes: panes::Panes::default(),
            workspace: None,
            all_locked: false,
            align_columns: true,
            tab_width: 4,
            diff_unified: false,
            diff_collapse: false,
            bookmarks: BookmarkMap::new(),
            folds: FoldMap::new(),
            preview_defaults: [PreviewMode::Source; PreviewKind::ALL.len()],
            next_id: 0,
        }
    }
}

impl Editor {
    /// 当前标签对应的文档；没有打开任何标签时返回 `None`。
    pub fn active(&self) -> Option<&Document> {
        self.active.and_then(|i| self.documents.get(i))
    }

    /// 返回当前文档中一个 Tab 字符占用的列数。
    ///
    /// 优先使用文档自身的设置（状态栏选择或 `.editorconfig`），否则使用 [`Self::tab_width`]。
    pub fn active_tab_width(&self) -> usize {
        self.active()
            .map_or(self.tab_width, |doc| doc.tab_width(self.tab_width))
    }

    /// 返回当前标签对应文档的可变借用；没有打开任何标签时返回 `None`。
    pub fn active_mut(&mut self) -> Option<&mut Document> {
        self.active.and_then(|i| self.documents.get_mut(i))
    }

    /// 返回标识为 `id` 的文档所在的标签序号（从 0 起）；没有该文档时返回 `None`。
    pub fn index_of(&self, id: DocumentId) -> Option<usize> {
        self.documents.iter().position(|d| d.id == id)
    }

    /// 按标识查找文档，文档不必是活动标签；没有时返回 `None`。
    pub fn document(&self, id: DocumentId) -> Option<&Document> {
        self.documents.iter().find(|d| d.id == id)
    }

    /// 按标识查找文档的可变借用，文档不必是活动标签；没有时返回 `None`。
    pub fn document_mut(&mut self, id: DocumentId) -> Option<&mut Document> {
        self.documents.iter_mut().find(|d| d.id == id)
    }

    /// 返回工作区根目录；没有打开目录时返回 `None`。
    pub fn root(&self) -> Option<&Path> {
        self.workspace.as_ref().map(|w| w.root.as_path())
    }

    /// 打开文件并切换到其标签，返回标签序号（从 0 起）。
    ///
    /// 换成文档路径的写法（[`Self::document_path`]）后与已打开文档相同时直接切换到已有标签，
    /// 不重复读取。无法打开的文件（二进制、超过大小上限、读取失败）同样占用一个占位标签，编辑区
    /// 显示原因。读取在调用线程上进行；界面线程上改用 [`Editor::open_tab`]，在后台读取。
    pub fn open(&mut self, path: &Path) -> usize {
        let index = self.open_tab(path);
        self.load(index);
        index
    }

    /// 返回 `path` 作为文档路径的写法，见 [`FolderLinks::document_path`]。
    ///
    /// 已打开文档的路径都是该写法；与它们比较的路径先经过这里。
    pub fn document_path(&self, path: &Path) -> PathBuf {
        match &self.workspace {
            Some(ws) => ws.links().document_path(path),
            None => canonical_path(path),
        }
    }

    /// 返回工作区中经符号链接打开的文件夹（见 [`FolderLinks`]）；没有打开目录时为空。
    pub fn folder_links(&self) -> FolderLinks {
        (self.workspace.as_ref()).map_or_else(FolderLinks::default, |ws| ws.links().clone())
    }

    /// 为 `path` 创建标签并切换过去，返回标签序号，不读取文件。
    ///
    /// 新开的标签尚未读取（[`Document::pending`]），由调用方在后台读取（[`Editor::begin_load`]）。
    /// 换成文档路径的写法（[`Self::document_path`]）后与已打开文档相同时切换到已有标签。
    pub fn open_tab(&mut self, path: &Path) -> usize {
        let index = self.open_pending(path);
        self.active = Some(index);
        index
    }

    /// 同 [`Self::open_tab`]，供命令行给出的文件使用：文件不存在时读取后成为对应该路径的新文件
    /// （[`Document::is_new_file`]），保存时才写入磁盘。
    ///
    /// 已有的标签尚未读取时同样按新文件读取；是此前读取失败的占位标签时改回尚未读取，重新读取。
    /// 路径中间的一段不是目录时建不出该文件，仍是说明原因的占位标签。
    pub fn open_tab_or_new(&mut self, path: &Path) -> usize {
        let index = self.open_tab(path);
        let unreadable = matches!(
            self.documents[index].unsupported,
            Some(Unsupported::Unreadable(_))
        );
        if unreadable {
            self.reopen(index, false);
        }
        let doc = &mut self.documents[index];
        if doc.is_pending() {
            doc.read_as_new();
        }
        index
    }

    /// 为 `path` 创建一个尚未读取的标签（[`Document::pending`]），不切换过去，返回标签序号。
    ///
    /// 用于恢复会话：切换到该标签时再读取文件。与已打开文档相同时返回已有标签，比较方法同
    /// [`Self::open_tab`]。`path` 与文档路径的写法不同时记入 [`Document::opened_path`]；
    /// 以文档路径本身打开已有标签时保留原有记录，见 [`Self::choose_spelling`]。
    pub fn open_pending(&mut self, path: &Path) -> usize {
        let canonical = self.document_path(path);
        let opened_path = (path != canonical).then(|| path.to_path_buf());
        if let Some(index) = self
            .documents
            .iter()
            .position(|d| d.path.as_deref() == Some(canonical.as_path()))
        {
            // 文件内的跳转、导航等以文档路径重新打开，不改变用户打开文件时选用的写法。
            if opened_path.is_some() {
                self.documents[index].opened_path = opened_path;
            }
            return self.bring(index);
        }
        let id = self.allocate_id();
        let mut doc = Document::pending(id, canonical);
        doc.opened_path = opened_path;
        self.insert_tab(doc)
    }

    /// 把 `path` 记为对应的已打开文档在文件树中的写法（[`Document::opened_path`]），用于用户在
    /// 文件树或快速打开中选择了 `path` 这一项时；对应的文档尚未打开时不做事。
    ///
    /// 与 [`Self::open_pending`] 不同，`path` 就是文档路径时清除原有记录。访问文件系统，
    /// 耗时同 [`Self::document_path`]。
    pub fn choose_spelling(&mut self, path: &Path) {
        let canonical = self.document_path(path);
        let found = (self.documents.iter_mut()).find(|d| d.path.as_ref() == Some(&canonical));
        if let Some(doc) = found {
            doc.opened_path = (path != canonical).then(|| path.to_path_buf());
        }
    }

    /// 第 `index` 个标签尚未读取（[`Document::pending`]）时在当前线程读入文件，返回是否已读取。
    ///
    /// 耗时与文件大小成正比；界面线程上改用 [`Editor::begin_load`] 在后台读取。标签已读取或
    /// `index` 越界时返回 `false`。
    pub fn load(&mut self, index: usize) -> bool {
        self.begin_load(index)
            .is_some_and(|job| self.finish_load(job.run()).is_some())
    }

    /// 第 `index` 个标签尚未读取时返回读取该标签的任务：在后台调用 [`LoadJob::run`]，读取结果
    /// 交给 [`Editor::finish_load`]。
    ///
    /// 标签已读取或 `index` 越界时返回 `None`。
    pub fn begin_load(&self, index: usize) -> Option<LoadJob> {
        let doc = self.documents.get(index).filter(|d| d.is_pending())?;
        Some(LoadJob {
            id: doc.id,
            path: doc.path.clone()?,
            as_text: doc.reads_as_text(),
            hex: doc.reads_as_hex(),
            encoding: doc.chosen_encoding(),
            new: doc.reads_as_new(),
            progress: ReadProgress::default(),
        })
    }

    /// 用后台读取的文件 `loaded` 替换对应标签的内容，返回该标签的序号；无法替换时返回 `None`。
    ///
    /// 读取失败的文件替换为说明原因的占位标签；文件不存在、标签由命令行给出时换成新文件（见
    /// [`Self::open_tab_or_new`]）。文档标识不变，`revision` 在原有值上继续递增，
    /// 按（标识、版本号）缓存的结果随之作废。读取期间标签已关闭、已经读取（经 [`Editor::load`]
    /// 就地读取）或路径已改变时不做改动，返回 `None`。
    pub fn finish_load(&mut self, loaded: LoadedFile) -> Option<usize> {
        let index = self.index_of(loaded.id)?;
        let doc = &mut self.documents[index];
        if !doc.is_pending() || doc.path.as_deref() != Some(loaded.path.as_path()) {
            return None;
        }
        // 读取发出之后才由命令行给出的标签（见 `open_tab_or_new`）同样按新文件换入。
        let new = (loaded.new || doc.reads_as_new()) && loaded.opened.creatable();
        let mut fresh = match new {
            true => Document::new_file(loaded.id, loaded.path, loaded.opened),
            false => Document::from_opened(loaded.id, loaded.path, loaded.opened),
        };
        fresh.keep_chosen(loaded.encoding);
        // 可预览的文件按该类文件最近一次选择的方式显示。
        let kind = fresh.preview_kind();
        let mode = kind.map_or(PreviewMode::Source, |k| self.preview_defaults[k as usize]);
        if mode != PreviewMode::Source {
            fresh.set_preview_mode(mode);
        }
        adopt_bookmarks(&mut self.bookmarks, &mut fresh);
        adopt_folds(&mut self.folds, &mut fresh, self.tab_width);
        replace_document(doc, fresh);
        Some(index)
    }

    /// 当前标签尚未读取时读入文件，返回是否已读取；见 [`Editor::load`]。
    pub fn load_active(&mut self) -> bool {
        self.active.is_some_and(|index| self.load(index))
    }

    /// 把第 `index` 个无法打开的文件的占位标签改回尚未读取，返回是否改动。
    ///
    /// `as_text` 为 `false` 时对应「重试」，为 `true` 时对应「以文本方式打开」图片或二进制文件。
    /// 读取交给 [`Editor::begin_load`]（界面线程上在后台读取）或 [`Editor::load`]；重试仍然失败时，
    /// 读取结果仍是说明原因的占位标签。`index` 越界或标签不是占位标签时返回 `false`。
    pub fn reopen(&mut self, index: usize, as_text: bool) -> bool {
        let Some(doc) = self.documents.get_mut(index) else {
            return false;
        };
        let (Some(path), Some(_)) = (doc.path.clone(), &doc.unsupported) else {
            return false;
        };
        let fresh = if as_text {
            Document::pending_as_text(doc.id, path)
        } else {
            Document::pending(doc.id, path)
        };
        replace_document(doc, fresh);
        true
    }

    /// 把第 `index` 个标签换成它的文件的十六进制视图（尚未读取，读取见 [`Editor::begin_load`]），
    /// 返回是否换了；没有对应的文件、已经是十六进制视图时不换。
    pub fn show_hex(&mut self, index: usize) -> bool {
        let Some(doc) = self.documents.get_mut(index).filter(|d| d.hex.is_none()) else {
            return false;
        };
        let Some(path) = doc
            .path
            .clone()
            .filter(|_| doc.log.is_none() && doc.diff.is_none())
        else {
            return false;
        };
        replace_document(doc, Document::pending_hex(doc.id, path));
        true
    }

    /// 把第 `index` 个十六进制视图的标签改回尚未读取的文本，按 `encoding` 解码（二进制内容也
    /// 按文本读入）；返回是否改动。读取见 [`Editor::begin_load`]。
    pub fn show_text(&mut self, index: usize, encoding: Encoding) -> bool {
        let Some(doc) = self.documents.get_mut(index).filter(|d| d.hex.is_some()) else {
            return false;
        };
        let Some(path) = doc.path.clone() else {
            return false;
        };
        let mut fresh = Document::pending_as_text(doc.id, path);
        fresh.keep_chosen(Some(encoding));
        replace_document(doc, fresh);
        true
    }

    /// 在只读标签中显示一段文本（格式化工具的输出），标签标题为 `title`，并切换到该标签。
    ///
    /// 已存在标题相同且没有对应文件的标签时，替换其内容而不新开标签。返回标签序号（从 0 起）。
    pub fn show_output(&mut self, title: &str, text: &str) -> usize {
        self.show_readonly(title, None, |id| Document::output(id, title, text))
    }

    /// 更新标题为 `title` 的输出标签，不切换标签：`more` 有值时接在末尾（光标和滚动位置不动），
    /// 否则把内容换成 `text`。没有这个标签时不做事，返回是否有这个标签。
    ///
    /// 用于输出在标签开着的时候有了新内容：标签已经关闭时不再打开。
    pub fn refresh_output(&mut self, title: &str, more: Option<&str>, text: &str) -> bool {
        let found = (self.documents.iter_mut())
            .find(|d| !d.terminal && d.path.is_none() && d.title.as_deref() == Some(title));
        let Some(slot) = found else {
            return false;
        };
        match more {
            Some(more) => slot.append_output(more),
            None => {
                let fresh = Document::output(slot.id, title, text);
                replace_document(slot, fresh);
            }
        }
        true
    }

    /// 在只读的阅读标签中显示 `reading`，标签标题为 `title`，并切换到该标签。
    ///
    /// 已存在标题相同且没有对应文件的标签时，替换其内容而不新开标签。返回标签序号（从 0 起）。
    pub fn show_reading(&mut self, title: &str, reading: Reading) -> usize {
        self.show_readonly(title, None, |id| Document::reading(id, title, reading))
    }

    /// 新建终端标签并切换过去，返回标签序号；同名终端仍各占一个标签。
    pub fn new_terminal(&mut self, title: &str) -> usize {
        let id = self.allocate_id();
        let index = self.insert_tab(Document::terminal(id, title));
        self.active = Some(index);
        index
    }

    /// 把阅读标签 `id` 的内容换成 `reading`，标题不变，不切换标签；返回是否有这个标签。
    ///
    /// 用于后台取回的内容到达时：标签在此期间已经关闭时不再打开。
    pub fn update_reading(&mut self, id: DocumentId, reading: Reading) -> bool {
        let found = (self.documents.iter_mut()).find(|d| d.id == id && d.reading.is_some());
        let Some(slot) = found else {
            return false;
        };
        let title = slot.title.clone().unwrap_or_default();
        let fresh = Document::reading(id, &title, reading);
        replace_document(slot, fresh);
        true
    }

    /// 在标签 `slot` 中显示并排差异（替换原有内容）并切换到该标签，返回标签序号（从 0 起）。
    ///
    /// `slot` 不可用时按标题查找或新建。查找标签时跳过 `except`。
    pub fn show_diff_in(
        &mut self,
        slot: Option<DocumentId>,
        title: &str,
        mut view: diff_view::DiffView,
        except: Option<DocumentId>,
    ) -> usize {
        view.set_unified(self.diff_unified);
        // 新建的差异已经按默认折叠排好版：设置与它一致时不必再整份重排。
        if view.collapses() != self.diff_collapse {
            view.set_collapse(self.diff_collapse, 0);
        }
        let index = slot.filter(|&id| Some(id) != except).and_then(|id| {
            self.documents
                .iter()
                .position(|d| d.id == id && d.diff.is_some())
        });
        let Some(index) = index else {
            return self.show_readonly(title, except, |id| Document::diff(id, title, view));
        };
        let doc = &mut self.documents[index];
        let fresh = Document::diff(doc.id, title, view);
        replace_document(doc, fresh);
        self.active = Some(index);
        index
    }

    /// 把差异标签 `id` 的内容替换为差异 `view`（标题改为 `title`），返回其序号，不切换标签。
    ///
    /// 滚动位置保持不变，折叠状态与光标是否在右侧沿用原差异。
    /// 标签已经关闭或不是差异标签时返回 `None`。
    pub fn replace_diff(
        &mut self,
        id: DocumentId,
        title: &str,
        view: diff_view::DiffView,
    ) -> Option<usize> {
        let index = self
            .documents
            .iter()
            .position(|d| d.id == id && d.diff.is_some())?;
        let doc = &mut self.documents[index];
        let (scroll, scroll_x) = (doc.scroll_line, doc.scroll_x);
        let mut view = view;
        if let Some(old) = doc.diff.as_deref() {
            view.inherit(old);
        }
        let fresh = Document::diff(id, title, view);
        replace_document(doc, fresh);
        doc.scroll_line = scroll;
        doc.scroll_x = scroll_x;
        // `focus` 里的滚动位置用来判断用户是否手动滚动过；刷新后把它对回恢复的滚动位置，
        // 免得差一点就认为焦点失效。
        if let Some(view) = doc.diff.as_deref_mut()
            && let Some((hunk, _)) = view.focus
        {
            view.focus = Some((hunk, scroll));
        }
        Some(index)
    }

    /// 在只读标签中显示并排差异，标签标题为 `title`，并切换到该标签。
    ///
    /// 已存在标题相同、没有对应文件的标签时，替换为新的差异而不新开标签。返回标签序号（从 0 起）。
    pub fn show_diff(&mut self, title: &str, view: diff_view::DiffView) -> usize {
        self.show_diff_in(None, title, view, None)
    }

    /// 在没有对应文件、标题为 `title` 的标签中显示 `make` 创建的文档并切换到该标签。
    ///
    /// 已有这样的标签时替换内容、保留文档标识，没有时新建。返回标签序号（从 0 起）。
    fn show_readonly(
        &mut self,
        title: &str,
        except: Option<DocumentId>,
        make: impl FnOnce(DocumentId) -> Document,
    ) -> usize {
        let existing = self.documents.iter().position(|d| {
            Some(d.id) != except
                && !d.terminal
                && d.path.is_none()
                && d.title.as_deref() == Some(title)
        });
        let index = match existing {
            Some(index) => {
                let slot = &mut self.documents[index];
                let fresh = make(slot.id);
                replace_document(slot, fresh);
                self.bring(index)
            }
            None => {
                let id = self.allocate_id();
                self.insert_tab(make(id))
            }
        };
        self.active = Some(index);
        index
    }

    /// 切换到标题为 `title` 的日志标签，没有时新建，返回标签序号与是否新建。
    ///
    /// 新建的日志标签内容为空（`LogView::new()`），提交记录由调用方读取。
    pub fn show_log(&mut self, title: &str) -> (usize, bool) {
        if let Some(index) = self
            .documents
            .iter()
            .position(|d| d.log.is_some() && d.title.as_deref() == Some(title))
        {
            let index = self.bring(index);
            self.active = Some(index);
            return (index, false);
        }
        let id = self.allocate_id();
        let index = self.insert_tab(Document::log(id, title, git::log::LogView::new()));
        self.active = Some(index);
        (index, true)
    }

    /// 把已有的文档 `document`（例如从编辑区以外移回来的日志）作为前台窗格的最后一个标签并设为
    /// 当前标签，返回它的标签序号（从 0 起）。
    pub fn insert_document(&mut self, document: Document) -> usize {
        let index = self.insert_tab(document);
        self.active = Some(index);
        index
    }

    /// 接过另一个窗口交来的文档 `document`（由 [`Self::close_everywhere`] 取出）：重新编号，丢掉
    /// 它在原窗口各窗格里的视图状态和语言服务器的同步状态，再按 [`Self::insert_document`] 放入。
    ///
    /// 文本、未保存的修改、撤销记录、光标和书签随文档保留。
    pub fn adopt_document(&mut self, mut document: Document) -> usize {
        document.id = self.allocate_id();
        document.parked = document::Parked::default();
        document.detach_lsp();
        self.insert_document(document)
    }

    /// 把新文档作为前台窗格的最后一个标签，沿用窗口的只读状态，返回它的标签序号（从 0 起）。
    fn insert_tab(&mut self, mut document: Document) -> usize {
        document.set_all_locked(self.all_locked);
        document.set_align_columns(self.align_columns);
        document.claim_view(self.panes.focused);
        let index = self.panes.shown;
        self.documents.insert(index, document);
        self.panes.shown += 1;
        if let Some(active) = self.active.as_mut().filter(|a| **a >= index) {
            *active += 1;
        }
        index
    }

    /// 窗口是否把全部文档设为只读。
    pub fn all_locked(&self) -> bool {
        self.all_locked
    }

    /// 把全部文档设为只读或恢复，之后打开的文档也一样；各文档自己的只读不变。
    pub fn set_all_locked(&mut self, locked: bool) {
        self.all_locked = locked;
        for document in &mut self.documents {
            document.set_all_locked(locked);
        }
    }

    /// 设置 CSV、TSV 是否按列对齐显示，之后打开的文档也一样；默认对齐。
    ///
    /// 关闭时按原文排布，仍按列着色，可以自动换行。
    pub fn set_align_columns(&mut self, align: bool) {
        self.align_columns = align;
        for document in &mut self.documents {
            document.set_align_columns(align);
        }
    }

    /// 新建一个未命名的空文档并切换到对应标签，返回标签序号（从 0 起）。
    pub fn new_untitled(&mut self) -> usize {
        let id = self.allocate_id();
        let index = self.insert_tab(Document::empty(id));
        self.active = Some(index);
        index
    }

    /// 关闭第 `index` 个标签并返回其文档；`index` 越界时返回 `None`。
    ///
    /// 关闭活动标签后返回打开它的来源标签（见 [`Self::set_tab_opener`]）；没有来源时切换到右侧
    /// 相邻的标签，右侧没有时切换到左侧。文档的书签存入 [`Self::bookmarks`]，折叠的块存入
    /// [`Self::folds`]。
    pub fn close(&mut self, index: usize) -> Option<Document> {
        if index >= self.panes.shown {
            return None;
        }
        let id = self.documents[index].id;
        let opener = self.panes.take_opener(self.panes.focused, id);
        self.panes.shown -= 1;
        // 其他窗格里还开着：只从前台窗格去掉，文档留着。
        let closed = if self.panes.elsewhere(id) {
            let mut document = self.documents.remove(index);
            document.forget_view(self.panes.focused);
            self.documents.push(document);
            None
        } else {
            Some(self.forget(index))
        };
        self.after_close(index, opener);
        closed
    }

    /// 关闭文档 `id`，不管它是哪些窗格的标签。其他窗格因此没有标签时连窗格一起去掉；前台窗格
    /// 没有标签时由调用方处理（见 [`Self::drop_empty_pane`]）。文档不存在时返回 `None`。
    pub fn close_everywhere(&mut self, id: DocumentId) -> Option<Document> {
        let panes: Vec<panes::PaneId> = (self.panes.others.iter())
            .filter(|p| p.tabs.contains(&id))
            .map(|p| p.id)
            .collect();
        for pane in panes {
            self.remove_from_pane(pane, id);
        }
        let index = self.index_of(id)?;
        if index < self.panes.shown {
            return self.close(index);
        }
        Some(self.forget(index))
    }

    /// 从 `documents` 去掉第 `index` 个文档，书签存入 [`Self::bookmarks`]，折叠的块存入
    /// [`Self::folds`]。
    fn forget(&mut self, index: usize) -> Document {
        let document = self.documents.remove(index);
        if let Some(path) = &document.path
            && !document.bookmarks().is_empty()
        {
            self.bookmarks
                .insert(path.clone(), document.bookmarks().clone());
        }
        if let Some(path) = &document.path
            && !document.is_pending()
        {
            keep_folds(&mut self.folds, path, document.folded());
        }
        document
    }

    /// 前台窗格的第 `index` 个标签去掉以后调整活动标签：去掉的是活动标签时换到来源标签
    /// `opener`，没有来源时换到右侧相邻的，右侧没有时换到左侧。
    fn after_close(&mut self, index: usize, opener: Option<DocumentId>) {
        let shown = self.panes.shown;
        self.active = match self.active {
            _ if shown == 0 => None,
            Some(active) if active > index => Some(active - 1),
            Some(active) if active == index => opener
                .and_then(|id| self.tabs().iter().position(|d| d.id == id))
                .or(Some(index.min(shown - 1))),
            other => other,
        };
    }

    /// 把第 `from` 个标签移动到第 `to` 个的位置，活动标签仍然指向同一个文档。
    ///
    /// `from` 或 `to` 越界，或二者相等时不做任何改动。
    pub fn move_document(&mut self, from: usize, to: usize) {
        let shown = self.panes.shown;
        if from >= shown || to >= shown || from == to {
            return;
        }

        let document = self.documents.remove(from);
        self.documents.insert(to, document);

        self.active = self.active.map(|active| match active {
            a if a == from => to,
            a if from < a && a <= to => a - 1,
            a if to <= a && a < from => a + 1,
            a => a,
        });
    }

    /// 同步磁盘上 `from` 到 `to` 的改名（文件或目录）。
    ///
    /// 路径位于 `from` 之下的已打开文档，以及未打开文件的书签，都改用 `to` 之下的新路径；
    /// 文档在文件树中的写法（[`Document::opened_path`]）位于 `from` 之下时同样改用新路径。
    pub fn moved(&mut self, from: &Path, to: &Path) {
        // `opened_path` 是文件树中的写法，直接与 `from`、`to` 比较。
        let (tree_from, tree_to) = (from, to);
        // 文件树中的路径不解析符号链接，已打开文档的路径是 `document_path` 的写法（例如 `docs`
        // 是符号链接时，文档路径位于链接目标目录内）；两者换成同一写法后再做前缀比较。`from` 在
        // 磁盘上已不存在，`canonical_path` 会改为规范化 `from` 所在的目录。
        let (from, to) = (self.document_path(from), self.document_path(to));
        for doc in &mut self.documents {
            if let Some(path) = doc.path.as_deref().and_then(|p| rebase(p, &from, &to)) {
                doc.moved_to(path);
            }
            let opened = doc.opened_path.as_deref();
            if let Some(path) = opened.and_then(|p| rebase(p, tree_from, tree_to)) {
                doc.opened_path = (doc.path.as_ref() != Some(&path)).then_some(path);
            }
        }
        let moved: Vec<(PathBuf, PathBuf)> = self
            .bookmarks
            .keys()
            .filter_map(|old| Some((old.clone(), rebase(old, &from, &to)?)))
            .collect();
        for (old, new) in moved {
            if let Some(marks) = self.bookmarks.remove(&old) {
                self.bookmarks.insert(new, marks);
            }
        }
        let moved: Vec<PathBuf> = self.folds.keys().cloned().collect();
        for old in moved {
            if let (Some(new), Some(folds)) = (rebase(&old, &from, &to), self.folds.remove(&old)) {
                self.folds.insert(new, folds);
            }
        }
    }

    /// 返回所有文件的书签（键为路径）：未打开文件的书签加上已打开文档的书签。
    ///
    /// 用于把书签写入会话状态。占位标签（无法打开的文件、图片）和尚未读取的标签的书签仍保存在
    /// [`Self::bookmarks`] 中。
    pub fn all_bookmarks(&self) -> BookmarkMap {
        let mut all = self.bookmarks.clone();
        for doc in &self.documents {
            if let Some(path) = &doc.path
                && doc.unsupported.is_none()
                && !doc.is_pending()
            {
                if doc.bookmarks().is_empty() {
                    all.remove(path);
                } else {
                    all.insert(path.clone(), doc.bookmarks().clone());
                }
            }
        }
        all
    }

    /// 返回所有文件中折叠的块（键为路径）：未打开的文件加上已打开的文档，用于写入会话状态。
    pub fn all_folds(&self) -> FoldMap {
        let mut all = self.folds.clone();
        for doc in &self.documents {
            if let Some(path) = &doc.path
                && doc.unsupported.is_none()
                && !doc.is_pending()
            {
                keep_folds(&mut all, path, doc.folded());
            }
        }
        all
    }

    /// 打开目录作为工作区，只读取顶层目录，并清空未打开文件的书签和折叠的块。
    ///
    /// 两者按工作区目录保存，切换目录后不再适用；新目录的由调用方写入。
    ///
    /// # Errors
    ///
    /// 目录不存在或没有读权限时返回 `std::io::Error`。
    pub fn open_folder(&mut self, path: &Path) -> std::io::Result<()> {
        self.workspace = Some(Workspace::open(path)?);
        self.bookmarks.clear();
        self.folds.clear();
        Ok(())
    }

    /// 同 [`Editor::open_folder`]，但不在调用的线程上读目录（见 [`Workspace::open_later`]）：
    /// 文件树先是空的，由调用方把待读的目录交给后台。
    ///
    /// # Errors
    ///
    /// 目录不存在时返回 `std::io::Error`。
    pub fn open_folder_later(&mut self, path: &Path) -> std::io::Result<()> {
        self.workspace = Some(Workspace::open_later(path)?);
        self.bookmarks.clear();
        self.folds.clear();
        Ok(())
    }

    /// 分配一个新的文档编号。暂时不在标签中的文档（调用方另外保存，之后经
    /// [`Self::insert_document`] 放回）同样用它编号，与各标签的编号不重复。
    pub fn allocate_id(&mut self) -> DocumentId {
        self.next_id += 1;
        DocumentId(self.next_id)
    }
}

/// 文档 `document` 能显示文本时，把 `bookmarks` 中该文件的书签移入文档。
///
/// 占位标签（无法打开的文件、图片）的文本为空，移入的书签会被限制到第 0 行，原有行号随之丢失，
/// 因此书签保留在 `bookmarks` 中。
fn adopt_bookmarks(bookmarks: &mut BookmarkMap, document: &mut Document) {
    if document.unsupported.is_some() {
        return;
    }
    if let Some(marks) = document.path.as_ref().and_then(|p| bookmarks.remove(p)) {
        document.set_bookmarks(marks);
    }
}

/// 各文件中折叠的块（开头行，末尾行），键为路径。
pub type FoldMap = std::collections::BTreeMap<PathBuf, Vec<(usize, usize)>>;

/// 文档 `document` 能显示文本时，把 `folds` 中该文件折叠的块移入文档（见
/// [`Document::restore_folds`]）。
fn adopt_folds(folds: &mut FoldMap, document: &mut Document, tab_width: usize) {
    if document.unsupported.is_some() {
        return;
    }
    if let Some(saved) = document.path.as_ref().and_then(|p| folds.remove(p)) {
        let tab_width = document.tab_width(tab_width);
        document.restore_folds(&saved, tab_width);
    }
}

/// 在 `folds` 中记下 `path` 折叠的块；没有折叠的块时去掉该文件。
fn keep_folds(folds: &mut FoldMap, path: &Path, folded: Vec<(usize, usize)>) {
    if folded.is_empty() {
        folds.remove(path);
    } else {
        folds.insert(path.to_path_buf(), folded);
    }
}

/// 返回 `from` 改名为 `to` 后路径 `path` 的新路径。
///
/// `path` 位于 `from` 之下（或等于 `from`）时返回 `to` 之下的对应路径；否则返回 `None`。
fn rebase(path: &Path, from: &Path, to: &Path) -> Option<PathBuf> {
    let rest = path.strip_prefix(from).ok()?;
    Some(if rest.as_os_str().is_empty() {
        to.to_path_buf()
    } else {
        to.join(rest)
    })
}

/// 读取一个尚未读取的标签对应的文件，由 [`Editor::begin_load`] 创建。
#[derive(Debug)]
pub struct LoadJob {
    id: DocumentId,
    path: PathBuf,
    /// 是否把图片和二进制文件也按文本读入（「以文本方式打开」）。
    as_text: bool,
    /// 是否打开成十六进制视图。
    hex: bool,
    /// 用户选的编码；有时按它解码。
    encoding: Option<Encoding>,
    /// 文件不存在时是否成为新文件（见 [`Editor::open_tab_or_new`]）。
    new: bool,
    progress: ReadProgress,
}

impl LoadJob {
    /// 待读取的标签。
    pub fn id(&self) -> DocumentId {
        self.id
    }

    /// 读取的进度，读取期间可以在其他线程上查看。
    pub fn progress(&self) -> ReadProgress {
        self.progress.clone()
    }

    /// 读取文件；耗时与文件大小成正比，在后台线程上调用。
    pub fn run(self) -> LoadedFile {
        LoadedFile {
            opened: match self.hex {
                true => Document::read_hex(&self.path),
                false => Document::read(
                    &self.path,
                    self.as_text,
                    self.encoding,
                    Some(&self.progress),
                ),
            },
            id: self.id,
            path: self.path,
            encoding: self.encoding,
            new: self.new,
        }
    }
}

/// 后台读取完成的文件，交给 [`Editor::finish_load`]。
pub struct LoadedFile {
    id: DocumentId,
    path: PathBuf,
    opened: Opened,
    encoding: Option<Encoding>,
    /// 文件不存在时是否成为新文件（见 [`Editor::open_tab_or_new`]）。
    new: bool,
}

impl LoadedFile {
    /// 读到的文件已不存在时返回它的路径：调用方据此清理别处记着的这个文件。
    pub fn missing(&self) -> Option<&Path> {
        self.opened.missing().then_some(self.path.as_path())
    }

    /// 文件不存在、换入后成为新文件（见 [`Editor::open_tab_or_new`]）。
    pub fn new_file(&self) -> bool {
        self.new && self.opened.creatable()
    }
}

/// 用新建的文档 `fresh` 替换 `slot`，并让 `revision` 在原有值上继续递增。
///
/// `fresh` 与 `slot` 使用相同的 `DocumentId`。界面层按（`DocumentId`，`revision`）缓存查找
/// 结果、粘滞滚动、括号配对和后台解码的图片，因此新文档的 `revision` 必须大于旧文档的，
/// 否则新内容会命中旧内容的缓存。用户设置的只读、选择的语言、窗口的列对齐设置随标签保留。
fn replace_document(slot: &mut Document, mut fresh: Document) {
    fresh.revision += slot.revision + 1;
    if fresh.path == slot.path {
        fresh.opened_path = slot.opened_path.take();
    }
    if let Some(language) = slot.chosen_language() {
        fresh.choose_language(language);
    }
    if let (Some(old), Some(new)) = (slot.diff.as_deref(), fresh.diff.as_deref_mut()) {
        new.keep_blame(old);
    }
    fresh.set_locked(slot.is_locked());
    fresh.set_all_locked(slot.all_locked());
    fresh.set_align_columns(slot.aligns_columns());
    fresh.adopt_parked(slot);
    *slot = fresh;
}

/// 返回路径的最后一段（文件名或目录名），远端路径按远端的写法；没有最后一段（如根目录）时
/// 返回 `None`。
pub fn file_name(path: &Path) -> Option<Cow<'_, str>> {
    if let Some(remote) = winc_backend::locate(path) {
        let name = remote.name();
        return (!name.is_empty()).then(|| String::from_utf8_lossy(name).into_owned().into());
    }
    path.file_name().map(|name| name.to_string_lossy())
}

/// 返回用于显示的名称：路径的最后一段（见 [`file_name`]）；没有最后一段时返回整个路径，
/// 远端的根目录显示为 `目标:/`。
pub fn display_name(path: &Path) -> Cow<'_, str> {
    file_name(path).unwrap_or_else(|| match winc_backend::locate(path) {
        Some(_) => winc_backend::display(path).unwrap_or_default().into(),
        None => path.to_string_lossy(),
    })
}

/// 返回用于显示的路径。
///
/// 位于 `root` 之下时返回相对路径；位于用户主目录（环境变量 `HOME`）之下时返回 `~/…`；
/// 其余情况返回完整路径。远端主机上的路径不在 `root` 之下时写成 `目标:/路径`。
pub fn display_path(path: &Path, root: Option<&Path>) -> String {
    if let Some(relative) = root.and_then(|root| winc_backend::relative_lossy(path, root)) {
        return relative;
    }
    if let Some(remote) = winc_backend::display(path) {
        return remote;
    }

    if let Some(home) = std::env::var_os("HOME").map(PathBuf::from)
        && let Ok(relative) = path.strip_prefix(&home)
    {
        return format!("~/{}", relative.display());
    }

    path.display().to_string()
}

/// 返回 `path` 打开时记录的写法：绝对路径，按字面消去 `.` 和 `..`，不解开符号链接。
///
/// 相对路径相对于进程的当前目录；远端主机上的路径原样返回。不访问文件系统。
pub fn given_path(path: &Path) -> PathBuf {
    if winc_backend::is_remote(path) {
        return path.to_path_buf();
    }
    let path = std::path::absolute(path).unwrap_or_else(|_| path.to_path_buf());
    let mut out = PathBuf::new();
    for part in path.components() {
        match part {
            std::path::Component::CurDir => {}
            std::path::Component::ParentDir => _ = out.pop(),
            other => out.push(other),
        }
    }
    out
}

/// 把真实路径 `path` 换成目录 `given`（真实路径为 `real`）的写法；换不了时返回 `None`。
///
/// `path` 在 `real` 下时直接换前缀。否则取 `given` 与 `real` 末尾相同的各段之前的部分作为链接
/// 两端（`/var/x` 与 `/private/var/x` 是 `/var` 与 `/private/var`），换前缀后解开符号链接仍是
/// `path` 才采用：链接也可能只指向 `real` 本身，不涉及它的上级。
pub fn respell(path: &Path, given: &Path, real: &Path) -> Option<PathBuf> {
    let join = |base: &Path, rest: &Path| match rest.as_os_str().is_empty() {
        true => base.to_path_buf(),
        false => base.join(rest),
    };
    if let Ok(rest) = path.strip_prefix(real) {
        return Some(join(given, rest));
    }
    let (mut link, mut target) = (given, real);
    while link.file_name().is_some() && link.file_name() == target.file_name() {
        (link, target) = (link.parent()?, target.parent()?);
    }
    let candidate = join(link, path.strip_prefix(target).ok()?);
    let same = winc_config::files::canonicalize(&candidate).is_ok_and(|c| c == path);
    same.then_some(candidate)
}

/// `a` 与 `b` 是否为同一个目录：写法相同，或解开符号链接后相同。
///
/// 写法不同时访问文件系统；任一路径无法规范化时按不同处理。
pub fn same_folder(a: &Path, b: &Path) -> bool {
    a == b
        || winc_config::files::canonicalize(a)
            .is_ok_and(|a| winc_config::files::canonicalize(b).is_ok_and(|b| a == b))
}

/// 返回规范化后的绝对路径，解析符号链接（例如 macOS 上 `/var` 解析为 `/private/var`）。
///
/// 文件不存在时，规范化其所在目录并保留原文件名，使占位标签的路径也能与已有路径比较；
/// 所在目录同样无法规范化时返回原路径。
pub fn canonical_path(path: &Path) -> PathBuf {
    if let Ok(canonical) = winc_config::files::canonicalize(path) {
        return canonical;
    }

    match (path.parent(), path.file_name()) {
        (Some(parent), Some(name)) => winc_config::files::canonicalize(parent)
            .map_or_else(|_| path.to_path_buf(), |parent| parent.join(name)),
        _ => path.to_path_buf(),
    }
}

#[cfg(test)]
mod tests;
