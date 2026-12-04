//! 词法认不出、又不必问语言服务器的名字：Go 的包名、变量、函数、类型和常量。
//!
//! 差异视图不接语言服务器（两侧的文字不一定在磁盘上），只能按词法着色；Go 里
//! `fmt.Println` 的 `fmt`、`provideCatalog` 这类函数引用、参数和局部变量在编辑器中有语义
//! 标记，差异视图里却没有。这里按整份文字扫一遍声明和使用，作为词法的补充：语言服务器
//! 不可用时也接近编辑器的配色。
//!
//! 只做粗粒度的近似：不区分作用域，同名的局部变量、字段和包级声明会一起着色；跨文件的
//! 包级变量无法识别，按首字母大写当作类型处理。差异视图本来就是近似；编辑器里真正的
//! 语义标记会覆盖这里的结果。

use crate::Language;
use crate::lexer::{Token, TokenKind};

/// 从一份 Go 文字中扫出的名字。
#[derive(Debug, Default, PartialEq, Eq)]
pub struct NameHints {
    /// 导入的包名（别名优先），用于 `pkg.Name` 前面的 `pkg`。
    packages: Vec<String>,
    /// `const` 声明中的名字，按属性色绘制。
    consts: Vec<String>,
    /// 参数、局部变量和包级变量的名字。
    vars: Vec<String>,
    /// `func` 声明中的函数名，使用处同样按函数色绘制。
    functions: Vec<String>,
    /// `type` 声明中的类型名。
    types: Vec<String>,
}

impl NameHints {
    /// 是否没有扫到任何名字。
    pub fn is_empty(&self) -> bool {
        self.packages.is_empty()
            && self.consts.is_empty()
            && self.vars.is_empty()
            && self.functions.is_empty()
            && self.types.is_empty()
    }
}

/// 返回 `language` 对应文字的名字提示；不是 Go 时返回 `None`。
pub fn name_hints(language: &Language, text: &str) -> Option<NameHints> {
    (language.id == "go").then(|| {
        let mut hints = NameHints::default();
        // 注释和字符串先抹成空格，声明扫描不会把里面的文字当成代码。
        let code = mask(text);
        collect_decls(&code, "const", &mut hints.consts);
        collect_decls(&code, "var", &mut hints.vars);
        collect_decls(&code, "type", &mut hints.types);
        collect_funcs(&code, &mut hints.functions, &mut hints.vars);
        collect_short_decls(&code, &mut hints.vars);
        collect_packages(text, &mut hints.packages);
        for names in [
            &mut hints.packages,
            &mut hints.consts,
            &mut hints.vars,
            &mut hints.functions,
            &mut hints.types,
        ] {
            names.sort_by(|a, b| a.chars().cmp(b.chars()));
            names.dedup();
        }
        hints
    })
}

/// 把 `hints` 中认得的名字补进这一行的词法 `tokens`，已有的字符串、注释等范围保持不变。
pub fn tint_names(chars: &[char], tokens: &mut Vec<Token>, hints: &NameHints) {
    if hints.is_empty() {
        return;
    }
    let mut extra = Vec::new();
    let mut i = 0;
    while i < chars.len() {
        if !is_ident_start(chars[i]) {
            i += 1;
            continue;
        }
        let start = i;
        while i < chars.len() && is_ident_continue(chars[i]) {
            i += 1;
        }
        let end = i;
        let name = &chars[start..end];
        if is_blank(name) {
            continue;
        }
        let Some(kind) = kind_for(chars, start, end, hints) else {
            continue;
        };
        let at = tokens.partition_point(|token| token.end <= start);
        match tokens.get_mut(at).filter(|token| token.start < end) {
            // 字符串、注释、数字里的名字保持原色；类型、函数等词法结果让位给声明扫描。
            Some(token) => match token.kind {
                TokenKind::String | TokenKind::Comment | TokenKind::Escape | TokenKind::Number => {}
                _ => token.kind = kind,
            },
            None => extra.push(Token { start, end, kind }),
        }
    }
    if !extra.is_empty() {
        tokens.extend(extra);
        tokens.sort_by_key(|token| token.start);
    }
}

