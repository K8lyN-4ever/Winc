//! 语义标记的按需查询、后台换算和行内着色叠加。

use std::cell::Cell;
use std::ops::Range;
use std::sync::Arc;
use std::time::{Duration, Instant};

use ropey::Rope;
use winc_core::text::MAX_LINE_CHARS;
use winc_editor::ByteEdit;
use winc_lsp::{
    InteractiveRequest, Position, PositionEncoding, Request, SemanticOptions, SemanticTokens,
};
use winc_syntax::{Token, TokenKind};

use super::features::{Feature, Lane};
use super::*;

/// 等待可见范围稳定的时间（毫秒，70）。
///
/// 滚动期间合并范围变化，让屏幕上新出现的文字尽快着色。
const RANGE_DELAY: Duration = Duration::from_millis(70);

/// 编辑后等待请求全文语义标记的时长（毫秒，180）。
///
/// 避免连续键入时反复重新分析全文，等待期间可先请求可见范围。
const FULL_DELAY: Duration = Duration::from_millis(180);

/// 全文请求被服务器拒绝或超时后，同一文档版本最多重试的次数。
///
/// 服务器加载项目或文本刚修改时会以错误（如 `ContentModified`）拒绝请求。第 n 次重试等待
/// `FULL_DELAY` 的 2ⁿ 倍，4 次共约 5.4 s；加载更久时由服务器加载完成后的刷新请求补上。
const FULL_RETRIES: u32 = 4;

/// 换算为行号和字符列的一条语义标记。
#[derive(Debug, Clone, Copy)]
struct LineToken {
    /// 标记所在的行。
    line: usize,
    /// 供词法绘制使用的行内范围和种类。
    token: Token,
}

/// 一份已经换算好的语义标记。
#[derive(Debug)]
struct Cache {
    /// 标记对应的文本版本。
    revision: u64,
    /// 该版本文本的行数，用于换算其后修改增减的行。
    lines: usize,
    /// 供下一次增量请求使用的标识。
    result_id: Option<String>,
    /// 供增量合并使用的紧凑整数表示，仅在全文结果可作为增量基准时保留。
    raw: Option<Arc<Vec<u32>>>,
    /// 按行和列排序的标记。
    tokens: Vec<LineToken>,
}

/// 一次换算的结果，键为标记的版本和文档的版本。
type ShiftMemo = ((u64, u64), Option<Shift>);

/// 文档上独立保存的全文和可见范围结果。
#[derive(Default)]
struct DocumentTokens {
    /// 最新的全文标记。版本落后时按其后的修改平移使用，并作为增量的基准。
    full: Option<Cache>,
    /// 全文到达前使用的可见标记。
    range: Option<Cache>,
    /// 最近一次换算的修改。绘制每行时复用，不重复查询改动日志。
    shift: Cell<Option<ShiftMemo>>,
    /// 服务器要求重新请求后尚未收到新的全文标记；期间仍显示旧标记。
    stale: bool,
}

impl DocumentTokens {
    /// 返回与文档版本 `revision` 一致的标记，没有时返回较新的旧版本标记。
    fn latest(&self, revision: u64) -> Option<&Cache> {
        let caches = [&self.full, &self.range].into_iter().flatten();
        caches
            .clone()
            .find(|cache| cache.revision == revision)
            .or_else(|| {
                caches
                    .filter(|cache| cache.revision < revision)
                    .max_by_key(|cache| cache.revision)
            })
    }

    /// 返回 `cache` 的版本之后文档经过的修改。无法换算为一处连续修改时返回 `None`。
    fn shift(&self, cache: &Cache, doc: &Document) -> Option<Shift> {
        let key = (cache.revision, doc.revision);
        if let Some((seen, shift)) = self.shift.get()
            && seen == key
        {
            return shift;
        }
        let shift = doc
            .byte_edit_since(cache.revision)
            .and_then(|edit| Shift::new(doc.text().rope()?, &edit, cache.lines));
        self.shift.set(Some((key, shift)));
        shift
    }
}

/// 标记的版本之后，文档上一处合并的修改按行换算的结果。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Shift {
    /// 修改开始的行（从 0 起）。此前的行未变。
    first: usize,
    /// `first` 行中修改之前未变的字符数。
    col: usize,
    /// 修改结束的行（当前文本中的行号，不小于 `first`）。
    last: usize,
    /// 修改之后的行相对标记版本移动的行数，可为负。
    delta: isize,
}

impl Shift {
    /// 由合并的字节修改 `edit`、当前文本和标记版本的行数 `lines` 换算。
    fn new(now: &Rope, edit: &ByteEdit, lines: usize) -> Option<Self> {
        let first = now.try_byte_to_line(edit.new.start).ok()?;
        let col = now.try_byte_to_char(edit.new.start).ok()? - now.line_to_char(first);
        let mut last = now.try_byte_to_line(edit.new.end).ok()?;
        // 在行首插入以换行结尾的内容时，结束处的一行整行来自原文，不属于修改。
        if edit.old.is_empty() && col == 0 && last > first && now.line_to_byte(last) == edit.new.end
        {
            last -= 1;
        }
        let delta = now.len_lines() as isize - lines as isize;
        Some(Self {
            first,
            col,
            last,
            delta,
        })
    }

