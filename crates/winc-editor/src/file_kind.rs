//! 文件类别：测试文件和生成文件。
//!
//! 文件树和标签页按类别给文件加一层很淡的底色，打开目录时不必逐个看名字就能把测试文件和
//! 生成代码与普通源码分开。判定只看路径和文件开头几行，不读整个文件。

use std::path::Path;

use crate::Document;

/// 生成标记只在文件开头这几行里查找：Go 的约定是写在包注释之前。
pub const GENERATED_HEAD_LINES: usize = 8;

/// 文件的类别。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FileKind {
    /// 测试文件：命名约定如 Go 的 `_test.go`。
    Test,
    /// 生成文件：命名约定（`*.pb.go`、`zz_generated_*`、`*_gen.go`），或开头的
    /// `// Code generated ... DO NOT EDIT.`。
    Generated,
}

/// 按路径判断文件类别：先看测试文件的命名，再看生成文件的命名和所在目录。
///
/// 只看名字和目录，不读文件内容；打开的文件由 [`document_kind`] 再补上开头的生成标记。
pub fn file_kind(path: &Path) -> Option<FileKind> {
    let name = path.file_name()?.to_string_lossy();
    if is_test(&name) {
        return Some(FileKind::Test);
    }
    if is_generated(path, &name) {
        Some(FileKind::Generated)
    } else {
        None
    }
}

/// 打开的文件 `doc` 的类别：先看路径，文字读进来后再看开头几行的生成标记。
///
/// 生成标记要读文件内容，只在已经打开、文字在内存里的文档上检查；文件树里的行只按路径判断。
pub fn document_kind(doc: &Document) -> Option<FileKind> {
    if let Some(kind) = doc.path.as_deref().and_then(file_kind) {
        return Some(kind);
    }
    let rope = doc.text().rope()?;
    let mut head = String::new();
    for line in 0..rope.len_lines().min(GENERATED_HEAD_LINES) {
        head.push_str(&rope.line(line).to_string());
    }
    head_says_generated(&head).then_some(FileKind::Generated)
}

/// `head` 的前 [`GENERATED_HEAD_LINES`] 行里是否有 Go 的生成标记。
///
/// 约定是 `// Code generated <工具> DO NOT EDIT.`，写在包注释之前；只认整行，注释里提到这些
/// 字样的普通说明不算。
pub fn head_says_generated(head: &str) -> bool {
    head.lines().take(GENERATED_HEAD_LINES).any(|line| {
        let line = line.trim_end();
        line.starts_with("// Code generated ") && line.ends_with(" DO NOT EDIT.")
    })
}

/// 按文件名判断测试文件：Go 的 `_test.go`，以及常见的 Python、JavaScript、TypeScript 写法。
fn is_test(name: &str) -> bool {
    name.ends_with("_test.go")
        || name.ends_with("_test.py")
        || (name.starts_with("test_") && name.ends_with(".py"))
        || [
            ".test.js",
            ".test.jsx",
            ".test.ts",
            ".test.tsx",
            ".spec.js",
            ".spec.jsx",
            ".spec.ts",
            ".spec.tsx",
        ]
        .iter()
        .any(|suffix| name.ends_with(suffix))
}

/// 按文件名和所在目录判断生成文件。
fn is_generated(path: &Path, name: &str) -> bool {
    // `generated.go`、`validation_generated.go`、`zz_generated_deepcopy.go` 都把标记写在名字里。
    if name.contains("generated") {
        return true;
    }
    // protoc 和几个常见工具的输出没有 `generated` 字样。
    if [".pb.go", ".pb.gw.go", ".gen.go"]
        .iter()
        .any(|suffix| name.ends_with(suffix))
        || name == "wire_gen.go"
    {
        return true;
    }
    // 生成器常把输出写成 `*_gen.<扩展名>`：`model_gen.go`、`types_gen.ts`、`schema_gen.py`。
    if name.contains("_gen.") {
        return true;
    }
    // 生成代码常集中放在名为 `generated` 的目录里。
    path.components().any(|part| {
        part.as_os_str()
            .to_string_lossy()
            .eq_ignore_ascii_case("generated")
    })
}

#[cfg(test)]
mod tests {
    use std::path::PathBuf;

    use super::*;

    fn kind(path: &str) -> Option<FileKind> {
        file_kind(&PathBuf::from(path))
    }

    #[test]
    fn test_files_follow_naming_conventions() {
        assert_eq!(
            kind("/repo/internal/app/world_module_test.go"),
            Some(FileKind::Test)
        );
        assert_eq!(kind("/repo/tests/test_parser.py"), Some(FileKind::Test));
        assert_eq!(kind("/repo/web/app.spec.ts"), Some(FileKind::Test));
        assert_eq!(kind("/repo/web/App.test.tsx"), Some(FileKind::Test));
        // 只是名字里带 test 的普通文件不算。
        assert_eq!(kind("/repo/internal/latest.go"), None);
        assert_eq!(kind("/repo/web/contest.ts"), None);
    }

    #[test]
    fn generated_files_follow_names_and_folders() {
        assert_eq!(kind("/repo/generated.go"), Some(FileKind::Generated));
        assert_eq!(
            kind("/repo/internal/data/validation_generated.go"),
            Some(FileKind::Generated)
        );
        assert_eq!(kind("/repo/api/protocol.pb.go"), Some(FileKind::Generated));
        assert_eq!(
            kind("/repo/zz_generated.deepcopy.go"),
            Some(FileKind::Generated)
        );
        // 生成器输出的 `*_gen.<扩展名>`，如 `model_gen.go`。
        assert_eq!(
            kind("/repo/internal/data/model_gen.go"),
            Some(FileKind::Generated)
        );
        assert_eq!(
            kind("/repo/web/api/types_gen.ts"),
            Some(FileKind::Generated)
        );
        // 只是名字里带 `gen` 的普通文件不算。
        assert_eq!(kind("/repo/internal/hydrogen.go"), None);
        assert_eq!(kind("/repo/web/general.ts"), None);
        assert_eq!(
            kind("/repo/internal/data/generated/almanax/calendar.go"),
            Some(FileKind::Generated)
        );
        // 测试文件优先于生成文件的命名判断。
        assert_eq!(
            kind("/repo/internal/data/generated_test.go"),
            Some(FileKind::Test)
        );
        assert_eq!(kind("/repo/internal/app/world_module.go"), None);
    }

    #[test]
    fn generated_marker_is_read_from_the_first_lines() {
        assert!(head_says_generated(
            "// Code generated by protoc-gen-go. DO NOT EDIT.\n\npackage api\n"
        ));
        // 前面有空行、版权注释也可以。
        assert!(head_says_generated(
            "// Copyright 2026\n\n// Code generated by stringer. DO NOT EDIT.\npackage x\n"
        ));
        // 注释里提到这些字样但不是整行的生成标记。
        assert!(!head_says_generated(
            "// This file is not generated. DO NOT EDIT.\npackage x\n"
        ));
        // 标记在开头几行之外时不再检查。
        let late = format!(
            "{}\n// Code generated by x. DO NOT EDIT.\n",
            "// a\n".repeat(8)
        );
        assert!(!head_says_generated(&late));
    }
}
