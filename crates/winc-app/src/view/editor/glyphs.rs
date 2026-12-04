//! 字形：按语法着色绘制一行文字，以及自动换行的分段与显示列的计算。

use winc_config::RenderWhitespace;

use super::*;
use crate::app::editor::NAMES_CACHE_DOCS;
use crate::view::shaped::{self, SHAPED_RUN};

/// 标出删除位置：在 `(x, y)` 所在的行间分界上绘制一个朝右的小三角，`lit` 为真时尺寸大一号。
pub(super) fn draw_deleted_mark(
    frame: &mut Frame<'_>,
    (x, y): (f32, f32),
    color: Color,
    lit: bool,
    clip: Rect,
) {
    let half = if lit { 5.0 } else { 4.0 };
    for i in 0..half as usize {
        let h = (half - i as f32) * 2.0;
        let column = Rect::new(x + i as f32, y - h / 2.0, 1.0, h);
        frame.rect_clipped(column, 0.0, color, clip);
    }
}

/// 返回代码中 `kind` 类文字的等宽字体，按设置为注释使用斜体。
pub(in crate::view) fn token_font(kind: TokenKind, size: f32, italic_comments: bool) -> Font {
    let mut font = Font::mono(size);
    font.italic = italic_comments && kind == TokenKind::Comment;
    font
}

/// 按升序且互不重叠的列范围 `faded` 判断各列是否变淡；列须按升序查询。
struct Fade<'a> {
    /// 变淡的列范围。
    ranges: &'a [Range<usize>],
    /// 第一个终点在已查询的列之后的范围。
    next: usize,
}

impl<'a> Fade<'a> {
    /// 创建从第 0 列开始查询的状态。
    fn new(ranges: &'a [Range<usize>]) -> Self {
        Self { ranges, next: 0 }
    }

    /// 返回第 `col` 列是否变淡，以及与第 `col` 列状态相同的一段的终点（不含）。
    fn at(&mut self, col: usize) -> (bool, usize) {
        while self.ranges.get(self.next).is_some_and(|r| r.end <= col) {
            self.next += 1;
        }
        match self.ranges.get(self.next) {
            Some(r) if r.start <= col => (true, r.end),
            Some(r) => (false, r.start),
            None => (false, usize::MAX),
        }
    }
}

/// 绘制自动换行时一行中的一段（`range` 范围内的字符），从第 `start` 格开始（后续各段先留出缩进），
/// 基线为 `baseline`，返回绘制结束时的格数。`faded` 中的列改用 [`Palette::text_dim`]。
pub(super) fn draw_glyph_run(
    app: &App,
    frame: &mut Frame<'_>,
    (chars, range): (&[char], Range<usize>),
    (tokens, faded): (&[winc_syntax::Token], &[Range<usize>]),
    (origin_x, start, baseline): (f32, usize, f32),
    tab_width: usize,
    clip: Rect,
) -> usize {
    let p = &*app.palette;
    let cell = app.metrics.cell;
    let italic_comments = app.italic_comments();
    let mut cells = start;
    let mut token = tokens.partition_point(|t| t.end <= range.start);
    // emoji 序列随首字符整体绘制；`joined` 之前的字符已经绘制。
    let mut joined = range.start;
    let mut behind = text::Behind::before(chars, range.start);
    // 需要整形的一段文字绘制到本段末尾为止，下一段从断开处接着绘制。
    let segment = &chars[..range.end];
    let mut fade = Fade::new(faded);
    for col in range {
        let c = chars[col];
        let width = behind.cells(c, cells, tab_width);
        let x = origin_x + cells as f32 * cell;
        cells += width;
        if c == ' ' || c == '\t' || x > clip.right() || col < joined {
            continue;
        }
        while tokens.get(token).is_some_and(|t| t.end <= col) {
            token += 1;
        }
        let kind = tokens
            .get(token)
            .filter(|t| t.start <= col)
            .map_or(TokenKind::Text, |t| t.kind);
        let font = (token_font(kind, app.fonts.code, italic_comments), cell);
        let color = match fade.at(col).0 {
            true => p.text_dim,
            false => p.token(kind),
        };
        joined = col + draw_grid_char(frame, font, (x, baseline), (segment, col), color, clip);
    }
    cells
}