/// 一个名字应当使用的颜色：先看声明，再看它是不是包、函数调用、字段键或首字母大写的类型。
///
/// 和 `GoLand` 的分类保持一致：函数声明与调用、类型声明与引用、常量和字段各自分开，不再合到
/// 同一个颜色里。
fn kind_for(chars: &[char], start: usize, end: usize, hints: &NameHints) -> Option<TokenKind> {
    let name = &chars[start..end];
    if is_keyword(name) {
        return None;
    }
    if contains(&hints.functions, name) {
        return Some(if is_func_decl(chars, start) {
            TokenKind::FunctionDeclaration
        } else {
            TokenKind::Function
        });
    }
    if contains(&hints.consts, name) {
        return Some(TokenKind::Constant);
    }
    if contains(&hints.vars, name) {
        return Some(TokenKind::Variable);
    }
    if contains(&hints.types, name) {
        return Some(if prev_word_is(chars, start, "type") {
            TokenKind::TypeDeclaration
        } else {
            TokenKind::TypeReference
        });
    }
    let next = next_significant(chars, end);
    if contains(&hints.packages, name) && next == Some('.') {
        return Some(TokenKind::Namespace);
    }
    let selector = selector_base(chars, start);
    // 内置名先于普通调用判断，`len(`、`string` 不会短暂地按函数色或正文色显示；
    // 选择器里的同名字段另有规则。
    if selector.is_none() && is_builtin_name(name) {
        return Some(TokenKind::Builtin);
    }
    if let Some(base) = selector {
        if contains(&hints.packages, base) {
            // 包后面：调用是函数，首字母大写的是类型，其余留给词法。
            if next == Some('(') {
                return Some(TokenKind::Function);
            }
            if starts_upper(name) {
                return Some(TokenKind::TypeReference);
            }
            return None;
        }
        if contains(&hints.vars, base)
            || contains(&hints.consts, base)
            || contains(&hints.functions, base)
        {
            // 变量、常量或函数后面：方法是函数，其余是字段（与变量同为正文色）。
            if next == Some('(') {
                return Some(TokenKind::Function);
            }
            return Some(TokenKind::Field);
        }
    }
    // 跨文件的函数调用：没有声明也按调用处理。
    if next == Some('(') {
        return Some(TokenKind::Function);
    }
    // 结构体字面量和映射字面量里的键：`Name{Field: value}` 的 `Field` 按字段色。
    if is_mapping_key(chars, end) {
        return Some(TokenKind::Field);
    }
    // 没有声明的首字母大写名字多半是同包或别的包里的类型；跨文件的包级变量会误判成类型。
    starts_upper(name).then_some(TokenKind::TypeReference)
}

/// 名字前面是不是 `func`：`func Name(`，或带接收者的 `func (r T) Name(`。
///
/// 只看当前行；方法签名换行时可能判断不出，按调用处理。
fn is_func_decl(chars: &[char], start: usize) -> bool {
    let mut i = start;
    while i > 0 && chars[i - 1].is_whitespace() {
        i -= 1;
    }
    if i > 0 && chars[i - 1] == ')' {
        // 接收者：向前找到配对的 `(`，再跳过它前面的空白。
        let mut depth = 0_u32;
        while i > 0 {
            i -= 1;
            match chars[i] {
                ')' => depth += 1,
                '(' => {
                    depth = depth.saturating_sub(1);
                    if depth == 0 {
                        break;
                    }
                }
                _ => {}
            }
        }
        while i > 0 && chars[i - 1].is_whitespace() {
            i -= 1;
        }
    }
    let mut j = i;
    while j > 0 && is_ident_continue(chars[j - 1]) {
        j -= 1;
    }
    is_one_of(&chars[j..i], &["func"])
}

/// `start` 前面（跳过空白）的一个标识符是不是 `word`。
fn prev_word_is(chars: &[char], start: usize, word: &str) -> bool {
    let mut i = start;
    while i > 0 && chars[i - 1].is_whitespace() {
        i -= 1;
    }
    let end = i;
    while i > 0 && is_ident_continue(chars[i - 1]) {
        i -= 1;
    }
    i < end && is_one_of(&chars[i..end], &[word])
}

/// `end` 之后（跳过空白）是单个 `:` 而不是 `:=`：结构体字面量或映射的键。
fn is_mapping_key(chars: &[char], mut end: usize) -> bool {
    while end < chars.len() && chars[end].is_whitespace() {
        end += 1;
    }
    chars.get(end) == Some(&':') && chars.get(end + 1) != Some(&'=')
}

fn starts_upper(name: &[char]) -> bool {
    name.first().is_some_and(|c| c.is_uppercase())
}

fn next_significant(chars: &[char], mut i: usize) -> Option<char> {
    while i < chars.len() {
        if !chars[i].is_whitespace() {
            return Some(chars[i]);
        }
        i += 1;
    }
    None
}