    /// 返回当前第 `line` 行对应的标记行，以及该行中仍可用的标记的列上限（字符，不含）。
    ///
    /// 修改覆盖的行返回 `None`；修改开始的行只保留修改之前的部分。
    fn map(&self, line: usize) -> Option<(usize, usize)> {
        if line < self.first {
            Some((line, usize::MAX))
        } else if line == self.first {
            Some((line, self.col))
        } else if line <= self.last {
            None
        } else {
            Some((line.checked_add_signed(-self.delta)?, usize::MAX))
        }
    }
}

/// 当前视口的语义查询和各文档的缓存。
#[derive(Default)]
pub(super) struct Semantic {
    /// 最新观察到的文档与版本。
    source: Option<(DocumentId, u64)>,
    /// 下一次全文请求的时间。
    full_due: Option<Instant>,
    /// 当前文档版本已失败的全文请求数，不超过 [`FULL_RETRIES`]。
    full_failures: u32,
    /// 当前要求覆盖的可见行范围。
    visible: Range<usize>,
    /// 下一次范围请求的时间。
    range_due: Option<Instant>,
    /// 已收到的语义标记。
    entries: HashMap<DocumentId, DocumentTokens>,
}

/// 后台线程已解码并换算列单位的标记。
#[derive(Debug)]
pub(crate) struct SemanticResult {
    /// 响应来自哪一次服务器运行。
    wake: u64,
    /// 标记所属文档。
    doc: DocumentId,
    /// 发出请求时的文本版本。
    revision: u64,
    /// 可见范围请求所覆盖的行。全文请求为 `None`。
    range: Option<Range<usize>>,
    /// 校验通过的标记。
    cache: Option<Cache>,
    /// 是否需要在增量无效时重新请求全文。
    delta: bool,
}

impl App {
    /// 编辑时更新全文请求的计时，滚动时仅请求新的可见范围。
    pub(super) fn lsp_semantic_tick(&mut self, now: Instant) -> Option<Instant> {
        let caps = self.lsp_caps()?;
        let options = caps.interactive.semantic.as_ref()?;
        let (full, supports_range, delta) = (options.full, options.range, options.delta);
        let doc = self.editor.active()?;
        let source = (doc.id, doc.revision);
        let first = doc.scroll_line.max(0.0).floor() as usize;
        let top = doc.line_of_row(first);
        let bottom = doc.line_of_row(first + self.visible_lines()).max(top);
        let visible = top..bottom + 1;
        let state = &mut self.lsp.semantic;
        let changed = state.source != Some(source);
        let entry = state.entries.get(&source.0);
        let has_full = (entry.and_then(|entry| entry.full.as_ref()))
            .is_some_and(|cache| cache.revision == source.1);
        let stale = entry.is_some_and(|entry| entry.stale);
        let viewport_changed = state.visible != visible || changed;
        if changed {
            state.source = Some(source);
            state.full_failures = 0;
            state.full_due = (full && (!has_full || stale)).then_some(now + FULL_DELAY);
            self.cancel_lsp(Lane::SemanticFull);
        }
        if viewport_changed {
            self.lsp.semantic.visible = visible.clone();
            self.lsp.semantic.range_due =
                (supports_range && !has_full).then_some(now + RANGE_DELAY);
            self.cancel_lsp(Lane::SemanticRange);
        }
        if self.lsp.semantic.range_due.is_some_and(|due| now >= due) {
            self.lsp.semantic.range_due = None;
            self.request_lsp(Feature::SemanticRange(visible.clone()), |doc, caps| {
                let rope = doc.text().rope()?;
                let start = Position {
                    line: visible.start,
                    character: 0,
                };
                let end = caps.encoding.position(
                    rope,
                    rope.try_line_to_char(visible.end)
                        .unwrap_or(rope.len_chars()),
                )?;
                Some(Request::Interactive(InteractiveRequest::SemanticRange(
                    winc_lsp::Range { start, end },
                )))
            });
        }
        if self.lsp.semantic.full_due.is_some_and(|due| now >= due) {
            self.lsp.semantic.full_due = None;
            let previous = delta
                .then(|| {
                    self.lsp
                        .semantic
                        .entries
                        .get(&source.0)?
                        .full
                        .as_ref()?
                        .result_id
                        .clone()
                })
                .flatten();
            self.request_lsp(Feature::SemanticFull, |_, _| {
                Some(Request::Interactive(InteractiveRequest::SemanticFull(
                    previous,
                )))
            });
        }
        self.lsp
            .semantic
            .range_due
            .into_iter()
            .chain(self.lsp.semantic.full_due)
            .min()
    }