/// 计算自动换行时一行中列 `from..to` 的文本所在的各段，对每段调用 `f(段号, 起点格, 终点格)`。
///
/// 格从行的左边起数（后续各段的缩进计入其中）。非最后一段绘制到该段末尾，而不是下一段的开头；
/// 终点正好落在分段处时计入前一段末尾，下一段开头不会多出一块。
pub(super) fn wrapped_spans(
    chars: &[char],
    breaks: &winc_core::wrap::Breaks,
    (from, to): (usize, usize),
    tab_width: usize,
    mut f: impl FnMut(usize, usize, usize),
) {
    let to = to.min(chars.len());
    let from = from.min(to);
    let first = breaks.row_of(from);
    let last = if to > from {
        breaks.row_of(to - 1)
    } else {
        first
    };
    for part in first..=last {
        let range = breaks.range(part, chars.len());
        let cell_at = |col: usize| {
            text::slice_cells(&chars[range.start..col], breaks.indent_of(part), tab_width)
        };
        f(
            part,
            cell_at(from.max(range.start)),
            cell_at(to.min(range.end).max(range.start)),
        );
    }
}

/// 第 `col` 列的空格或制表符在 `mode` 下是否显示。
///
/// `boundary` 是行首空白结束或行尾空白开始的列，`selected` 表示该列是否在选区内。
pub(in crate::view) fn whitespace_shown(
    mode: RenderWhitespace,
    col: usize,
    boundary: usize,
    selected: impl FnOnce() -> bool,
) -> bool {
    match mode {
        RenderWhitespace::None => false,
        RenderWhitespace::Selection => selected(),
        RenderWhitespace::Leading => col < boundary,
        RenderWhitespace::Trailing => col >= boundary,
        RenderWhitespace::All => true,
    }
}

/// 返回绘制行首或行尾空白时所需的边界列。
pub(in crate::view) fn whitespace_boundary(mode: RenderWhitespace, chars: &[char]) -> usize {
    match mode {
        RenderWhitespace::Leading => chars.iter().take_while(|c| matches!(c, ' ' | '\t')).count(),
        RenderWhitespace::Trailing => trailing_whitespace(chars),
        _ => chars.len(),
    }
}

/// 返回 `chars` 行尾空白开始的列；行尾没有空白时是行长。
pub(in crate::view) fn trailing_whitespace(chars: &[char]) -> usize {
    chars.len()
        - chars
            .iter()
            .rev()
            .take_while(|c| matches!(c, ' ' | '\t'))
            .count()
}

/// 绘制一个空白符：空格为单元格中央的小圆点，制表符为占满其宽度的箭头。
///
/// `x`、`y` 是该字符的左上角，`width` 是其宽度（逻辑像素）。颜色取自缩进参考线，明显淡于文字。
pub(in crate::view) fn draw_whitespace_mark(
    app: &App,
    frame: &mut Frame<'_>,
    c: char,
    (x, y): (f32, f32),
    width: f32,
    clip: Rect,
) {
    /// 空格圆点的直径（逻辑像素）。
    const DOT: f32 = 2.0;
    /// 制表符箭头两端的留白（逻辑像素）。
    const TAB_PAD: f32 = 2.0;
    let color = app.palette.indent_guide_active;
    let mid = y + app.fonts.line_height / 2.0;
    if c == ' ' {
        let dot = Rect::new(x + width / 2.0 - DOT / 2.0, mid - DOT / 2.0, DOT, DOT);
        frame.rect_clipped(dot, DOT / 2.0, color, clip);
    } else {
        let shaft = Rect::new(
            x + TAB_PAD,
            mid - 0.5,
            (width - 2.0 * TAB_PAD).max(1.0),
            1.0,
        );
        frame.rect_clipped(shaft, 0.0, color, clip);
        let head = (shaft.right() - app.metrics.cell / 4.0, mid);
        crate::icons::chevron(
            frame,
            head,
            app.metrics.cell / 2.0,
            crate::icons::Direction::Right,
            color,
            clip,
        );
    }
}

/// 绘制一行的字符，按 `tokens` 着色，返回本行占用的格数。
#[allow(clippy::too_many_arguments)]
pub(in crate::view) fn draw_glyphs(
    app: &App,
    frame: &mut Frame<'_>,
    chars: &[char],
    tokens: &[winc_syntax::Token],
    origin_x: f32,
    baseline: f32,
    tab_width: usize,
    clip: Rect,
) -> usize {
    let text = (chars, tokens, &[][..]);
    draw_faded_glyphs(app, frame, text, (origin_x, baseline), tab_width, clip)
}

