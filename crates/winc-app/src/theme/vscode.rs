//! 从本机 VS Code 配色文件读取基本颜色，交给现有主题格式生成预览和可独立使用的文件。

mod sources;
#[cfg(test)]
mod tests;
pub(crate) use sources::{Source, installed};

use std::collections::BTreeMap;
use std::io::Read;
use std::path::{Path, PathBuf};

use winc_config::Json;
use winc_i18n::t;

use super::list::BuiltIn;
use super::{Color, Palette, Tokens, custom, luminance, mix};

#[derive(Debug)]
pub(crate) struct Import {
    pub(crate) name: String,
    pub(crate) palette: Palette,
    pub(crate) skipped: usize,
    tokens: Tokens,
}

impl Import {
    pub(crate) fn file(&self, name: &str) -> String {
        custom::theme_file(
            name,
            BuiltIn::default_for(self.palette.dark).id,
            &self.tokens,
        )
    }
}

// 一个普通的配色文件通常在几百 KB 以内。对整条继承链共用读取预算。
const BYTE_LIMIT: usize = 16 * 1024 * 1024;

#[allow(
    clippy::disallowed_methods,
    reason = "读取用户选择的本机主题和扩展清单"
)]
fn read(path: &Path, budget: &mut usize) -> Result<String, String> {
    let mut read = || -> std::io::Result<String> {
        if !std::fs::metadata(path)?.is_file() {
            return Err(std::io::Error::other(t!("theme-import-invalid-file")));
        }
        let file = std::fs::File::open(path)?;
        let mut text = String::new();
        file.take(*budget as u64 + 1).read_to_string(&mut text)?;
        *budget = budget
            .checked_sub(text.len())
            .ok_or_else(|| std::io::Error::other(t!("theme-import-too-large")))?;
        Ok(text)
    };
    read().map_err(|error| format!("{}: {error}", path.display()))
}

fn json(path: &Path, budget: &mut usize) -> Result<Json, String> {
    Json::parse_jsonc(&read(path, budget)?)
        .map(|(value, _)| value)
        .ok_or_else(|| {
            format!(
                "{}: {}",
                path.display(),
                t!("config-custom-theme-invalid-json")
            )
        })
}

fn relative(path: &Path, value: &str) -> Result<PathBuf, String> {
    let child = Path::new(value);
    if value.is_empty()
        || child.has_root()
        || child
            .components()
            .any(|part| matches!(part, std::path::Component::Prefix(_)))
    {
        return Err(format!("{}: {value}", path.display()));
    }
    Ok(path.with_file_name(child))
}

#[derive(Default)]
struct Layers {
    colors: BTreeMap<String, Json>,
    rules: Vec<Json>,
    kind: Option<String>,
    name: Option<String>,
    skipped: usize,
}

impl Layers {
    fn load(
        &mut self,
        path: &Path,
        parents: &mut Vec<PathBuf>,
        budget: &mut usize,
    ) -> Result<(), String> {
        let canonical = winc_config::files::canonicalize(path)
            .map_err(|e| format!("{}: {e}", path.display()))?;
        if parents.len() >= 32 || parents.contains(&canonical) {
            return Err(format!(
                "{}: {}",
                path.display(),
                t!("theme-import-inheritance")
            ));
        }
        let data = json(path, budget)?;
        if ["include", "colors", "tokenColors", "semanticTokenColors"]
            .iter()
            .all(|key| data.get(key).is_none())
        {
            return Err(format!(
                "{}: {}",
                path.display(),
                t!("theme-import-invalid-file")
            ));
        }
        parents.push(canonical);
        let invalid = |field: &str| {
            format!(
                "{}: {field}: {}",
                path.display(),
                t!("theme-import-invalid-file")
            )
        };
        if let Some(base) = data.get("include") {
            self.load(
                &relative(path, base.as_str().ok_or_else(|| invalid("include"))?)?,
                parents,
                budget,
            )?;
        }
        parents.pop();
        if let Some(colors) = data.get("colors") {
            self.colors
                .extend(colors.as_object().ok_or_else(|| invalid("colors"))?.clone());
        }
        if let Some(tokens) = data.get("tokenColors") {
            if let Some(file) = tokens.as_str() {
                let path = relative(path, file)?;
                self.rules.extend(sources::textmate(&path, budget)?);
            } else {
                self.rules
                    .extend_from_slice(tokens.as_array().ok_or_else(|| invalid("tokenColors"))?);
            }
        }
        self.skipped += data
            .get("semanticTokenColors")
            .and_then(Json::as_object)
            .map_or(0, BTreeMap::len);
        if let Some(kind) = data.get("type").and_then(Json::as_str) {
            self.kind = Some(kind.to_owned());
        }
        // 子文件未命名时用自己的文件名，不能沿用继承的主题名。
        self.name = data.get("name").and_then(Json::as_str).map(str::to_owned);
        Ok(())
    }
}

