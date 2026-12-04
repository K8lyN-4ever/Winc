//! `theme` 的测试：文件类型图标的识别顺序、各套配色的对比度底线、对比度保护与项目徽章。

use super::*;

#[test]
fn file_kinds_follow_whole_names_then_extensions() {
    use FileGlyph::*;
    let glyph = |name: &str| file_kind(name).0;
    assert_eq!(glyph("photo.HEIC"), Image);
    assert_eq!(glyph("logo.svg"), Image);
    assert_eq!(glyph("song.flac"), Audio);
    assert_eq!(glyph("clip.mov"), Video);
    assert_eq!(glyph("Inter.woff2"), Font);
    assert_eq!(glyph("dist.tar.gz"), Archive);
    assert_eq!(glyph("libfoo.dylib"), Binary);
    assert_eq!(glyph("Cargo.lock"), Lock);
    assert_eq!(glyph("id_ed25519.pub"), Lock);
    // 整个名字先认：没有扩展名的、点开头的、带点的。
    assert_eq!(glyph("Dockerfile"), Docker);
    assert_eq!(glyph("Dockerfile.dev"), Docker);
    assert_eq!(glyph("docker-compose.yml"), Docker);
    assert_eq!(glyph(".dockerignore"), Docker);
    assert_eq!(glyph("Makefile"), Shell);
    assert_eq!(glyph("go.mod"), Package);
    assert_eq!(glyph("package.json"), Package);
    assert_eq!(glyph("Cargo.toml"), Package);
    assert_eq!(glyph(".env.local"), Key);
    assert_eq!(glyph(".gitignore"), Git);
    assert_eq!(glyph(".gitattributes"), Git);
    assert_eq!(glyph("LICENSE"), License);
    assert_eq!(glyph("LICENSE.md"), License);
    assert_eq!(glyph("README.zh-CN.md"), Info);
    assert_eq!(glyph("NOTES.md"), Markdown);
    assert_eq!(glyph("turbo.json"), Json);
    assert_eq!(glyph("config.yaml"), Config);
    assert_eq!(glyph("ruff.toml"), Config);
    assert_eq!(glyph(".editorconfig"), Config);
    // NOTICE 是普通文档，LICENSE 才是许可证。
    assert_eq!(glyph("NOTICE.txt"), Text);
    assert_eq!(glyph("NOTICE"), Text);
    assert_eq!(glyph("COPYING"), License);
    assert_eq!(glyph("COPYING.LESSER"), License);
    assert_eq!(glyph("LICENSE-MIT"), License);
    assert_eq!(glyph("LICENSE_APACHE"), License);
    // 扩展名说明了是什么时不按名字认：这些是代码。
    assert_eq!(glyph("copying.rs"), Letters("RS"));
    assert_eq!(glyph("notice.rs"), Letters("RS"));
    assert_eq!(glyph("readme.py"), Letters("PY"));
    assert_eq!(glyph("license.json"), Json);
    // 扩展名表没有、编辑器能高亮的：按该语言的主扩展名配图标。
    assert_eq!(glyph("BUILD.bzl"), Letters("PY"));
    assert_eq!(file_kind("build.zon"), file_kind("build.zig"));
    assert_eq!(file_kind("main.tftest"), file_kind("main.tf"));
    assert_eq!(file_kind("index.php5"), file_kind("index.php"));
    assert_eq!(glyph("data.tab"), Table);
    assert_eq!(glyph("notes.mkd"), Markdown);
    // 界面文字的翻译、私钥、direnv 的脚本。
    assert_eq!(glyph("menu.ftl"), Data);
    assert_eq!(glyph("zh_CN.po"), Data);
    assert_eq!(glyph("Localizable.xcstrings"), Data);
    assert_eq!(glyph("server.key"), Lock);
    assert_eq!(glyph(".envrc"), Shell);
    assert_eq!(glyph(".env"), Key);
    assert_eq!(glyph("VERSION"), Plain);
    assert_eq!(glyph("README-zh.md"), Info);
}