    /// 在后台把服务器的整数数组换算成按行查找的字符范围。
    pub(super) fn lsp_semantic_result(
        &mut self,
        wake: u64,
        pending: &features::Pending,
        tokens: SemanticTokens,
        range: Option<Range<usize>>,
    ) {
        let Some(rope) = self
            .editor
            .document(pending.doc)
            .and_then(|doc| doc.text().rope())
            .cloned()
        else {
            return;
        };
        let hub = self.lsp_hub();
        let options = (hub.borrow().servers())
            .find(|(_, server)| server.wake == wake)
            .and_then(|(_, server)| server.caps.as_ref()?.interactive.semantic.clone());
        let Some(options) = options else {
            return;
        };
        let previous = range
            .is_none()
            .then(|| {
                self.lsp
                    .semantic
                    .entries
                    .get(&pending.doc)
                    .and_then(|entry| entry.full.as_ref())
                    .and_then(|cache| cache.raw.as_ref())
                    .map(Arc::clone)
            })
            .flatten();
        let (doc, revision, encoding) = (pending.doc, pending.revision, pending.encoding);
        let go = self
            .editor
            .document(doc)
            .is_some_and(|doc| doc.highlighter.language().id == "go");
        let work = move || {
            let delta = matches!(tokens, SemanticTokens::Delta { .. });
            let keep_raw = range.is_none() && options.delta;
            let mut cache = decode(
                tokens,
                previous.as_deref().map(Vec::as_slice),
                &options,
                &rope,
                encoding,
                revision,
                keep_raw,
            );
            // 类型引用单独一色是 Go 插件的规则；其它语言仍按普通类型着色。
            if let Some(cache) = cache.as_mut().filter(|_| !go) {
                for item in &mut cache.tokens {
                    if item.token.kind == TokenKind::TypeReference {
                        item.token.kind = TokenKind::Type;
                    }
                }
            }
            SemanticResult {
                wake,
                doc,
                revision,
                range,
                cache,
                delta,
            }
        };
        if let Some(proxy) = self.link.proxy.clone() {
            winc_editor::background::spawn(move || {
                let _ =
                    proxy.send_event(UserEvent::LspTask(Box::new(Background::Semantic(work()))));
            });
        } else {
            self.accept_lsp_semantic(work());
        }
    }

    /// 仅在文档及服务器版本仍匹配时接收标记。
    pub(super) fn accept_lsp_semantic(&mut self, result: SemanticResult) {
        if !self
            .editor
            .document(result.doc)
            .is_some_and(|doc| doc.revision == result.revision && doc.lsp_attached())
            || !(self.link.shared.lsp.borrow().find(result.wake)).is_some_and(|(key, _)| {
                (self.lsp.sessions.get(key)).is_some_and(|s| s.documents.contains_key(&result.doc))
            })
        {
            return;
        }
        let state = &mut self.lsp.semantic;
        let entry = state.entries.entry(result.doc).or_default();
        let Some(cache) = result.cache else {
            if result.delta {
                entry.full = None;
                if state.source == Some((result.doc, result.revision)) {
                    state.full_due = Some(Instant::now());
                }
            }
            return;
        };
        if let Some(range) = result.range {
            // 范围结果只对发出请求时的版本文本有效；之后编辑过的文本由全文结果或平移补上。
            if state.source != Some((result.doc, result.revision))
                || entry
                    .full
                    .as_ref()
                    .is_some_and(|full| full.revision == result.revision)
            {
                return;
            }
            // 视口滚动过的行保留已收到的标记，滚回去时颜色不再重新等待服务器。
            match &mut entry.range {
                Some(base) => extend_range(base, cache, range),
                None => entry.range = Some(cache),
            }
        } else {
            entry.full = Some(cache);
            entry.range = None;
            entry.stale = false;
            if state.source == Some((result.doc, result.revision)) {
                state.range_due = None;
                self.cancel_lsp(Lane::SemanticRange);
            }
        }

        if self.editor.active().is_some_and(|doc| doc.id == result.doc)
            || self
                .editor
                .panes
                .others
                .iter()
                .any(|pane| pane.active == Some(result.doc))
        {
            self.request_redraw();
        }
    }

    /// 全文请求被服务器拒绝或超时后，按倍增的间隔重新请求，同一文档版本至多 [`FULL_RETRIES`] 次。
    pub(super) fn lsp_semantic_failed(&mut self, pending: &features::Pending) {
        let state = &mut self.lsp.semantic;
        if state.source != Some((pending.doc, pending.revision))
            || state.full_due.is_some()
            || state.full_failures >= FULL_RETRIES
        {
            return;
        }
        state.full_failures += 1;
        state.full_due = Some(Instant::now() + FULL_DELAY * (1 << state.full_failures));
    }

