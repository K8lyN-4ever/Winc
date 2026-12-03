//! winc 桌面程序的实现：读取配置和状态，按命令行参数或上次的现场打开文件，创建窗口和事件循环。
//!
//! 入口是 [`run`]，由可执行文件 `winc` 调用。`app` 模块放 `App` 的状态与各项功能，`view` 绘制并把
//! 几何交给 `layout`，`keymap`、`theme`、`icons` 给出快捷键、配色和尺寸，`field` 是单行输入框，
//! `macos` 放直接调用 `AppKit` 的能力。Windows 上是图形界面程序：从命令行启动时接上该命令行的
//! 控制台，`--help` 和错误信息输出到该控制台（`windows::attach_console`）。

// 测试直接在本机的临时目录中准备和检查文件。
#![cfg_attr(test, allow(clippy::disallowed_methods))]

mod app;
mod askpass;
mod bench;
mod cli;
#[cfg(all(unix, not(target_os = "macos")))]
mod color_scheme;
mod crash;
mod credentials;
mod elevated;
mod field;
mod frame_log;
mod icons;
mod instance;
mod keymap;
#[cfg(target_os = "macos")]
mod large_alloc;
mod layout;
#[cfg(target_os = "macos")]
mod macos;
#[cfg(all(unix, not(target_os = "macos")))]
mod portal;
#[cfg(any(windows, target_os = "macos", test))]
mod recents;
mod relaunch;
mod release_notes;
mod shell_command;
mod shell_integration;
mod system;
mod theme;
#[cfg(all(unix, not(target_os = "macos")))]
mod trash;
#[cfg(not(target_os = "macos"))]
mod updates;
mod view;
#[cfg(all(unix, not(target_os = "macos")))]
mod wayland;
mod web;
mod winc;
#[cfg(windows)]
mod windows;
#[cfg(all(unix, not(target_os = "macos")))]
mod x11;

/// 大块内存释放后立即归还给系统。
#[cfg(target_os = "macos")]
#[global_allocator]
static ALLOC: large_alloc::LargeAlloc = large_alloc::LargeAlloc;

use std::path::{Path, PathBuf};
use std::sync::Arc;

use winc_config::{Config, Session, State};
use winc_editor::Editor;
use winit::event_loop::EventLoop;

use app::App;
use bench::Bench;
use winc::{Envelope, Winc};