#[test]
fn file_kinds_cover_each_ecosystem() {
    use FileGlyph::*;
    let glyph = |name: &str| file_kind(name).0;
    // 各生态的锁文件按整个名字认，不当成 JSON、YAML、TOML、HCL。
    for name in [
        "npm-shrinkwrap.json",
        "deno.lock",
        "pdm.lock",
        "Package.resolved",
        "pubspec.lock",
        "Manifest.toml",
        "go.work.sum",
        ".terraform.lock.hcl",
        "gradle.lockfile",
        "packages.lock.json",
    ] {
        assert_eq!(glyph(name), Lock, "{name}");
    }
    // 包的清单：整个名字或扩展名。
    for name in [
        "Package.swift",
        "pubspec.yaml",
        "mix.exs",
        "build.sbt",
        "Project.toml",
        "deno.json",
        "settings.gradle.kts",
        "requirements-dev.txt",
        "vcpkg.json",
        "App.csproj",
        "Winc.sln",
        "demo.cabal",
        "project.pbxproj",
    ] {
        assert_eq!(glyph(name), Package, "{name}");
    }
    // 构建脚本与 Makefile 同一个提示符；Bazel 的 BUILD 不当成 Python。
    for name in [
        "BUILD",
        "BUILD.bazel",
        "MODULE.bazel",
        "meson.build",
        "gradlew",
        "Makefile.am",
    ] {
        assert_eq!(glyph(name), Shell, "{name}");
    }
    assert_eq!(glyph(".tool-versions"), Config);
    assert_eq!(glyph(".python-version"), Config);
    // 各种 ignore 文件、模板、用文字写的图。
    for name in [".stylelintignore", ".vscodeignore", ".gcloudignore"] {
        assert_eq!(glyph(name), Data, "{name}");
    }
    for name in ["page.hbs", "base.html.j2", "index.pug", "Index.cshtml"] {
        assert_eq!(glyph(name), Code, "{name}");
    }
    assert_eq!(glyph("flow.mmd"), Code);
    assert_eq!(glyph("arch.drawio"), Image);
    // 其他语言、脚本、二进制和证书。
    for name in [
        "solver.f90",
        "unit.pas",
        "main.adb",
        "top.vhd",
        "player.gd",
        "app.coffee",
    ] {
        assert_eq!(glyph(name), Code, "{name}");
    }
    assert_eq!(glyph("setup.vbs"), Shell);
    assert_eq!(glyph("native.pyd"), Binary);
    assert_eq!(glyph("vault.kdbx"), Lock);
    assert_eq!(glyph("report.qmd"), Markdown);
    // 轮转的日志按编辑器的识别仍是日志。
    assert_eq!(glyph("app.log.1"), Text);
    // 锁文件按整个名字认，不当成 JSON、YAML。
    assert_eq!(glyph("pnpm-lock.yaml"), Lock);
    assert_eq!(glyph("package-lock.json"), Lock);
    assert_eq!(glyph("users.csv"), Table);
    assert_eq!(glyph("schema.sql"), Database);
    assert_eq!(glyph("main.rb"), Letters("RB"));
    // 常见语言是缩写，JSX、TSX 和 JS、TS 同一个缩写、换个颜色。
    assert_eq!(glyph("app.ts"), Letters("TS"));
    assert_eq!(glyph("App.tsx"), Letters("TS"));
    assert_ne!(file_kind("app.ts").1, file_kind("App.tsx").1);
    assert_eq!(glyph("Index.ets"), Letters("ETS"));
    assert_eq!(file_kind("Index.ets").1, file_kind("app.ts").1);
    assert_eq!(glyph("index.mjs"), Letters("JS"));
    assert_eq!(glyph("main.py"), Letters("PY"));
    assert_eq!(glyph("main.go"), Letters("GO"));
    assert_eq!(glyph("lib.rs"), Letters("RS"));
    assert_eq!(glyph("main.c"), Letters("C"));
    assert_eq!(glyph("main.cpp"), Letters("C++"));
    assert_eq!(glyph("Main.java"), Java);
    assert_eq!(glyph("App.vue"), Code);
    // LaTeX 的源文件和宏包是 TEX，参考文献库仍是文档。
    assert_eq!(glyph("paper.tex"), Letters("TEX"));
    assert_eq!(glyph("thesis.cls"), Letters("TEX"));
    assert_eq!(glyph("refs.bib"), Text);
    // `file_kind` 给出的每种记号都在 `FileGlyph::ALL` 里：目录菜单按它事先画图标。
    let samples = [
        "a.ts",
        "a.ets",
        "a.tex",
        "a.js",
        "a.py",
        "a.go",
        "a.rs",
        "a.c",
        "a.cpp",
        "a.cs",
        "a.kt",
        "a.rb",
        "a.swift",
        "a.java",
        "a.json",
        "a.yaml",
        "a.toml",
        "a.md",
        "Dockerfile",
        ".gitignore",
        "LICENSE",
        "README",
        ".env",
        "package.json",
        "a.csv",
        "a.sql",
        "a.txt",
        "a.bin",
        "a.png",
        "a.zip",
        "a.mp3",
        "a.mp4",
        "a.ttf",
        "a.lock",
        "a.sh",
        "a.vue",
        "a.xyz",
    ];
    for name in samples {
        assert!(FileGlyph::ALL.contains(&glyph(name)), "{name}");
    }
    assert_eq!(glyph("whatever.xyz"), Plain);
}