    /// 把 `docs` 的标记记为过期并重新请求当前文档的全文标记；新标记到达前仍显示旧标记。
    pub(super) fn refresh_semantic(&mut self, docs: &[DocumentId]) {
        let state = &mut self.lsp.semantic;
        for doc in docs {
            if let Some(entry) = state.entries.get_mut(doc) {
                entry.stale = true;
            }
            // 清除记录的来源后，下一次计时按文档已切换处理，取消进行中的请求并重新排定。
            if state.source.is_some_and(|(id, _)| id == *doc) {
                state.source = None;
            }
        }
    }

    /// 只查询一条可见行，并覆盖该行词法结果中对应的范围。
    pub(crate) fn lsp_highlight_line(
        &self,
        doc: &Document,
        line: usize,
        from: usize,
        len: usize,
        tokens: &mut Vec<Token>,
        merged: &mut Vec<Token>,
    ) {
        let Some(entry) = self.lsp.semantic.entries.get(&doc.id) else {
            return;
        };
        let Some(cache) = entry.latest(doc.revision) else {
            return;
        };
        // 新结果到达之前，旧标记按其后的修改平移，修改所在的行使用词法颜色。
        let (line, limit) = if cache.revision == doc.revision {
            (line, usize::MAX)
        } else {
            match entry.shift(cache, doc).and_then(|shift| shift.map(line)) {
                Some(mapped) => mapped,
                None => return,
            }
        };
        let start = cache.tokens.partition_point(|token| token.line < line);
        let end = cache.tokens.partition_point(|token| token.line <= line);
        let row = &cache.tokens[start..end];
        let row = &row[..row.partition_point(|token| token.token.end <= limit)];
        overlay(tokens, merged, row, from, len);
    }

    /// 测试中区分已经到达的全文标记和临时可见范围。
    #[cfg(all(test, unix))]
    pub(in crate::app) fn lsp_full_semantic_is_current(&self) -> bool {
        self.editor.active().is_some_and(|doc| {
            self.lsp
                .semantic
                .entries
                .get(&doc.id)
                .and_then(|entry| entry.full.as_ref())
                .is_some_and(|cache| cache.revision == doc.revision)
        })
    }

    /// 文档分离时丢弃该文档的标记和增量标识。
    pub(super) fn forget_semantic(&mut self, doc: DocumentId) {
        self.lsp.semantic.entries.remove(&doc);
        if self
            .lsp
            .semantic
            .source
            .is_some_and(|source| source.0 == doc)
        {
            self.lsp.semantic.source = None;
        }
    }
}

/// 校验增量的界限后在原数组上合并。多个编辑的位置均以原数组为准。
fn delta_data(previous: &[u32], mut edits: Vec<winc_lsp::SemanticEdit>) -> Option<Vec<u32>> {
    edits.sort_by_key(|edit| edit.start);
    let mut check = 0_usize;
    let mut deleted = 0_usize;
    let mut inserted = 0_usize;
    for edit in &edits {
        if edit.start < check {
            return None;
        }
        check = edit.start.checked_add(edit.delete)?;
        if check > previous.len() {
            return None;
        }
        deleted += edit.delete;
        inserted = inserted.checked_add(edit.data.len())?;
    }
    let len = (previous.len() - deleted).checked_add(inserted)?;
    let mut data = Vec::with_capacity(len);
    let mut from = 0;
    for edit in edits {
        data.extend_from_slice(&previous[from..edit.start]);
        from = edit.start + edit.delete;
        data.extend(edit.data);
    }
    data.extend_from_slice(&previous[from..]);
    Some(data)
}

/// 按修饰符修正主题类别。
///
/// 语言内置符号（Go 的 `nil`、`len` 等，服务器标 `defaultLibrary`）用内置色；
/// 只读标识符（Go 的常量，服务器标 `readonly`）用 `GoLand` 的 `DEFAULT_CONSTANT`
/// 落到常量色；带 `definition`/`declaration` 修饰的函数名和类型名分别是声明，其余的函数
/// 是调用、其余的类型是引用。
fn modified(
    kind: TokenKind,
    bits: u32,
    builtin: u32,
    readonly: u32,
    declaration: u32,
) -> TokenKind {
    if bits & builtin != 0 {
        return TokenKind::Builtin;
    }
    let declared = bits & declaration != 0;
    match kind {
        TokenKind::Variable if bits & readonly != 0 => TokenKind::Constant,
        TokenKind::Function if declared => TokenKind::FunctionDeclaration,
        TokenKind::Type if declared => TokenKind::TypeDeclaration,
        TokenKind::Type => TokenKind::TypeReference,
        other => other,
    }
}