/// 绘制一行的字符，按 `tokens` 着色，`faded`（升序且互不重叠的列范围）中的列改用
/// [`Palette::text_dim`]；返回本行占用的格数。
pub(in crate::view) fn draw_faded_glyphs(
    app: &App,
    frame: &mut Frame<'_>,
    (chars, tokens, faded): (&[char], &[winc_syntax::Token], &[Range<usize>]),
    (origin_x, baseline): (f32, f32),
    tab_width: usize,
    clip: Rect,
) -> usize {
    let p = &*app.palette;
    let mut fade = Fade::new(faded);
    let cell = app.metrics.cell;
    let ligatures = app.config.editor_font_ligatures == Some(true);
    let italic_comments = app.italic_comments();
    let mut cells = 0;
    let mut token = 0;
    // emoji 序列和连字的一段随首字符整体绘制；`joined` 之前的字符已经绘制。
    let mut joined = 0;
    let mut behind = text::Behind::default();

    for (col, &c) in chars.iter().enumerate() {
        let width = behind.cells(c, cells, tab_width);
        let x = origin_x + cells as f32 * cell;
        cells += width;

        if x > clip.right() {
            break;
        }

        if c == ' ' || c == '\t' || col < joined {
            continue;
        }
        // 序列和字素簇的首字符在裁剪框左侧时仍需绘制：合成的图形可能延伸到裁剪框内。
        let joins = |n: char| n >= '\u{200d}' || text::shaping::needs_shaping(n);
        if x + width as f32 * cell < clip.x && !chars.get(col + 1).is_some_and(|&n| joins(n)) {
            continue;
        }

        while tokens.get(token).is_some_and(|t| t.end <= col) {
            token += 1;
        }

        let current = tokens.get(token).filter(|t| t.start <= col);
        let kind = current.map_or(TokenKind::Text, |t| t.kind);
        let font = (token_font(kind, app.fonts.code, italic_comments), cell);
        let (dim, fade_end) = fade.at(col);
        let color = if dim { p.text_dim } else { p.token(kind) };
        let at = (x, baseline);
        // 连字只在同一种颜色之内：到所在记号的末尾，或到下一个记号的开头；也不跨过变淡的边界。
        let limit = match current {
            Some(t) => t.end,
            None => tokens.get(token).map_or(chars.len(), |t| t.start),
        }
        .min(fade_end);
        if ligatures && let Some(end) = ligature_run(chars, col, limit) {
            let run: String = chars[col..end].iter().collect();
            if frame.cell_ligatures(font.0, at, cell, &run, color, clip) {
                joined = end;
                continue;
            }
        }
        joined = col + draw_grid_char(frame, font, at, (chars, col), color, clip);
    }
    cells
}

/// 一段连字最多的字符数（字符）：更长的连续符号（如分隔线）分段整形，缓存的键不至过长。
///
/// 取自调参：编程字体中最长的连字（如 `<!--`、`|||>`）远短于此。
const LIGATURE_RUN: usize = 32;

/// 返回从 `col` 起、在 `limit` 之前的一段相邻符号的末尾（不含）；不足两个字符时返回 `None`。
///
/// 只取 ASCII 标点：编程字体的连字都由标点组成，字母、数字和其他文字逐字符绘制，不必整形。
fn ligature_run(chars: &[char], col: usize, limit: usize) -> Option<usize> {
    let limit = limit.min(chars.len()).min(col + LIGATURE_RUN);
    let len = (chars[col..limit].iter())
        .take_while(|c| c.is_ascii_punctuation())
        .count();
    (len >= 2).then_some(col + len)
}

/// 绘制 CSV、TSV 的一行：每个字符绘制在对齐之后的单元格内，各列的颜色和分隔符的颜色与按原文
/// 排布时相同（见 [`winc_syntax::columns`]）。
///
/// 返回绘制结束时的格数。
pub(super) fn draw_columns(
    app: &App,
    frame: &mut Frame<'_>,
    (chars, positions, fields, separator): (&[char], &[usize], &[usize], char),
    origin_x: f32,
    baseline: f32,
    clip: Rect,
) -> usize {
    use winc_syntax::columns::COLUMN_KINDS;
    let p = &*app.palette;
    let cell = app.metrics.cell;
    let mut joined = 0;
    for (col, &c) in chars.iter().enumerate() {
        let (start, end) = (positions[col], positions[col + 1]);
        let x = origin_x + start as f32 * cell;
        if x > clip.right() {
            break;
        }
        if c.is_whitespace() || x + (end - start) as f32 * cell < clip.x || col < joined {
            continue;
        }
        let field = fields[col];
        // 分隔符：其后的字符属于下一列（分隔符是行内最后一个字符时，其后没有字符）。
        let is_separator = c == separator && fields.get(col + 1).is_none_or(|&next| next != field);
        let color = if is_separator {
            p.token(TokenKind::Separator)
        } else {
            p.token(COLUMN_KINDS[field % COLUMN_KINDS.len()])
        };
        // 按字符自身的宽度绘制，不计入为对齐而留出的空白。
        let font = (Font::mono(app.fonts.code), cell);
        joined = col + draw_grid_char(frame, font, (x, baseline), (chars, col), color, clip);
    }
    positions.last().copied().unwrap_or(0)
}