/// 选择器里最左边的一段：`a.b.C` 的 `C` 返回 `a`。不在一段选择器里时返回 `None`。
fn selector_base(chars: &[char], name_start: usize) -> Option<&[char]> {
    let mut i = name_start;
    while i > 0 && chars[i - 1].is_whitespace() {
        i -= 1;
    }
    if i == 0 || chars[i - 1] != '.' {
        return None;
    }
    let mut dot = i - 1;
    while dot > 0 && chars[dot - 1].is_whitespace() {
        dot -= 1;
    }
    if dot == 0 || !is_ident_continue(chars[dot - 1]) {
        return None;
    }
    let mut start = dot;
    while start > 0 && is_ident_continue(chars[start - 1]) {
        start -= 1;
    }
    let mut seg_end = dot;
    // 继续向左穿过 `a.b` 这样的链，取最左边一段。
    loop {
        let mut k = start;
        while k > 0 && chars[k - 1].is_whitespace() {
            k -= 1;
        }
        if k == 0 || chars[k - 1] != '.' {
            break;
        }
        let mut m = k - 1;
        while m > 0 && chars[m - 1].is_whitespace() {
            m -= 1;
        }
        if m == 0 || !is_ident_continue(chars[m - 1]) {
            break;
        }
        let end = m;
        while m > 0 && is_ident_continue(chars[m - 1]) {
            m -= 1;
        }
        start = m;
        seg_end = end;
    }
    Some(&chars[start..seg_end])
}

// ---- 声明扫描 ----

/// 把注释和字符串（含原始字符串、字符字面量）替换为空格，保留换行。
fn mask(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut chars = text.chars().peekable();
    while let Some(c) = chars.next() {
        match c {
            '/' => match chars.peek() {
                Some('/') => {
                    chars.next();
                    out.push(' ');
                    out.push(' ');
                    for n in chars.by_ref() {
                        if n == '\n' {
                            out.push('\n');
                            break;
                        }
                        out.push(' ');
                    }
                }
                Some('*') => {
                    chars.next();
                    out.push(' ');
                    out.push(' ');
                    let mut prev = '\0';
                    for n in chars.by_ref() {
                        out.push(if n == '\n' { '\n' } else { ' ' });
                        if prev == '*' && n == '/' {
                            break;
                        }
                        prev = n;
                    }
                }
                _ => out.push(c),
            },
            '"' | '\'' => {
                out.push(' ');
                let quote = c;
                let mut escaped = false;
                for n in chars.by_ref() {
                    if n == '\n' {
                        out.push('\n');
                        break;
                    }
                    out.push(' ');
                    if escaped {
                        escaped = false;
                    } else if n == '\\' {
                        escaped = true;
                    } else if n == quote {
                        break;
                    }
                }
            }
            '`' => {
                out.push(' ');
                for n in chars.by_ref() {
                    out.push(if n == '\n' { '\n' } else { ' ' });
                    if n == '`' {
                        break;
                    }
                }
            }
            _ => out.push(c),
        }
    }
    out
}

/// 扫 `const`、`var`、`type` 声明：单行的和括号块里的。
fn collect_decls(text: &str, keyword: &str, out: &mut Vec<String>) {
    let mut depth = 0_i32;
    for line in text.lines() {
        let trimmed = line.trim();
        if depth > 0 {
            // 块里只有顶层的行才是声明；值的续行（括号里的）不取名字。
            if depth == 1 {
                collect_decl_names(trimmed, out);
            }
            depth = (depth + delim_delta(trimmed)).max(0);
            continue;
        }
        let Some(rest) = trimmed.strip_prefix(keyword) else {
            continue;
        };
        if !rest.starts_with(|c: char| c.is_whitespace() || c == '(') {
            continue;
        }
        let rest = rest.trim_start();
        if let Some(inner) = rest.strip_prefix('(') {
            // 单行写在一对圆括号里的声明不进入块模式，否则后面的行会被当成声明。
            match inner.rfind(')') {
                Some(end) => collect_decl_names(inner[..end].trim(), out),
                None => depth = 1,
            }
            continue;
        }
        collect_decl_names(rest, out);
    }
}

/// 取一行声明里 `=` 左边、逗号分隔的各项的第一个词：`x, y int` 取 `x`、`y`。
fn collect_decl_names(line: &str, out: &mut Vec<String>) {
    let line = line.trim_start();
    if line.is_empty() {
        return;
    }
    let head = line.split('=').next().unwrap_or(line);
    for part in head.split(',') {
        let Some(name) = part.split_whitespace().next() else {
            continue;
        };
        if is_ident(name) && name != "_" {
            push_unique(out, name);
        }
    }
}