/// 运行 winc：按命令行参数或上次的现场打开文件，创建窗口并运行事件循环，直到全部窗口关闭。
///
/// 无需窗口的情形（输出用法或版本、把目标交给已在运行的 winc、参数有误）直接返回或退出进程。
pub fn run() {
    // 作为 `git`、`ssh` 的 askpass 程序启动时不创建窗口。
    if let Some(code) = askpass::helper() {
        std::process::exit(code);
    }
    // 以管理员身份启动、只写一个文件的写入进程，同样不创建窗口。
    if let Some(code) = elevated::helper() {
        std::process::exit(code);
    }
    // 在启动任何线程之前取出激活令牌，见 `LaunchTokens::take`。
    let tokens = instance::LaunchTokens::take();
    shell_command::enter_real_path();
    crash::install();
    // 本线程是界面线程：不等待远端主机的应答，访问远端文件的操作都在后台线程上进行。
    winc_backend::remote::forbid_blocking();
    // 连接断开时各项操作失败的原因原样出现在提示里：用界面语言说明。
    winc_backend::remote::describe_unavailable(|what| {
        use winc_backend::remote::Unavailable;
        match what {
            Unavailable::Lost => winc_i18n::t!("workspace-remote-error-lost").to_owned(),
            Unavailable::NotConnected => {
                winc_i18n::t!("workspace-remote-error-not-connected").to_owned()
            }
        }
    });
    #[cfg(windows)]
    windows::attach_console();
    // `--help` 和无法识别的选项不需要窗口，先处理参数；用法与错误信息按系统语言输出。
    winc_i18n::set_locale(winc_i18n::Locale::system());
    let args = match cli::parse(std::env::args_os().skip(1)) {
        Ok(args) if args.help => {
            println!("{}", cli::usage());
            return;
        }
        Ok(args) if args.version => {
            println!("winc {}", winc_version::VERSION);
            return;
        }
        Ok(args) => args,
        Err(message) => {
            eprintln!("{message}");
            std::process::exit(2);
        }
    };

    let bench = Bench::from_env();
    bench.on_start();

    // 便携版首次运行时导入用户目录中的配置和状态，须在读取配置之前；测量时不读写状态，不导入。
    if !bench.silent() {
        winc_config::files::import_into_portable();
    }

    // 配置必须在加载字体之前读出，第一帧即使用用户指定的字体和字号。读入配置时的问题按系统语言
    // 描述（语言已在处理参数之前设定），界面语言随后按配置设定。
    let (config, mut problems) = Config::load();
    set_locale(config.language.unwrap_or_default().resolve());
    problems.extend(keymap::install_from(&config));
    app::install_extension_languages(&config);
    for problem in &problems {
        eprintln!("winc: {problem}");
    }

    // 非 UTF-8 文件按内容推测编码；内容很短、特征不足时参考用户的语言（简体中文倾向 GBK）。
    // 必须在打开文件之前设置。
    set_encoding_region();

    // 在创建窗口之前读入文件，使第一帧即可显示内容。
    let mut editor = Editor::default();
    editor.tab_width = config.tab_width.unwrap_or(editor.tab_width);

    // 最近打开的目录和上次的现场。测量时不读也不写：测量对象只能是命令行给出的样本文件，
    // 且样本目录不能进入用户的最近列表。
    let state_path = (!bench.silent()).then(winc_config::state_path).flatten();
    let state = state_path
        .as_deref()
        .map(State::load_from)
        .unwrap_or_default();
    // 记下的显示方式要在打开任何文件之前设好。
    editor.preview_defaults = app::preview::images::preview_defaults(&state);

    // 未保存内容的备份目录位于状态文件所在目录下；测量时不读也不写。
    let backup_root = state_path
        .as_deref()
        .and_then(Path::parent)
        .map(|dir| dir.join("backups"));

    // 已经有 winc 在运行：交给它打开并切到前台，本进程不再启动。临时打开（`--wait`、`-`）要等标签关
    // 闭或读标准输入，总是自己打开；测量时、指定了 `--new-instance` 时也不交出去。读不了的目标现在
    // 就报告：之后可能交给其他进程，错误不再回到这个终端。
    let mut args = args;
    if let Err(message) = cli::check_inputs(&args) {
        eprintln!("winc: {message}");
        std::process::exit(1);
    }
    let failed = shell_command::report_unreadable(&mut args);
    if failed && args.targets.is_empty() {
        std::process::exit(1);
    }
    if !args.one_off() && !args.new_instance && !bench.silent() && hand_over(&args, &tokens) {
        std::process::exit(i32::from(failed));
    }
    // 从终端启动时窗口进程转到后台，命令立即返回。
    if !bench.silent() && shell_command::detach(&args, &tokens) {
        std::process::exit(i32::from(failed));
    }

    // 在打开文件、恢复现场和建立事件循环的同时读取主题目录。
    let themes_dir = winc_config::themes_dir();
    let theme_loader = {
        let dir = themes_dir.clone();
        std::thread::Builder::new()
            .name("winc-themes-load".to_owned())
            .spawn(move || theme::Themes::load(dir.as_deref()))
    };

    let opened = open_targets(&mut editor, &args);
    for problem in &opened.problems {
        eprintln!("winc: {problem}");
    }
    // `--wait` 给的全是打不开的目标（例如目录）时没有标签可等，窗口在命令行目标处理完之后
    // 不会自行退出，调用 winc 的程序（如 `git`）会一直等待。此时直接以失败状态退出。
    if args.wait && !args.stdin && args.diffs.is_empty() && editor.documents.is_empty() {
        eprintln!(
            "winc: {}",
            winc_i18n::t!("cmd-cli-wait-needs-openable-file")
        );
        std::process::exit(1);
    }
    // 没有命令行目标时恢复上次的现场；没有现场则显示开始页。上次打开的是项目时，窗口建好后按
    // 项目文件打开（见 `App::open_folder_now`）。
    let restore = args.targets.is_empty() && !args.one_off();
    let last_project =
        (state.last.clone()).filter(|last| restore && app::workspace::project::is_project(last));
    let session = (restore && last_project.is_none())
        .then(|| state.last_session())
        .flatten()
        .filter(|session| open_session_folder(&mut editor, session));
    let restored_folder = session.is_some();
    // 从命令行打开的目录没有现场，只恢复其未保存的内容；临时打开时不恢复任何内容。
    let restored = if args.one_off() {
        Default::default()
    } else {
        app::restore_at_launch(&mut editor, session, backup_root.as_deref())
    };
    let silent = bench.silent();
    // 上次退出时其他窗口开着的目录：没有命令行目标时与恢复上次的现场一样全部打开，各占一个窗口。
    let others = if args.targets.is_empty() && !args.one_off() {
        state.others.clone()
    } else {
        Vec::new()
    };

    let mut builder = EventLoop::<Envelope>::with_user_event();

    // 测量时静默运行：`Accessory` 策略下应用不出现在程序坞和 ⌘Tab 中，也不占用菜单栏；
    // 不调用 `activateIgnoringOtherApps`，键盘焦点保留在当前前台应用上。
    #[cfg(target_os = "macos")]
    if silent {
        use winit::platform::macos::{ActivationPolicy, EventLoopBuilderExtMacOS};
        builder
            .with_activation_policy(ActivationPolicy::Accessory)
            .with_activate_ignoring_other_apps(false)
            .with_default_menu(false);
    }

    let event_loop = match builder.build() {
        Ok(event_loop) => event_loop,
        Err(e) => {
            eprintln!(
                "winc: {}",
                winc_i18n::t!("cmd-cli-event-loop-failed", error = e.to_string())
            );
            std::process::exit(1);
        }
    };

    // X11、Wayland 上经门户读取系统的外观，在建窗口之前开始。
    #[cfg(all(unix, not(target_os = "macos")))]
    {
        let proxy = event_loop.create_proxy();
        color_scheme::watch(move |theme| {
            let _ = proxy.send_event(Envelope {
                to: winc::Recipient::Active,
                event: app::UserEvent::SystemThemeChanged(theme),
            });
        });
    }

    // 拖到程序坞图标上、由系统转交给 winc 打开的文件和目录。winc 因此被启动时，系统在启动
    // 完成之前就交来这些路径，因此必须在事件循环开始运行之前注册回调；这些事件在窗口建好以后
    // 才处理。测量时不注册，样本文件只能由命令行指定。
    #[cfg(target_os = "macos")]
    if !silent {
        let proxy = event_loop.create_proxy();
        macos::on_open_files(move |targets| {
            let _ = proxy.send_event(Envelope {
                to: winc::Recipient::Active,
                event: app::UserEvent::Opened(targets),
            });
        });
    }

    let (themes, theme_problems) = match theme_loader {
        Ok(worker) => worker
            .join()
            .unwrap_or_else(|panic| std::panic::resume_unwind(panic)),
        Err(_) => theme::Themes::load(themes_dir.as_deref()),
    };
    let themes = Arc::new(themes);
    for problem in &theme_problems {
        eprintln!("winc: {problem}");
    }

    // 设置页的改动写回该路径；无法计算路径（没有 HOME）时只修改内存中的配置。
    let config_path = winc_config::config_path();
    // 临时打开（`--wait`、`-`）和测量时只有这一个窗口：不记现场、不备份，新窗口没有可记录的状态。
    let template = (!args.one_off() && !silent).then(|| winc::Template {
        config_path: config_path.clone(),
        state_path: state_path.clone(),
        backup_root: backup_root.clone(),
        themes: Arc::clone(&themes),
    });
    let mut winc = Winc::new(Some(event_loop.create_proxy()), template);
    winc.watch_themes(themes_dir);
    let (key, proxy) = winc.reserve();
    // 字体在建窗口之前加载，界面状态一开始就按真实的字体度量排版。
    let fonts = match cpui_render::FontSystem::new(&app::font_set(&config)) {
        Ok(fonts) => fonts,
        Err(e) => {
            eprintln!("winc: 无法初始化渲染：{e}");
            std::process::exit(1);
        }
    };
    let mut app = App::new(editor, proxy, bench, config, fonts, themes);
    // 第一个窗口出示启动本进程时给出的激活令牌，合成器随之结束启动通知。
    app.set_activation(tokens.for_window(is_wayland(&event_loop)));
    app.watch_git_output();
    winc_editor::proxy::follow_system_proxy(app.config.system_proxy != Some(false));
    app.store.config_path = config_path;
    app.git.commit.set_flat(!state.commit_tree);
    let sort = crate::app::CommitSort::from_key(&state.commit_sort);
    app.git.commit.set_sort(sort);
    app.editor.diff_unified = app.config.diff_inline == Some(true);
    (app.editor).set_align_columns(app.config.align_columns != Some(false));
    app.editor.diff_collapse = app.config.diff_collapse_unchanged == Some(true);
    app.state = state;
    app.vim_restore_history();
    if restored_folder {
        app.restore_launch_group();
    }
    app.restore_text_places();
    app.restore_panel_width();
    app.load_at_launch(opened.jumps);
    if !args.targets.is_empty() {
        app.announce_new_file();
    }
    // 临时打开（`--wait`、`-`）时不记录现场、不加入最近列表、不备份，下次启动的状态不受影响。
    // `--diff` 的各对在后台比较，`--wait` 等待其结果（见 `App::diff_resolved`）。
    if args.one_off() {
        app.start_one_off(&args);
        app.open_diffs(&args.diffs);
        app.start_merges(&args.merges);
    } else {
        app.store.state_path = state_path;
        app.backup.root = backup_root;
        app.adopt_restored(restored);
        app.reveal_restored();
        if let Some(file) = opened.project.as_deref().or(last_project.as_deref())
            && app.editor.root().is_none()
        {
            app.open_folder_now(file);
        }
        // 测量时没有状态文件：不记录版本，开始页也不显示「首次设置」。
        if app.store.state_path.is_some() {
            app.note_version();
        }
        // 从命令行打开的目录同样记入「最近打开」。
        app.remember_workspace();
        // 远端的目录启动时没有连接，无法像本机目录那样直接打开，在后台连接：命令行上的
        // `ssh://` 参数，或者上次开着的远端目录。
        match cli::remote_open(&args.targets) {
            Some(open) => app.open_remote(open),
            None if args.targets.is_empty() => {
                let reconnecting = app.restore_remote_folder();
                if !reconnecting && args.diffs.is_empty() {
                    app.start_with_new_file();
                }
            }
            None => {}
        }
        app.open_diffs(&args.diffs);
        app.start_merges(&args.merges);
    }

    winc.add(key, app);
    winc.restore_windows(&others);
    // 指定了 `--new-instance` 的进程不接收之后启动的 winc 交来的目录和文件，这些仍交给原来
    // 运行着的 winc。
    if !args.new_instance {
        winc.listen_for_launches();
    }
    if let Err(e) = event_loop.run_app(&mut winc) {
        eprintln!("winc: {e}");
        std::process::exit(1);
    }
    if winc.fails_on_exit() {
        std::process::exit(1);
    }
    // 更新程序启动新版本时不再重复启动。
    #[cfg(not(target_os = "macos"))]
    let relaunched = updates::after_exit();
    #[cfg(target_os = "macos")]
    let relaunched = false;
    if !relaunched {
        relaunch::after_exit();
    }
}