/// 将压缩的相对位置解码成行内字符范围，忽略无法映射样式的类别。
fn decode(
    tokens: SemanticTokens,
    previous: Option<&[u32]>,
    options: &SemanticOptions,
    rope: &Rope,
    encoding: PositionEncoding,
    revision: u64,
    keep_raw: bool,
) -> Option<Cache> {
    let (result_id, mut raw) = match tokens {
        SemanticTokens::Full { id, data } => (id, data),
        SemanticTokens::Delta { id, edits } => (id, delta_data(previous?, edits)?),
    };
    if !raw.len().is_multiple_of(5) {
        return None;
    }
    let kinds: Vec<_> = options.types.iter().map(|name| token_kind(name)).collect();
    let bit = |name| {
        options
            .modifiers
            .iter()
            .position(|item| item == name)
            .and_then(|n| 1_u32.checked_shl(n as u32))
            .unwrap_or(0)
    };
    let builtin = bit("defaultLibrary");
    let readonly = bit("readonly");
    let declaration = bit("declaration") | bit("definition");
    let mut line = 0_usize;
    let mut col = 0_usize;
    let mut out: Vec<LineToken> = Vec::with_capacity(raw.len() / 5);
    for [down, offset, len, kind, bits] in raw.as_chunks::<5>().0 {
        line = line.checked_add(*down as usize)?;
        col = if *down == 0 {
            col.checked_add(*offset as usize)?
        } else {
            *offset as usize
        };
        let Some(mut kind) = kinds.get(*kind as usize).copied().flatten() else {
            continue;
        };
        kind = modified(kind, *bits, builtin, readonly, declaration);
        let Some(start) = encoding.offset(
            rope,
            Position {
                line,
                character: col,
            },
        ) else {
            continue;
        };
        let Some(end) = encoding.offset(
            rope,
            Position {
                line,
                character: col.checked_add(*len as usize)?,
            },
        ) else {
            continue;
        };
        let line_start = rope.line_to_char(line);
        let (start, end) = (start - line_start, end - line_start);
        // 导入路径里的包名会被标成命名空间，但那里是字符串字面量，保持字符串着色。
        if kind == TokenKind::Namespace && quoted(rope, line_start, start, end) {
            continue;
        }
        if start < end
            && !out
                .last()
                .is_some_and(|last| last.line == line && last.token.end > start)
        {
            out.push(LineToken {
                line,
                token: Token { start, end, kind },
            });
        }
    }
    out.shrink_to_fit();
    let (result_id, raw) = if keep_raw && result_id.is_some() {
        raw.shrink_to_fit();
        (result_id, Some(Arc::new(raw)))
    } else {
        (None, None)
    };
    Some(Cache {
        revision,
        lines: rope.len_lines(),
        result_id,
        raw,
        tokens: out,
    })
}

/// 将服务器的标准标记类别映射到现有主题槽位。
fn token_kind(name: &str) -> Option<TokenKind> {
    use TokenKind as K;
    Some(match name {
        "namespace" => K::Namespace,
        "type" | "class" | "enum" | "interface" | "struct" | "typeParameter" => K::Type,
        "parameter" | "variable" => K::Variable,
        "property" | "event" => K::Property,
        "enumMember" => K::Builtin,
        "function" | "method" | "macro" => K::Function,
        "keyword" | "modifier" => K::Keyword,
        "comment" => K::Comment,
        "string" | "regexp" => K::String,
        "number" => K::Number,
        "operator" => K::Separator,
        "decorator" => K::Decorator,
        _ => return None,
    })
}

/// 语义标记是否整段落在引号里。
///
/// 导入路径里的包名会被服务端标成命名空间，但那一段是字符串字面量，应当保持字符串着色。
fn quoted(rope: &Rope, line_start: usize, start: usize, end: usize) -> bool {
    let is_quote = |c: Option<char>| matches!(c, Some('"' | '`'));
    is_quote(
        start
            .checked_sub(1)
            .and_then(|i| rope.get_char(line_start + i)),
    ) && is_quote(rope.get_char(line_start + end))
}

/// 把一行中与显示范围 `from..from + len`（字符，相对行首）相交的标记叠加到词法结果上。
///
/// 范围截止于 [`MAX_LINE_CHARS`]，与词法着色的上限相同；按二分查找定位，只遍历范围内的标记。
fn overlay(
    tokens: &mut Vec<Token>,
    merged: &mut Vec<Token>,
    row: &[LineToken],
    from: usize,
    len: usize,
) {
    let to = from.saturating_add(len).min(MAX_LINE_CHARS);
    if to <= from {
        return;
    }
    // 同一行的标记按起点排列且互不重叠，终点同样有序。
    let start = row.partition_point(|token| token.token.end <= from);
    let end = row
        .partition_point(|token| token.token.start < to)
        .max(start);
    if start < end {
        merge(tokens, merged, &row[start..end], from, to - from);
    }
}