/// 扫 `func` 声明和函数类型：函数名，以及接收者、参数和具名返回值的名字。
fn collect_funcs(code: &str, functions: &mut Vec<String>, vars: &mut Vec<String>) {
    let chars: Vec<char> = code.chars().collect();
    let mut i = 0;
    while i + 4 <= chars.len() {
        let boundary = (i == 0 || !is_ident_continue(chars[i - 1]))
            && (i + 4 == chars.len() || !is_ident_continue(chars[i + 4]));
        if chars[i] == 'f'
            && chars[i + 1] == 'u'
            && chars[i + 2] == 'n'
            && chars[i + 3] == 'c'
            && boundary
        {
            i = parse_func(&chars, i + 4, functions, vars).max(i + 1);
        } else {
            i += 1;
        }
    }
}

/// 从 `func` 之后的位置开始解析一个函数声明或函数类型，返回扫描结束的位置。
fn parse_func(
    chars: &[char],
    mut i: usize,
    functions: &mut Vec<String>,
    vars: &mut Vec<String>,
) -> usize {
    i = skip_ws(chars, i);
    if i < chars.len() && chars[i] == '(' {
        let (inside, after) = paren_group(chars, i);
        let k = skip_ws(chars, after);
        if let Some((name, name_end)) = ident_at(chars, k) {
            let mut k2 = skip_ws(chars, name_end);
            if k2 < chars.len() && chars[k2] == '[' {
                let (_, after_types) = bracket_group(chars, k2);
                k2 = skip_ws(chars, after_types);
            }
            if k2 < chars.len() && chars[k2] == '(' {
                // `func (r T) Name(...)`：第一对括号是接收者，方括号里是函数名。
                collect_params(inside, vars);
                push_unique(functions, &name);
                let (params, after_params) = paren_group(chars, k2);
                collect_params(params, vars);
                return finish_results(chars, after_params, vars);
            }
            // `func(a int) error` 这样的函数类型：第一对括号是参数。
            collect_params(inside, vars);
            return after;
        }
        collect_params(inside, vars);
        return after;
    }
    if let Some((name, name_end)) = ident_at(chars, i) {
        let mut k = skip_ws(chars, name_end);
        if k < chars.len() && chars[k] == '[' {
            let (_, after_types) = bracket_group(chars, k);
            k = skip_ws(chars, after_types);
        }
        push_unique(functions, &name);
        if k < chars.len() && chars[k] == '(' {
            let (params, after) = paren_group(chars, k);
            collect_params(params, vars);
            return finish_results(chars, after, vars);
        }
        return k;
    }
    i
}

/// 参数之后是可选的具名返回值，写在一对圆括号里。
fn finish_results(chars: &[char], i: usize, vars: &mut Vec<String>) -> usize {
    let k = skip_ws(chars, i);
    if k < chars.len() && chars[k] == '(' {
        let (inside, after) = paren_group(chars, k);
        collect_params(inside, vars);
        return after;
    }
    k
}

/// 从一对括号里的参数列表取出名字：`a, b int` 取 `a`、`b`，`x *T` 取 `x`。
fn collect_params(inside: &[char], vars: &mut Vec<String>) {
    let mut pending: Vec<String> = Vec::new();
    for part in split_top(inside, ',') {
        let part = trim(part);
        if part.is_empty() {
            continue;
        }
        let tokens = split_ws_top(part);
        if tokens.len() == 1 {
            let token = tokens[0];
            if is_plain_ident(token) && !is_keyword(token) && !is_blank(token) {
                pending.push(token.iter().collect());
            } else {
                pending.clear();
            }
            continue;
        }
        // 全是普通词时最后一个词是类型，前面都是名字；否则名字是类型记号之前的那几个词。
        let names: Vec<&[char]> = if tokens
            .iter()
            .all(|token| is_plain_ident(token) && !is_keyword(token))
        {
            tokens[..tokens.len() - 1].to_vec()
        } else {
            let mut n = 0;
            while n < tokens.len() && is_plain_ident(tokens[n]) && !is_keyword(tokens[n]) {
                n += 1;
            }
            tokens[..n].to_vec()
        };
        if names.is_empty() {
            pending.clear();
            continue;
        }
        for name in pending.drain(..) {
            push_unique(vars, &name);
        }
        for name in names {
            let name: String = name.iter().collect();
            if !name.is_empty() && name != "_" {
                push_unique(vars, &name);
            }
        }
    }
}