impl App {
    /// 为文档 `doc` 第 `line` 行的字符 `chars` 着色，结果写入 `tokens`，返回下一行行首的状态；
    /// 长行的结果跨帧复用（[`LineTokens`]）。
    pub(super) fn highlight_cached(
        &self,
        doc: &winc_editor::Document,
        line: usize,
        language: &'static winc_syntax::Language,
        chars: &[char],
        state: LineState,
        tokens: &mut Vec<winc_syntax::Token>,
    ) -> LineState {
        // 表格不做语法着色，按列着色；按列对齐时由 `draw_columns` 逐字符着色，颜色相同。
        if let Some(separator) = doc.delimiter() {
            winc_syntax::columns::column_tokens(chars, separator, tokens);
            return state;
        }
        if chars.len() < LONG_TOKENS_MIN {
            return winc_syntax::highlight_line(language, chars, state, tokens);
        }
        let key = (doc.id, doc.revision, line, chars.len(), state, language.id);
        let mut cache = self.caches.line_tokens.borrow_mut();
        if let Some(i) = cache.entries.iter().position(|(k, ..)| *k == key) {
            let entry = cache.entries.remove(i);
            tokens.clear();
            tokens.extend_from_slice(&entry.1);
            let next = entry.2;
            cache.entries.push(entry);
            return next;
        }
        let next = winc_syntax::highlight_line(language, chars, state, tokens);
        if cache.entries.len() >= LONG_TOKENS_LINES {
            cache.entries.remove(0);
        }
        cache.entries.push((key, tokens.clone(), next));
        next
    }

    /// 用整份文字里扫到的 Go 名字补足词法认不出的标识符：包名、变量、函数、类型和常量。
    ///
    /// 语言服务器的语义标记随后覆盖这些颜色；服务器加载或返回较慢时，打开文件就能看到接近
    /// 编辑器语义着色的结果。扫描按文档版本缓存，滚动和逐行重绘不会重复计算。
    pub(super) fn tint_line_names(
        &self,
        doc: &winc_editor::Document,
        language: &'static winc_syntax::Language,
        chars: &[char],
        tokens: &mut Vec<winc_syntax::Token>,
    ) {
        if language.id != "go" {
            return;
        }
        let Some(rope) = doc.text().rope() else {
            return;
        };
        // 超大文件不扫描：整份文字的名字只用于语言服务器到达前的近似，逐字扫描不划算。
        if rope.len_chars() > NAMES_MAX_CHARS {
            return;
        }
        let mut cache = self.caches.names.borrow_mut();
        let at = cache
            .iter()
            .position(|(id, revision, _)| *id == doc.id && *revision == doc.revision);
        let at = match at {
            // 命中时移到末尾，最近使用的文档在缓存满时最后被淘汰。
            Some(at) => {
                let entry = cache.remove(at);
                cache.push(entry);
                cache.len() - 1
            }
            None => {
                let hints =
                    winc_syntax::name_hints(language, &rope.to_string()).map(std::sync::Arc::new);
                if cache.len() >= NAMES_CACHE_DOCS {
                    cache.remove(0);
                }
                cache.push((doc.id, doc.revision, hints));
                cache.len() - 1
            }
        };
        if let (_, _, Some(hints)) = &cache[at] {
            winc_syntax::tint_names(chars, tokens, hints);
        }
    }
}

/// 在等宽网格上绘制从 `chars[col]` 起的一个单位，返回已处理的字符数，见 [`draw_grid_unit`]。
///
/// emoji 序列占 [`text::sequence_cells`] 给出的列数，无法合成时只绘制首字符。`chars` 截止到
/// 本段末尾（自动换行时一行中的一段）；`(font, cell)` 是字体和一格的宽度，`(x, baseline)` 是该
/// 字符所在格的左边缘和基线。
pub(in crate::view) fn draw_grid_char(
    frame: &mut Frame<'_>,
    font: (Font, f32),
    at: (f32, f32),
    (chars, col): (&[char], usize),
    color: Color,
    clip: Rect,
) -> usize {
    draw_grid_unit(frame, font, at, &chars[col..], true, color, clip)
}