/// 按命令行参数打开目录和文件的结果。
#[derive(Debug, Default)]
pub(crate) struct Opened {
    /// 需要提示用户的问题。
    pub problems: Vec<String>,
    /// 还没有读取的文档读好以后要跳到的位置。
    pub jumps: Vec<(winc_editor::DocumentId, winc_editor::goto::TargetPos)>,
    /// 要打开的项目文件，在窗口建好后打开（见 [`App::open_folder_now`]）。
    pub project: Option<PathBuf>,
}

/// 按命令行参数打开目录和文件。
///
/// 只给出文件时不打开其所在的目录；带位置的目标（`文件:行` 等）选中该处。
/// 不存在的文件打开为新文件，保存时才写入磁盘（见 [`Editor::open_tab_or_new`]）。
/// 大文件只开标签不读取，留给窗口在后台读取（见 [`App::load_at_launch`]）。临时打开（`--wait`、
/// `-`）时不接受目录。远端的目标（`ssh://`）跳过：连接之后才能打开，见 [`cli::remote_open`]。
pub(crate) fn open_targets(editor: &mut Editor, args: &cli::Args) -> Opened {
    let mut problems = Vec::new();
    let mut jumps = Vec::new();
    let mut first_file = None;
    let mut project = None;
    let local = args.targets.iter();
    for target in local.filter(|t| !winc_backend::is_remote(&t.path)) {
        let is_project = app::workspace::project::is_project(&target.path);
        if is_project && !args.one_off() {
            project.get_or_insert_with(|| target.path.clone());
            continue;
        }
        if winc_backend::fs::is_dir(&target.path) || is_project {
            if args.one_off() {
                let path = target.path.display().to_string();
                problems.push(winc_i18n::t!("cmd-cli-wait-folder", path = path));
                continue;
            }
            if let Err(e) = editor.open_folder(&target.path) {
                let (path, error) = (target.path.display().to_string(), e.to_string());
                problems.push(winc_i18n::t!(
                    "cmd-cli-open-failed",
                    path = path,
                    error = error
                ));
            }
            continue;
        }
        if cli::names_folder(&target.path) && !winc_backend::fs::exists(&target.path) {
            let path = target.path.display().to_string();
            let error = winc_i18n::t!("cmd-cli-no-such-folder");
            problems.push(winc_i18n::t!(
                "cmd-cli-open-failed",
                path = path,
                error = error
            ));
            continue;
        }
        let index = editor.open_tab_or_new(&target.path);
        if winc_editor::opens_as_large(&target.path) {
            if let Some(pos) = target.pos {
                jumps.push((editor.documents[index].id, pos));
            }
            first_file.get_or_insert(index);
            continue;
        }
        editor.load(index);
        if let Some(pos) = target.pos {
            // 光标停在起点，范围比窗口高时显示起点（同 `App::go_to_target`）。
            let doc = &mut editor.documents[index];
            let (start, end) = pos.resolve(doc.text());
            doc.selection = winc_core::Selection::new(end, start);
        }
        first_file.get_or_insert(index);
    }

    if let Some(index) = first_file {
        editor.active = Some(index);
    }
    Opened {
        problems,
        jumps,
        project,
    }
}