/// 把新的可见范围标记并入已有缓存：视口内的行整段替换，视口外的行保留。
///
/// 同一版本里空的范围结果（服务器尚未准备好，或该段没有需要覆盖的词法）不覆盖已有标记，
/// 滚动回来时颜色不会退掉；版本文本不同时整份替换，旧标记不再适用。
fn extend_range(base: &mut Cache, fresh: Cache, range: Range<usize>) {
    if base.revision != fresh.revision {
        *base = fresh;
        return;
    }
    if fresh.tokens.is_empty() {
        return;
    }
    // 服务器忽略范围时返回整份标记，直接替换比按行拼接更稳。
    let inside = fresh
        .tokens
        .first()
        .is_none_or(|token| token.line >= range.start)
        && fresh
            .tokens
            .last()
            .is_none_or(|token| token.line < range.end);
    if !inside {
        *base = fresh;
        return;
    }
    let start = base
        .tokens
        .partition_point(|token| token.line < range.start);
    let end = base.tokens.partition_point(|token| token.line < range.end);
    base.tokens.splice(start..end, fresh.tokens);
}

/// 线性合并两组有序标记，保留语义范围之间的词法颜色。
fn merge(
    tokens: &mut Vec<Token>,
    merged: &mut Vec<Token>,
    semantic: &[LineToken],
    from: usize,
    len: usize,
) {
    merged.clear();
    let mut lexer = tokens.drain(..).peekable();
    for item in semantic {
        let mut item = item.token;
        item.start = item.start.saturating_sub(from);
        item.end = item.end.saturating_sub(from).min(len);
        if item.start >= item.end {
            continue;
        }
        while let Some(token) = lexer.peek_mut().filter(|token| token.start < item.end) {
            if token.start < item.start {
                merged.push(Token {
                    end: token.end.min(item.start),
                    ..*token
                });
            }
            if token.end > item.end {
                token.start = item.end;
                break;
            }
            lexer.next();
        }
        merged.push(item);
    }
    merged.extend(lexer);
    std::mem::swap(tokens, merged);
}

/// 常量（`readonly`）落到常量色，内置符号（`defaultLibrary`）仍用内置色，函数与类型按
/// `definition` 区分声明和调用/引用。
#[cfg(test)]
#[test]
fn semantic_modifiers_pick_the_goland_category() {
    let (builtin, readonly, definition) = (1_u32 << 0, 1_u32 << 1, 1_u32 << 2);
    let kind = |kind, bits| modified(kind, bits, builtin, readonly, definition);
    // 变量、参数：正文色。
    assert_eq!(kind(TokenKind::Variable, 0), TokenKind::Variable);
    // 常量：常量色。
    assert_eq!(kind(TokenKind::Variable, readonly), TokenKind::Constant);
    // 内置符号优先：Go 的 `nil` 同时带两个修饰符，仍显示为内置色。
    assert_eq!(kind(TokenKind::Variable, builtin), TokenKind::Builtin);
    assert_eq!(
        kind(TokenKind::Variable, builtin | readonly),
        TokenKind::Builtin
    );
    // 函数：带 `definition` 的是声明，否则是调用。
    assert_eq!(kind(TokenKind::Function, 0), TokenKind::Function);
    assert_eq!(
        kind(TokenKind::Function, definition),
        TokenKind::FunctionDeclaration
    );
    // 类型：带 `definition` 的是声明，否则是引用；内置类型仍是内置色。
    assert_eq!(kind(TokenKind::Type, 0), TokenKind::TypeReference);
    assert_eq!(
        kind(TokenKind::Type, definition),
        TokenKind::TypeDeclaration
    );
    assert_eq!(kind(TokenKind::Type, builtin), TokenKind::Builtin);
}

/// 检查连续绘制时复用两个缓冲区，并保留可见范围内的词法颜色。
#[cfg(test)]
#[test]
fn merge_reuses_buffers_across_rows() {
    let token = |start, end, kind| Token { start, end, kind };
    let lexical = token(0, 8, TokenKind::String);
    let semantic = [
        token(0, 2, TokenKind::Function),
        token(4, 7, TokenKind::Function),
        token(9, 16, TokenKind::Variable),
    ]
    .map(|token| LineToken { line: 0, token });
    let expected = [
        token(0, 1, TokenKind::String),
        token(1, 4, TokenKind::Function),
        token(4, 6, TokenKind::String),
        token(6, 8, TokenKind::Variable),
    ];
    let mut tokens = Vec::with_capacity(8);
    let mut merged = Vec::new();
    tokens.push(lexical);
    merge(&mut tokens, &mut merged, &semantic, 3, 8);
    assert_eq!(tokens, expected);
    let mut buffers = [tokens.as_ptr(), merged.as_ptr()];
    for _ in 0..32 {
        tokens.clear();
        tokens.push(lexical);
        merge(&mut tokens, &mut merged, &semantic, 3, 8);
        buffers.swap(0, 1);
        assert_eq!([tokens.as_ptr(), merged.as_ptr()], buffers);
        assert_eq!(tokens, expected);
        assert!(merged.is_empty());
    }
}