/// 与 [`draw_grid_char`] 相同，需要整形的一段文字只画开头的一个字形簇：块状光标下的字。
pub(in crate::view) fn draw_grid_cluster(
    frame: &mut Frame<'_>,
    font: (Font, f32),
    at: (f32, f32),
    (chars, col): (&[char], usize),
    color: Color,
    clip: Rect,
) -> usize {
    draw_grid_unit(frame, font, at, &chars[col..], false, color, clip)
}

/// 绘制 `chars` 开头的一个单位：emoji 序列、需要整形的一段文字（`whole` 为假时只画其中第一个
/// 字形簇）或单个字符，返回绘制的字符数（至少为 1）。
fn draw_grid_unit(
    frame: &mut Frame<'_>,
    (font, cell): (Font, f32),
    (x, baseline): (f32, f32),
    chars: &[char],
    whole: bool,
    color: Color,
    clip: Rect,
) -> usize {
    let c = chars[0];
    let next = chars.get(1).copied();
    if !next.is_some_and(|next| winc_emoji::may_join(c, next)) {
        let shaped = text::shaping::needs_shaping;
        if (shaped(c) || next.is_some_and(shaped))
            && let Some(len) = draw_shaped(
                frame,
                (font, cell),
                (x, baseline),
                chars,
                whole,
                color,
                clip,
            )
        {
            return len;
        }
        let cells = text::char_cells(c, 0, 1).max(1);
        frame.cell_char(font, (x, baseline), cell, cells, c, color, clip);
        return 1;
    }
    let len = winc_emoji::sequence_len(chars.iter().copied());
    let span = text::sequence_cells(chars[..len].iter().copied(), 0, 1).max(1);
    let unit: String = chars[..len].iter().collect();
    if len == 1 || !frame.cell_sequence(font.size, (x, baseline), cell, span, &unit, color, clip) {
        frame.cell_char(font, (x, baseline), cell, span, c, color, clip);
    }
    len
}

/// 整形绘制 `chars` 开头需要整形的一段文字（见 [`shaped::draw_shaped_run`]），返回绘制的字符数；
/// 开头只有一个不需要整形的字符时不绘制，返回 `None`。`whole` 为假时只画第一个字形簇。
fn draw_shaped(
    frame: &mut Frame<'_>,
    font: (Font, f32),
    at: (f32, f32),
    chars: &[char],
    whole: bool,
    color: Color,
    clip: Rect,
) -> Option<usize> {
    let run = SHAPED_RUN.min(chars.len());
    let len = 1 + chars[1..run]
        .iter()
        .take_while(|&&c| shaped::joins(c))
        .count();
    if len == 1 && !text::shaping::needs_shaping(chars[0]) {
        return None;
    }
    let mut buf = [0; SHAPED_RUN * 4];
    let mut bytes = 0;
    for &c in &chars[..len] {
        bytes += c.encode_utf8(&mut buf[bytes..]).len();
    }
    let run = std::str::from_utf8(&buf[..bytes]).unwrap_or_default();
    let more = chars.get(len).is_some_and(|&c| shaped::joins(c));
    let cells_of = |c| text::char_cells(c, 0, 1);
    let drawn = shaped::draw_shaped_run(frame, font, at, run, cells_of, (whole, more), color, clip);
    let count = run[..drawn].chars().count();
    (count > 0).then_some(count)
}

/// 返回 `chars` 中各字符在等宽网格上占的格数，制表符按 `tab_width` 计。
///
/// 与 [`text::Behind::cells`] 的区别：控制字符和孤立的组合符号占 1 格，
/// 只有 emoji 序列的后续字符占 0 格。用于输入法组字和定义列表中的预览，其中每个字符都必须可见。
pub(in crate::view) fn loose_cells(chars: &[char], tab_width: usize) -> Vec<usize> {
    let mut behind = text::Behind::default();
    let mut cells = 0;
    (chars.iter().enumerate())
        .map(|(col, &c)| {
            let before = |back: usize| col.checked_sub(back).map(|k| chars[k]);
            let member = winc_emoji::joined((before(2), before(1)), c);
            let width = behind.cells(c, cells, tab_width);
            let width = if member { width } else { width.max(1) };
            cells += width;
            width
        })
        .collect()
}