/// 是否已将要打开的目录和文件交给正在运行的 winc，由该进程切到打开该目录的窗口、新建窗口或
/// 切到前台。
fn hand_over(args: &cli::Args, tokens: &instance::LaunchTokens) -> bool {
    let targets = args.targets.iter().map(|t| cli::Target {
        path: instance::absolute(&t.path),
        ..t.clone()
    });
    let diffs = args.diffs.iter().map(|d| cli::Diff {
        left: instance::absolute(&d.left),
        right: instance::absolute(&d.right),
    });
    let merges = args.merges.iter().map(|m| cli::Merge {
        ours: instance::absolute(&m.ours),
        theirs: instance::absolute(&m.theirs),
        base: instance::absolute(&m.base),
        result: instance::absolute(&m.result),
    });
    instance::forward_to_app(&instance::Launch {
        targets: targets.collect(),
        diffs: diffs.collect(),
        merges: merges.collect(),
        token: tokens.forwarded().map(str::to_owned),
    })
}

/// 事件循环是否使用 Wayland。
#[cfg(all(unix, not(target_os = "macos")))]
fn is_wayland<T>(event_loop: &EventLoop<T>) -> bool {
    use winit::platform::wayland::EventLoopExtWayland;
    event_loop.is_wayland()
}

/// 事件循环是否使用 Wayland；本平台始终为否。
#[cfg(not(all(unix, not(target_os = "macos"))))]
fn is_wayland<T>(_event_loop: &EventLoop<T>) -> bool {
    false
}