/// 扫 `:=` 左边声明的名字，包括 `for`、`if`、`switch` 里的短声明。
fn collect_short_decls(text: &str, out: &mut Vec<String>) {
    for line in text.lines() {
        let chars: Vec<char> = line.chars().collect();
        let mut i = 0;
        while i + 1 < chars.len() {
            if chars[i] != ':' || chars[i + 1] != '=' {
                i += 1;
                continue;
            }
            let start = chars[..i]
                .iter()
                .rposition(|c| matches!(c, ';' | '{' | '}' | '(' | ')'))
                .map_or(0, |p| p + 1);
            let segment = trim(&chars[start..i]);
            for part in split_top(segment, ',') {
                let part = trim(part);
                if part.is_empty() {
                    continue;
                }
                // 左边以 `if`、`for`、`switch`、`case` 开头时取最后一个普通标识符。
                let mut last = None;
                for token in split_ws_top(part) {
                    if is_plain_ident(token) && !is_keyword(token) && !is_blank(token) {
                        last = Some(token);
                    }
                }
                if let Some(token) = last {
                    let name: String = token.iter().collect();
                    push_unique(out, &name);
                }
            }
            i += 2;
        }
    }
}

/// 扫 `import` 声明，记下包名或别名。
fn collect_packages(text: &str, out: &mut Vec<String>) {
    let mut block = false;
    for line in text.lines() {
        let line = without_comment(line);
        let trimmed = line.trim();
        if block {
            if trimmed.starts_with(')') {
                block = false;
                continue;
            }
            import_spec(trimmed, out);
            continue;
        }
        let Some(rest) = trimmed.strip_prefix("import") else {
            continue;
        };
        if !rest.starts_with(|c: char| c.is_whitespace() || c == '(') {
            continue;
        }
        let rest = rest.trim_start();
        if let Some(inner) = rest.strip_prefix('(') {
            // 单行写在一对圆括号里的导入不进入块模式，否则后面的行会被当成导入。
            match inner.rfind(')') {
                Some(end) => import_spec(inner[..end].trim(), out),
                None => block = true,
            }
            continue;
        }
        import_spec(rest, out);
    }
}

/// 解析一条导入：`"path"`、`alias "path"`、`_ "path"` 或 `. "path"`。
fn import_spec(spec: &str, out: &mut Vec<String>) {
    let Some(quote_at) = spec.find(['"', '`']) else {
        return;
    };
    let quote = spec.as_bytes()[quote_at];
    let rest = &spec[quote_at + 1..];
    let Some(end) = rest.as_bytes().iter().position(|&b| b == quote) else {
        return;
    };
    let path = &rest[..end];
    let alias = spec[..quote_at].trim();
    let name = if !alias.is_empty() && alias != "_" && alias != "." {
        alias
    } else {
        match package_of(path) {
            Some(name) => name,
            None => return,
        }
    };
    if is_ident(name) {
        push_unique(out, name);
    }
}

/// 导入路径对应的包名：最后一段，去掉版本后缀（`yaml.v3` 取 `yaml`，`.../v3` 取上一段）。
fn package_of(path: &str) -> Option<&str> {
    let mut parts = path.split('/').filter(|part| !part.is_empty());
    let last = parts.next_back()?;
    let last = last.split('.').next().unwrap_or(last);
    let version =
        last.len() > 1 && last.starts_with('v') && last[1..].chars().all(|c| c.is_ascii_digit());
    if version {
        let previous = parts.next_back()?;
        return Some(previous.split('.').next().unwrap_or(previous));
    }
    Some(last)
}

/// 去掉行尾的 `//` 注释；字符串里的 `//` 也一并去掉，但导入路径在它之前，不受影响。
fn without_comment(line: &str) -> &str {
    match line.find("//") {
        Some(at) => &line[..at],
        None => line,
    }
}

// ---- 通用小工具 ----

fn contains(names: &[String], name: &[char]) -> bool {
    names
        .binary_search_by(|known| known.chars().cmp(name.iter().copied()))
        .is_ok()
}

fn push_unique(out: &mut Vec<String>, name: &str) {
    if !out.iter().any(|known| known == name) {
        out.push(name.to_owned());
    }
}