fn rgba(value: &str) -> Option<Color> {
    let hex = value.strip_prefix('#')?;
    if !matches!(hex.len(), 3 | 4 | 6 | 8) || !hex.bytes().all(|b| b.is_ascii_hexdigit()) {
        return None;
    }
    let long = hex.len() >= 6;
    let byte = |i| {
        if long {
            u8::from_str_radix(&hex[i * 2..i * 2 + 2], 16).ok()
        } else {
            u8::from_str_radix(&hex[i..i + 1], 16).ok().map(|n| n * 17)
        }
    };
    let mut color = Color::hex(u32::from_be_bytes([0, byte(0)?, byte(1)?, byte(2)?]));
    if matches!(hex.len(), 4 | 8) {
        color.a = f32::from(byte(3)?) / 255.0;
    }
    Some(color)
}

// 用户主题保存为六位十六进制数，预览也使用取整后的同一颜色。
fn over(color: Color, background: Color) -> Color {
    if color.a == 1.0 {
        return color;
    }
    let c = mix(color, background, color.a);
    let byte = |v: f32| (v * 255.0).round() as u8;
    Color::hex(u32::from_be_bytes([0, byte(c.r), byte(c.g), byte(c.b)]))
}

const SCOPES: [&[&str]; 8] = [
    &["keyword", "keyword.control", "storage.type"],
    &[
        "entity.name.type",
        "support.type",
        "entity.name.class",
        "support.class",
    ],
    &["string", "string.quoted"],
    &["constant.numeric", "constant.numeric.integer"],
    &["comment", "comment.line", "comment.block"],
    &["entity.name.function", "support.function"],
    &[
        "meta.annotation",
        "entity.name.function.decorator",
        "storage.type.annotation",
    ],
    &[
        "variable.other.property",
        "support.type.property-name",
        "meta.object-literal.key",
        "entity.other.attribute-name",
    ],
];

fn syntax(layers: &mut Layers) -> [Option<Color>; 10] {
    let mut colors = [None; 10];
    let mut priority = [usize::MAX; 8];
    for rule in &layers.rules {
        let settings = rule.get("settings");
        let Some(fg) = settings
            .and_then(|s| s.get("foreground"))
            .and_then(Json::as_str)
            .and_then(rgba)
        else {
            layers.skipped += 1;
            continue;
        };
        let Some(scope) = rule.get("scope") else {
            colors[0] = Some(fg);
            continue;
        };
        let scopes = scope.as_array().unwrap_or(std::slice::from_ref(scope));
        let mut used = false;
        for selector in scopes
            .iter()
            .filter_map(Json::as_str)
            .flat_map(|s| s.split(','))
            .map(str::trim)
        {
            for (i, names) in SCOPES.iter().enumerate() {
                if let Some(rank) = names.iter().position(|&name| name == selector) {
                    if rank <= priority[i] {
                        colors[i + 1] = Some(fg);
                        priority[i] = rank;
                    }
                    used = true;
                }
            }
        }
        if !used || settings.and_then(|s| s.get("fontStyle")).is_some() {
            layers.skipped += 1;
        }
    }
    colors
}