/// 检查叠加只处理与显示范围相交的标记，且不超过词法着色的上限。
#[cfg(test)]
#[test]
fn overlay_stops_at_the_row_and_the_line_cap() {
    let token = |start, end| Token {
        start,
        end,
        kind: TokenKind::Function,
    };
    let cap = MAX_LINE_CHARS;
    let row =
        [(0, 2), (5, 8), (cap - 2, cap + 3), (cap + 5, cap + 9)].map(|(start, end)| LineToken {
            line: 0,
            token: token(start, end),
        });
    let (mut tokens, mut merged) = (Vec::new(), Vec::new());
    overlay(&mut tokens, &mut merged, &row, 4, usize::MAX);
    assert_eq!(tokens, [token(1, 4), token(cap - 6, cap - 4)]);
    tokens.clear();
    overlay(&mut tokens, &mut merged, &row, cap + 1, 20);
    assert!(tokens.is_empty());
}

/// 检查修改之前、之后和所在的行分别保留、平移和丢弃旧标记。
#[cfg(test)]
#[test]
fn shift_maps_lines_around_an_edit() {
    let edit = |old: Range<usize>, new: Range<usize>| ByteEdit { old, new };
    // 原文 "a\nfn main\nb\n"，在第 1 行列 1 插入 "x\ny"。
    let now = Rope::from_str("a\nfx\nyn main\nb\n");
    let shift = Shift::new(&now, &edit(3..3, 3..6), 4).unwrap();
    assert_eq!(shift.map(0), Some((0, usize::MAX)));
    assert_eq!(shift.map(1), Some((1, 1)));
    assert_eq!(shift.map(2), None);
    assert_eq!(shift.map(3), Some((2, usize::MAX)));
    // 原文 "a\nfn main\n"，在第 1 行行首插入一整行，原来的这一行整体下移。
    let now = Rope::from_str("a\nnew\nfn main\n");
    let shift = Shift::new(&now, &edit(2..2, 2..6), 3).unwrap();
    assert_eq!(shift.map(1), Some((1, 0)));
    assert_eq!(shift.map(2), Some((1, usize::MAX)));
    // 原文 "a\nb\nc\n"，删除第 0 行的换行合并两行，其后的行上移。
    let now = Rope::from_str("ab\nc\n");
    let shift = Shift::new(&now, &edit(1..2, 1..1), 4).unwrap();
    assert_eq!(shift.map(0), Some((0, 1)));
    assert_eq!(shift.map(1), Some((2, usize::MAX)));
}

/// 检查范围缓存释放原始数组、全文增量基准保留并收缩缓冲区，且后续增量仍可合并。
#[cfg(test)]
#[test]
fn range_cache_drops_raw_data_while_full_delta_base_applies_edits() {
    let options = SemanticOptions {
        types: vec!["function".into(), "variable".into(), "unknown".into()],
        modifiers: vec![],
        full: true,
        delta: true,
        range: true,
    };
    let rope = Rope::from_str("fn alpha(beta) {}\n");
    let mut padded = Vec::with_capacity(64);
    padded.extend_from_slice(&[
        0, 3, 5, 0, 0, // alpha，对应 Function
        0, 6, 4, 1, 0, // beta，对应 Variable
        0, 5, 1, 2, 0, // 未映射类别，解码时跳过
    ]);

    // 范围缓存不作为增量基准，解码后释放原始数组并收缩标记缓冲。
    let range = decode(
        SemanticTokens::Full {
            id: Some("range-1".into()),
            data: padded.clone(),
        },
        None,
        &options,
        &rope,
        PositionEncoding::Utf32,
        1,
        false,
    )
    .unwrap();
    assert!(range.raw.is_none());
    assert!(range.result_id.is_none());
    assert_eq!(range.tokens.len(), 2);
    assert_eq!(range.tokens.capacity(), range.tokens.len());
    assert_eq!(
        range.tokens[0].token,
        Token {
            start: 3,
            end: 8,
            kind: TokenKind::Function,
        }
    );
    assert_eq!(
        range.tokens[1].token,
        Token {
            start: 9,
            end: 13,
            kind: TokenKind::Variable,
        }
    );

    // 缺少标识的全文结果同样无法用于增量，不保留原始数组。
    let full_without_id = decode(
        SemanticTokens::Full {
            id: None,
            data: padded.clone(),
        },
        None,
        &options,
        &rope,
        PositionEncoding::Utf32,
        1,
        true,
    )
    .unwrap();
    assert!(full_without_id.raw.is_none());
    assert!(full_without_id.result_id.is_none());
    assert_eq!(full_without_id.tokens.len(), 2);
    assert_eq!(
        full_without_id.tokens.capacity(),
        full_without_id.tokens.len()
    );

    // 带标识的全文结果保留紧凑原始数组，并收缩到实际长度。
    let full = decode(
        SemanticTokens::Full {
            id: Some("v1".into()),
            data: padded,
        },
        None,
        &options,
        &rope,
        PositionEncoding::Utf32,
        1,
        true,
    )
    .unwrap();
    assert_eq!(full.result_id.as_deref(), Some("v1"));
    let raw = full.raw.as_ref().unwrap();
    assert_eq!(raw.len(), 15);
    assert_eq!(raw.capacity(), raw.len());
    assert_eq!(full.tokens.len(), 2);
    assert_eq!(full.tokens.capacity(), full.tokens.len());

    // 基于全文原始数组应用增量，把 beta 改为 Function 并新增标记。
    let updated_rope = Rope::from_str("fn alpha(beta) { gamma }\n");
    let delta = decode(
        SemanticTokens::Delta {
            id: Some("v2".into()),
            edits: vec![
                winc_lsp::SemanticEdit {
                    start: 8,
                    delete: 1,
                    data: vec![0],
                },
                winc_lsp::SemanticEdit {
                    start: 15,
                    delete: 0,
                    data: vec![0, 3, 5, 1, 0],
                },
            ],
        },
        Some(raw.as_slice()),
        &options,
        &updated_rope,
        PositionEncoding::Utf32,
        2,
        true,
    )
    .unwrap();
    assert_eq!(delta.result_id.as_deref(), Some("v2"));
    let delta_raw = delta.raw.as_ref().unwrap();
    assert_eq!(delta_raw.len(), 20);
    assert_eq!(delta_raw.capacity(), delta_raw.len());
    assert_eq!(delta.tokens.len(), 3);
    assert_eq!(delta.tokens.capacity(), delta.tokens.len());
    assert_eq!(delta.tokens[1].token.kind, TokenKind::Function);
    assert_eq!(
        delta.tokens[2].token,
        Token {
            start: 17,
            end: 22,
            kind: TokenKind::Variable,
        }
    );

    // 越界或重叠的增量编辑会被拒绝。
    assert!(
        decode(
            SemanticTokens::Delta {
                id: Some("v3".into()),
                edits: vec![
                    winc_lsp::SemanticEdit {
                        start: 0,
                        delete: 10,
                        data: vec![],
                    },
                    winc_lsp::SemanticEdit {
                        start: 5,
                        delete: 5,
                        data: vec![],
                    },
                ],
            },
            Some(delta_raw.as_slice()),
            &options,
            &updated_rope,
            PositionEncoding::Utf32,
            3,
            true,
        )
        .is_none()
    );
}