/// 一行里 `()[]{}` 的净增量。
fn delim_delta(line: &str) -> i32 {
    line.chars().fold(0, |depth, c| match c {
        '(' | '[' | '{' => depth + 1,
        ')' | ']' | '}' => depth - 1,
        _ => depth,
    })
}

fn skip_ws(chars: &[char], mut i: usize) -> usize {
    while i < chars.len() && chars[i].is_whitespace() {
        i += 1;
    }
    i
}

fn ident_at(chars: &[char], i: usize) -> Option<(String, usize)> {
    if i >= chars.len() || !is_ident_start(chars[i]) {
        return None;
    }
    let start = i;
    let mut end = i;
    while end < chars.len() && is_ident_continue(chars[end]) {
        end += 1;
    }
    Some((chars[start..end].iter().collect(), end))
}

/// `open` 处的 `(` 到配对的 `)` 之间的内容和之后的位置。
fn paren_group(chars: &[char], open: usize) -> (&[char], usize) {
    group(chars, open, '(', ')')
}

/// `open` 处的 `[` 到配对的 `]` 之间的内容和之后的位置。
fn bracket_group(chars: &[char], open: usize) -> (&[char], usize) {
    group(chars, open, '[', ']')
}

fn group(chars: &[char], open: usize, left: char, right: char) -> (&[char], usize) {
    let mut depth = 0_u32;
    let mut i = open;
    while i < chars.len() {
        if chars[i] == left {
            depth += 1;
        } else if chars[i] == right {
            depth = depth.saturating_sub(1);
            if depth == 0 {
                return (&chars[open + 1..i], i + 1);
            }
        }
        i += 1;
    }
    (&chars[open + 1..], chars.len())
}

fn trim(chars: &[char]) -> &[char] {
    let mut start = 0;
    let mut end = chars.len();
    while start < end && chars[start].is_whitespace() {
        start += 1;
    }
    while end > start && chars[end - 1].is_whitespace() {
        end -= 1;
    }
    &chars[start..end]
}

/// 按顶层分隔符切分，括号里的分隔符不切。
fn split_top(chars: &[char], sep: char) -> Vec<&[char]> {
    let mut out = Vec::new();
    let mut depth = 0_u32;
    let mut start = 0;
    for (i, &c) in chars.iter().enumerate() {
        match c {
            '(' | '[' | '{' => depth += 1,
            ')' | ']' | '}' => depth = depth.saturating_sub(1),
            _ => {}
        }
        if c == sep && depth == 0 {
            out.push(&chars[start..i]);
            start = i + 1;
        }
    }
    out.push(&chars[start..]);
    out
}

/// 按顶层空白切分，括号里的空白不切。
fn split_ws_top(chars: &[char]) -> Vec<&[char]> {
    let mut out = Vec::new();
    let mut depth = 0_u32;
    let mut start: Option<usize> = None;
    for (i, &c) in chars.iter().enumerate() {
        match c {
            '(' | '[' | '{' => {
                start.get_or_insert(i);
                depth += 1;
            }
            ')' | ']' | '}' => {
                start.get_or_insert(i);
                depth = depth.saturating_sub(1);
            }
            c if c.is_whitespace() && depth == 0 => {
                if let Some(s) = start.take() {
                    out.push(&chars[s..i]);
                }
            }
            _ => {
                start.get_or_insert(i);
            }
        }
    }
    if let Some(s) = start {
        out.push(&chars[s..]);
    }
    out
}

fn is_plain_ident(token: &[char]) -> bool {
    !token.is_empty() && token.iter().all(|&c| is_ident_continue(c)) && is_ident_start(token[0])
}

fn is_blank(token: &[char]) -> bool {
    token.len() == 1 && token[0] == '_'
}

/// Go 的关键字，不会出现在参数名、变量名的位置。
fn is_keyword(token: &[char]) -> bool {
    /// 关键字。
    const KEYWORDS: [&str; 25] = [
        "break",
        "case",
        "chan",
        "const",
        "continue",
        "default",
        "defer",
        "else",
        "fallthrough",
        "for",
        "func",
        "go",
        "goto",
        "if",
        "import",
        "interface",
        "map",
        "package",
        "range",
        "return",
        "select",
        "struct",
        "switch",
        "type",
        "var",
    ];
    is_one_of(token, &KEYWORDS)
}