/// 设置界面语言，返回汉字字形所用的语言（[`cjk_language`]）是否随之变化。
///
/// 返回值为 `true` 时已有的渲染器需要重新加载字体。
pub(crate) fn set_locale(locale: winc_i18n::Locale) -> bool {
    let before = cjk_language();
    winc_i18n::set_locale(locale);
    cjk_language() != before
}

/// 返回汉字字形所用的语言，按界面语言决定。
///
/// 界面为中文时使用简体中文字形，界面文字与字形一致；界面为英文时界面上没有汉字，文件中的
/// 汉字按系统语言选择字形（繁体中文、日文、韩文的地区各用本地字形），返回 `None`。
pub(crate) fn cjk_language() -> Option<&'static str> {
    match winc_i18n::locale() {
        winc_i18n::Locale::ZhCn => Some("zh-cn"),
        winc_i18n::Locale::EnUs => None,
    }
}

/// 按系统语言设置推测编码时参考的地区。
///
/// macOS 上向系统查询首选语言（从图形界面启动的应用没有 `LANG`），其他系统读取环境变量。
fn set_encoding_region() {
    #[cfg(target_os = "macos")]
    let language = crate::macos::preferred_language();
    #[cfg(not(target_os = "macos"))]
    let language = ["LC_ALL", "LC_CTYPE", "LANG"]
        .iter()
        .find_map(|key| std::env::var(key).ok().filter(|v| !v.is_empty()));
    if let Some(language) = language {
        winc_editor::encoding::set_region_from_language(&language);
    }
}

/// 打开上次退出时的项目目录，返回是否打开成功。
///
/// 目录已不存在时不做任何事，开始页的最近列表仍保留该条目。标签由 `app::restore_at_launch`
/// 按现场恢复。
pub(crate) fn open_session_folder(editor: &mut Editor, session: &Session) -> bool {
    winc_backend::fs::is_dir(&session.folder) && editor.open_folder(&session.folder).is_ok()
}