/// 加载继承的颜色和语法规则。扩展声明的名称、外观优先于文件本身。
pub(crate) fn convert(
    path: &Path,
    source: Option<&Source>,
    fallback_dark: bool,
) -> Result<Import, String> {
    let mut layers = Layers::default();
    layers.load(path, &mut Vec::new(), &mut { BYTE_LIMIT })?;
    let syntax = syntax(&mut layers);
    let lookup = |key: &str| -> Result<Option<Color>, String> {
        let Some(value) = layers.colors.get(key) else {
            return Ok(None);
        };
        if matches!(value, Json::Null) {
            return Ok(None);
        }
        value.as_str().and_then(rgba).map(Some).ok_or_else(|| {
            format!(
                "{}: {key}: {}",
                path.display(),
                t!("theme-import-invalid-color")
            )
        })
    };
    let background = lookup("editor.background")?;
    let dark = source
        .map(|s| s.dark)
        .or(match layers.kind.as_deref() {
            Some("dark" | "hc" | "hcDark") => Some(true),
            Some("light" | "hcLight") => Some(false),
            _ => None,
        })
        .or_else(|| background.map(|c| luminance(c) < 0.35))
        .unwrap_or(fallback_dark);
    let mut tokens = BuiltIn::default_for(dark).tokens;
    if let Some(c) = background {
        tokens.card = over(c, tokens.card);
    }
    let card = tokens.card;
    let set = |dest: &mut Color, keys: &[&str]| -> Result<(), String> {
        for key in keys {
            if let Some(c) = lookup(key)? {
                *dest = over(c, card);
                break;
            }
        }
        Ok(())
    };
    for (dest, keys) in [
        (
            &mut tokens.frame,
            &["titleBar.activeBackground", "sideBar.background"][..],
        ),
        (
            &mut tokens.popup,
            &["quickInput.background", "editorWidget.background"],
        ),
        (&mut tokens.text, &["foreground", "editor.foreground"]),
        (
            &mut tokens.text_muted,
            &["descriptionForeground", "tab.inactiveForeground"],
        ),
        (
            &mut tokens.text_dim,
            &["disabledForeground", "input.placeholderForeground"],
        ),
        (&mut tokens.accent, &["textLink.foreground", "focusBorder"]),
        (&mut tokens.accent_fill, &["button.background"]),
        (
            &mut tokens.error,
            &["editorError.foreground", "errorForeground"],
        ),
        (&mut tokens.warning, &["editorWarning.foreground"]),
        (&mut tokens.selection, &["editor.selectionBackground"]),
    ] {
        set(dest, keys)?;
    }
    for (target, key) in tokens
        .gutter
        .iter_mut()
        .zip(["foreground", "activeForeground"])
    {
        set(target, &[&format!("editorLineNumber.{key}")])?;
    }
    for (target, keys) in tokens.git.iter_mut().zip([
        &[
            "gitDecoration.modifiedResourceForeground",
            "editorGutter.modifiedBackground",
        ][..],
        &[
            "gitDecoration.addedResourceForeground",
            "gitDecoration.untrackedResourceForeground",
            "editorGutter.addedBackground",
        ],
        &[
            "gitDecoration.deletedResourceForeground",
            "editorGutter.deletedBackground",
        ],
        &["gitDecoration.conflictingResourceForeground"],
    ]) {
        set(target, keys)?;
    }
    for (target, key) in tokens.ansi.iter_mut().zip(super::custom::ANSI_KEYS) {
        let (first, rest) = key.split_at(1);
        set(
            target,
            &[&format!(
                "terminal.ansi{}{rest}",
                first.to_ascii_uppercase()
            )],
        )?;
    }
    for (target, color) in tokens.syntax.iter_mut().zip(syntax) {
        if let Some(c) = color {
            *target = over(c, card);
        }
    }
    set(&mut tokens.syntax[0], &["editor.foreground"])?;
    let name = source
        .map(|s| s.name.as_str())
        .or(layers.name.as_deref())
        .filter(|s| !s.trim().is_empty())
        .or_else(|| path.file_stem()?.to_str())
        .unwrap_or("VS Code")
        .to_owned();
    Ok(Import {
        name,
        palette: Palette::build(tokens),
        tokens,
        skipped: layers.skipped,
    })
}