/// Go 的预声明名字：内置函数、内置类型和内置常量。语言服务器把这类名字标成内置符号
/// （`defaultLibrary`），按内置色绘制，不跟着普通调用或类型走。
fn is_builtin_name(token: &[char]) -> bool {
    /// 内置函数。
    const FUNCTIONS: [&str; 18] = [
        "append", "cap", "clear", "close", "complex", "copy", "delete", "imag", "len", "make",
        "max", "min", "new", "panic", "print", "println", "real", "recover",
    ];
    /// 内置类型。
    const TYPES: [&str; 22] = [
        "any",
        "bool",
        "byte",
        "comparable",
        "complex64",
        "complex128",
        "error",
        "float32",
        "float64",
        "int",
        "int8",
        "int16",
        "int32",
        "int64",
        "rune",
        "string",
        "uint",
        "uint8",
        "uint16",
        "uint32",
        "uint64",
        "uintptr",
    ];
    /// 内置常量和零值。
    const CONSTANTS: [&str; 4] = ["false", "iota", "nil", "true"];
    is_one_of(token, &FUNCTIONS) || is_one_of(token, &TYPES) || is_one_of(token, &CONSTANTS)
}

/// `token` 是否等于 `names` 中的一项，不分配字符串。
fn is_one_of(token: &[char], names: &[&str]) -> bool {
    names
        .iter()
        .any(|name| name.chars().eq(token.iter().copied()))
}

fn is_ident(name: &str) -> bool {
    let mut chars = name.chars();
    chars.next().is_some_and(is_ident_start) && chars.all(is_ident_continue)
}

fn is_ident_start(c: char) -> bool {
    c == '_' || c.is_alphabetic()
}