/// 范围结果按行并入已有缓存：滚动过的行保留，空结果不覆盖，版本变化时整份替换。
#[cfg(test)]
#[test]
fn ranges_accumulate_across_scrolling() {
    let cache = |revision: u64, tokens: Vec<(usize, usize, usize, TokenKind)>| Cache {
        revision,
        lines: 3,
        result_id: None,
        raw: None,
        tokens: tokens
            .into_iter()
            .map(|(line, start, end, kind)| LineToken {
                line,
                token: Token { start, end, kind },
            })
            .collect(),
    };
    let mut base = cache(1, vec![(0, 0, 1, TokenKind::Function)]);
    extend_range(
        &mut base,
        cache(1, vec![(1, 0, 3, TokenKind::Variable)]),
        1..2,
    );
    assert_eq!(
        base.tokens
            .iter()
            .map(|token| token.line)
            .collect::<Vec<_>>(),
        [0, 1]
    );
    // 同一版本的空范围结果不清掉已收到的标记。
    extend_range(&mut base, cache(1, Vec::new()), 0..1);
    assert_eq!(base.tokens.len(), 2);
    // 版本变化时旧标记不再适用，整份替换。
    extend_range(&mut base, cache(2, vec![(2, 0, 2, TokenKind::Type)]), 1..2);
    assert_eq!(base.revision, 2);
    assert_eq!(base.tokens.len(), 1);
    assert_eq!(base.tokens[0].line, 2);
}

/// 导入路径里的包名被标成命名空间时，仍然按字符串着色，不跟着代码里的包名变黄。
#[cfg(test)]
#[test]
fn namespace_inside_quotes_keeps_the_string_color() {
    let options = SemanticOptions {
        types: vec!["namespace".into()],
        modifiers: vec![],
        full: true,
        delta: false,
        range: true,
    };
    let rope = Rope::from_str("import (\n\t\"fmt\"\n\tfmt.Println()\n)\n");
    let cache = decode(
        SemanticTokens::Full {
            id: None,
            data: vec![
                1, 2, 3, 0, 0, // "fmt" 里的 fmt
                1, 1, 3, 0, 0, // fmt.Println 的 fmt
            ],
        },
        None,
        &options,
        &rope,
        PositionEncoding::Utf32,
        1,
        false,
    )
    .unwrap();
    assert_eq!(cache.tokens.len(), 1);
    assert_eq!(cache.tokens[0].line, 2);
    assert_eq!(
        cache.tokens[0].token,
        Token {
            start: 1,
            end: 4,
            kind: TokenKind::Namespace,
        }
    );
}