#[test]
fn built_in_tokens_rebuild_the_static_palettes() {
    let themes = Themes::built_in();
    for theme in themes.list(false).iter().chain(themes.list(true)) {
        let base = list::BuiltIn::by_id(&theme.id).unwrap();
        assert_eq!(&base.build(base.tokens), base.palette, "{}", theme.id);
    }
}

#[test]
fn winc_themes_are_comfortable_and_readable() {
    let themes = Themes::built_in();
    for (id, p) in [
        ("winc-night", &WINC_NIGHT),
        ("winc-slate", &WINC_SLATE),
        ("winc-day", &WINC_DAY),
        ("winc-paper", &WINC_PAPER),
    ] {
        // 设置里选得到。
        assert!(themes.list(p.dark).iter().any(|t| t.id == id), "{id}");
        // 底色不用纯黑纯白。
        let bg = luminance(p.editor_bg);
        assert!(bg > 0.005 && bg < 0.97, "{id} card: {bg:.3}");
        let ratio = |c| contrast(c, p.editor_bg);
        assert!(ratio(p.text) >= 7.0, "{id} text: {:.2}", ratio(p.text));
        assert!(ratio(p.syntax_text) >= 7.0, "{id} syntax text");
        assert!(ratio(p.text_muted) >= 4.5, "{id} muted");
        assert!(ratio(p.syntax_comment) >= 4.5, "{id} comment");
        assert!(
            contrast(p.text_on_accent, p.accent_fill) >= 4.5,
            "{id} accent fill"
        );
        assert!(contrast(p.text, p.selection) >= 4.5, "{id} selection");
        let syntax = [
            p.syntax_keyword,
            p.syntax_builtin,
            p.syntax_string,
            p.syntax_number,
            p.syntax_function,
            p.syntax_decorator,
            p.syntax_property,
        ];
        for (i, &c) in syntax.iter().enumerate() {
            assert!(ratio(c) >= 5.9, "{id} syntax {i}: {:.2}", ratio(c));
            // 每种语法色各不相同，也不和正文同色。
            assert!(
                c != p.syntax_text && !syntax[i + 1..].contains(&c),
                "{id} {i}"
            );
        }
    }
}

/// 局部变量和参数用正文色：GoLand 只把结构体字段、字段访问和常量画成属性色，
/// 变量和参数不额外上色。以前这里借用了属性色，几乎每个标识符都成了紫色。
#[test]
fn variables_and_parameters_use_the_text_color() {
    for p in [&WINC_NIGHT, &WINC_DAY, &DARK, &LIGHT] {
        assert_eq!(p.token(winc_syntax::TokenKind::Variable), p.syntax_text);
    }
}