fn is_ident_continue(c: char) -> bool {
    c == '_' || c.is_alphanumeric()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::by_id;

    fn go() -> &'static Language {
        by_id("go").expect("Go 是内置语言")
    }

    fn tinted(line: &str, hints: &NameHints) -> Vec<(String, TokenKind)> {
        let chars: Vec<char> = line.chars().collect();
        let mut tokens = Vec::new();
        tint_names(&chars, &mut tokens, hints);
        tokens
            .iter()
            .map(|token| {
                let text: String = chars[token.start..token.end].iter().collect();
                (text, token.kind)
            })
            .collect()
    }

    #[test]
    fn packages_and_constants_are_tinted() {
        let text = "package main\n\nimport (\n\t\"fmt\"\n\talias \"github.com/x/y\"\n\t_ \"embed\"\n)\n\nconst (\n\tMax = 10\n\tMin int = 1\n)\n";
        let hints = name_hints(go(), text).expect("Go 有名字提示");
        assert_eq!(
            tinted("fmt.Println(Max, alias.Value, Min)", &hints),
            [
                ("fmt".to_owned(), TokenKind::Namespace),
                ("Println".to_owned(), TokenKind::Function),
                ("Max".to_owned(), TokenKind::Constant),
                ("alias".to_owned(), TokenKind::Namespace),
                ("Value".to_owned(), TokenKind::TypeReference),
                ("Min".to_owned(), TokenKind::Constant),
            ]
        );
    }

    #[test]
    fn single_line_const_and_versioned_imports() {
        let text = "import \"gopkg.in/yaml.v3\"\nconst Answer = 42\n";
        let hints = name_hints(go(), text).expect("Go 有名字提示");
        assert_eq!(
            tinted("yaml.Marshal(Answer)", &hints),
            [
                ("yaml".to_owned(), TokenKind::Namespace),
                ("Marshal".to_owned(), TokenKind::Function),
                ("Answer".to_owned(), TokenKind::Constant),
            ]
        );
    }

    #[test]
    fn functions_variables_types_and_fields_are_tinted() {
        let text = "package x\n\nimport \"example.com/data\"\n\nvar WorldModule = 1\n\nfunc build(dataStore *data.Store, ids *id.Snowflake) (*data.Catalog, error) {\n\tcatalog, err := data.New(dataStore, ids)\n\tcatalog.Account = dataStore\n\treturn catalog, err\n}\n\ntype thing struct {\n\tField int\n}\n";
        let hints = name_hints(go(), text).expect("Go 有名字提示");
        assert_eq!(
            tinted(
                "build(WorldModule, catalog.Account, data.Store, ids)",
                &hints
            ),
            [
                ("build".to_owned(), TokenKind::Function),
                ("WorldModule".to_owned(), TokenKind::Variable),
                ("catalog".to_owned(), TokenKind::Variable),
                ("Account".to_owned(), TokenKind::Field),
                ("data".to_owned(), TokenKind::Namespace),
                ("Store".to_owned(), TokenKind::TypeReference),
                ("ids".to_owned(), TokenKind::Variable),
            ]
        );
        // 同一个文件里声明的类型名按类型引用的颜色（声明处另有颜色）。
        assert_eq!(
            tinted("thing", &hints),
            [("thing".to_owned(), TokenKind::TypeReference)]
        );
        // 类型声明里的类型名单独一类。
        assert_eq!(
            tinted("type thing struct {", &hints),
            [("thing".to_owned(), TokenKind::TypeDeclaration)]
        );
        // 函数声明里的函数名单独一类，调用仍按函数色。
        assert_eq!(
            tinted("func build(", &hints),
            [("build".to_owned(), TokenKind::FunctionDeclaration)]
        );
        // 返回值里的 `err` 是具名结果，按变量色。
        assert_eq!(
            tinted("err", &hints),
            [("err".to_owned(), TokenKind::Variable)]
        );
    }

    #[test]
    fn names_in_strings_and_comments_keep_their_color() {
        let text = "import \"fmt\"\nconst Max = 1\n";
        let hints = name_hints(go(), text).expect("Go 有名字提示");
        let chars: Vec<char> = "\"Max fmt\" // Max".chars().collect();
        let mut tokens = vec![
            Token {
                start: 0,
                end: 9,
                kind: TokenKind::String,
            },
            Token {
                start: 10,
                end: 17,
                kind: TokenKind::Comment,
            },
        ];
        tint_names(&chars, &mut tokens, &hints);
        assert_eq!(
            tokens,
            [
                Token {
                    start: 0,
                    end: 9,
                    kind: TokenKind::String,
                },
                Token {
                    start: 10,
                    end: 17,
                    kind: TokenKind::Comment,
                },
            ]
        );
    }

    #[test]
    fn single_line_blocks_do_not_swallow_later_lines() {
        let text = "import ( \"fmt\" )\nconst ( Inline = 1 )\nvar NotAConst = 2\n";
        let hints = name_hints(go(), text).expect("Go 有名字提示");
        // `fmt` 来自单行导入；`Inline` 来自单行 const 块；`NotAConst` 是 var，不是 const。
        assert_eq!(
            tinted("fmt.Println(Inline, NotAConst)", &hints),
            [
                ("fmt".to_owned(), TokenKind::Namespace),
                ("Println".to_owned(), TokenKind::Function),
                ("Inline".to_owned(), TokenKind::Constant),
                ("NotAConst".to_owned(), TokenKind::Variable),
            ]
        );
    }

    #[test]
    fn multi_line_const_values_do_not_leak_names() {
        let text = "const (\n\tA = f(\n\t\tleak, also\n\t)\n\tB = 2\n)\n";
        let hints = name_hints(go(), text).expect("Go 有名字提示");
        assert_eq!(
            tinted("A + B + leak", &hints),
            [
                ("A".to_owned(), TokenKind::Constant),
                ("B".to_owned(), TokenKind::Constant),
            ]
        );
    }

    #[test]
    fn unknown_calls_and_literal_keys_get_colors() {
        let text = "package x\n\nvar items = 1\n\nfunc build(obj *Server) { _ = &Server{Field: doThing(1)} }\n";
        let hints = name_hints(go(), text).expect("Go 有名字提示");
        assert_eq!(
            tinted("&Server{Field: doThing(1)}", &hints),
            [
                ("Server".to_owned(), TokenKind::TypeReference),
                ("Field".to_owned(), TokenKind::Field),
                ("doThing".to_owned(), TokenKind::Function),
            ]
        );
        // 内置函数用内置色；`obj.len` 这样的字段仍按属性色。
        assert_eq!(
            tinted("len(items) + obj.len", &hints),
            [
                ("len".to_owned(), TokenKind::Builtin),
                ("items".to_owned(), TokenKind::Variable),
                ("obj".to_owned(), TokenKind::Variable),
                ("len".to_owned(), TokenKind::Field),
            ]
        );
        // 内置类型和常量同样用内置色。
        assert_eq!(
            tinted("string + nil", &hints),
            [
                ("string".to_owned(), TokenKind::Builtin),
                ("nil".to_owned(), TokenKind::Builtin),
            ]
        );
        // 关键字不参与，`default:` 仍是关键字色。
        assert_eq!(tinted("default:", &hints), []);
    }

    #[test]
    fn other_languages_have_no_hints() {
        assert!(name_hints(by_id("rust").unwrap(), "const A: u8 = 1;").is_none());
    }
}
