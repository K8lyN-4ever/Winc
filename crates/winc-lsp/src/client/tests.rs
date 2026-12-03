//! 客户端协议测试，使用管道模拟服务器，并验证进程失去响应时的清理。

use std::io::{BufReader, PipeWriter, pipe};
use std::path::Path;
use std::sync::mpsc::Receiver;

use crate::json::Value;
use crate::{PositionEncoding, Range, transport};

use super::*;

/// 等待单条消息或唤醒的测试时限（5 秒）。
///
/// 为线程调度及关闭握手留出时间，测试失败时也能结束等待。
const WAIT: Duration = Duration::from_secs(5);
/// 文档请求共用的测试 URI（`file:///work/a.rs`）。
///
/// 使用固定 URI，使消息与事件中的文档标识可以直接对照，无需访问磁盘。
const URI: &str = "file:///work/a.rs";
/// 初始化及目录查询共用的测试工作区（`file:///work`）。
///
/// 以协议对象保存，便于直接比较两种消息中的目录字段。
const FOLDER: &str = r#"{"uri":"file:///work","name":"work"}"#;

/// 通过一对管道收发协议消息的测试服务器。
struct Fake {
    /// 向客户端标准输出读取端写入的管道。
    output: PipeWriter,
    /// 从客户端收到的消息。经线程转发，以便测试为等待设置时限。
    messages: Receiver<String>,
}

impl Fake {
    /// 连接读写线程和测试服务器，收到并检查客户端的初始化请求。
    fn start() -> (Client, Self, Receiver<()>) {
        Self::start_at(Path::new("/work"))
    }

    /// 同 [`Fake::start`]，服务器根目录为 `root`：文件监视以它为相对模式的起点。
    fn start_at(root: &Path) -> (Client, Self, Receiver<()>) {
        let root = root.to_path_buf();
        let (wake, wakes) = mpsc::channel();
        let (client, input) = Client::channel(move || {
            let _ = wake.send(());
        });
        let (server_in, client_out) = pipe().unwrap();
        let (client_in, server_out) = pipe().unwrap();
        let send = client.send.clone();
        let shared = Arc::clone(&client.shared);
        std::thread::spawn(move || {
            let result = reader::run(client_in, &send, &shared, &root, FOLDER);
            let _ = send.send(Input::Closed(result));
        });
        let shared = Arc::clone(&client.shared);
        std::thread::spawn(move || {
            let result = writer::run(
                client_out,
                &writer::initialize("file:///work", FOLDER, ""),
                &input,
                &shared,
            );
            shared.finish(result.err().map(|err| err.to_string()));
        });
        let (messages, received) = mpsc::channel();
        std::thread::spawn(move || {
            let mut reader = BufReader::new(server_in);
            let mut body = Vec::new();
            while matches!(
                transport::read(&mut reader, &mut body).unwrap(),
                transport::Frame::Message
            ) {
                let message = std::str::from_utf8(&body).unwrap().to_owned();
                if messages.send(message).is_err() {
                    break;
                }
            }
        });
        let fake = Self {
            output: server_out,
            messages: received,
        };
        let initialize = fake.receive("initialize");
        let params = params(&initialize);
        assert_eq!(
            params.field("workspaceFolders").unwrap().0,
            format!("[{FOLDER}]")
        );
        assert_eq!(
            params
                .field("capabilities")
                .unwrap()
                .field("general")
                .unwrap()
                .field("positionEncodings")
                .unwrap()
                .0,
            r#"["utf-32","utf-16"]"#
        );
        let text = params
            .field("capabilities")
            .unwrap()
            .field("textDocument")
            .unwrap();
        let tags = text
            .field("publishDiagnostics")
            .and_then(|v| v.field("tagSupport"))
            .and_then(|v| v.field("valueSet"))
            .unwrap();
        assert_eq!(tags.0, "[1,2]");
        let actions = text.field("codeAction").unwrap();
        for flag in ["isPreferredSupport", "disabledSupport"] {
            assert!(actions.field(flag).is_some_and(Value::is_true), "{flag}");
        }
        assert!(actions.field("codeActionLiteralSupport").is_some());
        (client, fake, wakes)
    }

    /// 向客户端发送带帧头的 JSON 消息。
    fn send(&mut self, body: &str) {
        transport::write(&mut self.output, body).unwrap();
    }

    /// 用指定的能力应答初始化请求，并等候客户端的就绪通知。
    fn initialize(&mut self, capabilities: &str) {
        self.send(&format!(
            r#"{{"jsonrpc":"2.0","id":0,"result":{{"capabilities":{capabilities}}}}}"#
        ));
        self.receive("initialized");
    }

    /// 返回下一条客户端消息，核对其方法名为 `method`。
    fn receive(&self, method: &str) -> String {
        let message = self.messages.recv_timeout(WAIT).unwrap();
        let value = Value::parse(&message).unwrap();
        assert_eq!(
            value.field("method").and_then(Value::string).as_deref(),
            Some(method)
        );
        message
    }

    /// 返回下一条客户端响应，核对标识的 JSON 原文为 `id`。
    fn response(&self, id: &str) -> String {
        let message = self.messages.recv_timeout(WAIT).unwrap();
        assert_eq!(Value::parse(&message).unwrap().field("id").unwrap().0, id);
        message
    }
}

/// 等待一次唤醒，然后取走已排队的客户端事件。
fn events(client: &Client, wakes: &Receiver<()>) -> Vec<Event> {
    wakes.recv_timeout(WAIT).unwrap();
    client.drain()
}

/// 提取测试消息中的参数对象。
fn params(message: &str) -> Value<'_> {
    Value::parse(message).unwrap().field("params").unwrap()
}

#[test]
fn reader_validates_the_whole_frame_and_keeps_first_rpc_fields() {
    let (client, _input) = Client::channel(|| {});
    let mut frames = Vec::new();
    let valid = r#"{
        "params":{"type":3,"message":"ready","method":"ignored"},
        "m\u0065thod":"window/logMessage","method":"ignored",
        "jsonrpc":"2.0","jsonrpc":"1.0"
    }"#;
    transport::write(&mut frames, valid).unwrap();
    let invalid = r#"{
        "jsonrpc":"2.0","method":"window/logMessage","params":{"type":3,"message":"invalid"},
        "extra":[1,]
    }"#;
    transport::write(&mut frames, invalid).unwrap();
    reader::run(
        frames.as_slice(),
        &client.send,
        &client.shared,
        Path::new("/work"),
        FOLDER,
    )
    .unwrap();
    assert!(
        matches!(&client.drain()[..], [Event::Log(log), Event::Log(skipped)]
        if log.message == "ready" && skipped.kind == 2 && !skipped.show)
    );
}

/// 初始化请求声明补全说明的两种格式、可延迟获取的字段，以及文档高亮。
#[test]
fn initialize_declares_completion_documentation_and_highlights() {
    let message = writer::initialize("file:///work", FOLDER, "");
    let text = params(&message)
        .field("capabilities")
        .and_then(|caps| caps.field("textDocument"))
        .unwrap();
    let item = text
        .field("completion")
        .and_then(|completion| completion.field("completionItem"))
        .unwrap();
    assert_eq!(
        item.field("documentationFormat").unwrap().0,
        r#"["markdown","plaintext"]"#
    );
    let properties = item
        .field("resolveSupport")
        .and_then(|support| support.field("properties"))
        .and_then(Value::array)
        .unwrap()
        .filter_map(Value::text)
        .collect::<Vec<_>>();
    for name in ["documentation", "detail", "additionalTextEdits"] {
        assert!(properties.iter().any(|p| p == name), "{name}");
    }
    assert!(
        item.field("labelDetailsSupport")
            .is_some_and(Value::is_true)
    );
    assert!(text.field("documentHighlight").is_some());
}

/// 正文不是有效的 UTF-8 JSON 时，读取线程跳过该条消息，之后的消息仍然送达。
#[test]
fn reader_skips_an_invalid_message_and_keeps_reading() {
    let (client, _input) = Client::channel(|| {});
    let mut frames = Vec::new();
    transport::write(&mut frames, "{").unwrap();
    frames.extend_from_slice(b"Content-Length: 1\r\n\r\n\xff");
    transport::write(
        &mut frames,
        r#"{"jsonrpc":"2.0","method":"window/logMessage","params":{"type":3,"message":"after"}}"#,
    )
    .unwrap();
    reader::run(
        frames.as_slice(),
        &client.send,
        &client.shared,
        Path::new("/work"),
        FOLDER,
    )
    .unwrap();
    let events = client.drain();
    assert!(
        matches!(&events[..], [Event::Log(a), Event::Log(b), Event::Log(after)]
        if a.kind == 2 && b.kind == 2 && after.message == "after")
    );
}

/// 服务器登记监视模式后，其他程序新建、删除的匹配文件报告给服务器；撤销登记后不再监视。
#[test]
#[cfg(unix)]
fn registered_watchers_report_file_changes() {
    let dir = std::env::temp_dir().join(format!("winc-lsp-watch-{}", std::process::id()));
    // 不解析符号链接：macOS 的临时目录经过链接，系统按真实路径报告，测试据此覆盖路径换算。
    std::fs::create_dir_all(&dir).unwrap();
    let (_client, mut server, _wakes) = Fake::start_at(&dir);
    server.initialize("{}");
    server.send(
        r#"{"jsonrpc":"2.0","id":"w","method":"client/registerCapability","params":{"registrations":[{"id":"files","method":"workspace/didChangeWatchedFiles","registerOptions":{"watchers":[{"globPattern":"**/*.rs"}]}}]}}"#,
    );
    server.response(r#""w""#);

    let file = dir.join("lib.rs");
    std::fs::write(dir.join("notes.txt"), "").unwrap();
    std::fs::write(&file, "").unwrap();
    let uri = crate::file_uri(&file).unwrap();
    let changes = |message: &str| {
        let value = Value::parse(message).unwrap();
        let changes = value.field("params").unwrap().field("changes").unwrap();
        (changes.array().unwrap())
            .map(|c| {
                let kind = c.field("type").unwrap().number::<u8>().unwrap();
                (c.field("uri").unwrap().text().unwrap(), kind)
            })
            .collect::<Vec<_>>()
    };
    let created = server.receive("workspace/didChangeWatchedFiles");
    assert_eq!(changes(&created), [(uri.clone(), 1)]);
    std::fs::remove_file(&file).unwrap();
    let deleted = server.receive("workspace/didChangeWatchedFiles");
    assert_eq!(changes(&deleted), [(uri, 3)]);

    server.send(
        r#"{"jsonrpc":"2.0","id":"u","method":"client/unregisterCapability","params":{"unregisterations":[{"id":"files","method":"workspace/didChangeWatchedFiles"}]}}"#,
    );
    assert_eq!(
        Value::parse(&server.response(r#""u""#))
            .unwrap()
            .field("result")
            .unwrap()
            .0,
        "null"
    );
    std::fs::write(dir.join("later.rs"), "").unwrap();
    assert!(
        server
            .messages
            .recv_timeout(Duration::from_millis(500))
            .is_err()
    );
    std::fs::remove_dir_all(&dir).unwrap();
}

/// 验证初始化、双向请求、取消、超时和正常关闭的消息次序与内容。
#[test]
fn pipe_rpc_lifecycle_requests_timeout_and_cancel() {
    let (mut client, mut server, wakes) = Fake::start();
    server.initialize(r#"{"positionEncoding":"utf-32","hoverProvider":true,"definitionProvider":true,"referencesProvider":true,"completionProvider":{"resolveProvider":true,"triggerCharacters":["."]}}"#);
    assert!(matches!(&events(&client, &wakes)[..], [Event::Ready(caps)]
        if caps.encoding == PositionEncoding::Utf32
            && caps.completion.as_ref().unwrap().trigger_characters == ["."]));

    for (id, method, parameters, field, expected) in [
        (
            r#""config\u002d1""#,
            "workspace/configuration",
            r#"{"items":[{},{}]}"#,
            "result",
            "[null,null]",
        ),
        (
            "5",
            "window/workDoneProgress/create",
            r#"{"token":1}"#,
            "result",
            "null",
        ),
        (
            "6",
            "client/registerCapability",
            r#"{"registrations":[]}"#,
            "result",
            "null",
        ),
        (
            "7",
            "workspace/workspaceFolders",
            "null",
            "result",
            r#"[{"uri":"file:///work","name":"work"}]"#,
        ),
        (
            "8",
            "unknown",
            "null",
            "error",
            r#"{"code":-32601,"message":"Method not found"}"#,
        ),
    ] {
        server.send(&format!(
            r#"{{"jsonrpc":"2.0","id":{id},"method":"{method}","params":{parameters}}}"#
        ));
        assert_eq!(
            Value::parse(&server.response(id))
                .unwrap()
                .field(field)
                .unwrap()
                .0,
            expected
        );
    }

    let pos = Position {
        line: 1,
        character: 2,
    };
    let request = |client: &mut Client, request, timeout| {
        client.request(URI.into(), 37, request, timeout).unwrap()
    };
    let hover = request(&mut client, Request::Hover(pos), WAIT);
    server.receive("textDocument/hover");
    let definition = request(&mut client, Request::Definition(pos), WAIT);
    server.receive("textDocument/definition");
    let refs = request(
        &mut client,
        Request::References {
            position: pos,
            include_declaration: true,
        },
        WAIT,
    );
    assert!(
        params(&server.receive("textDocument/references"))
            .field("context")
            .unwrap()
            .field("includeDeclaration")
            .unwrap()
            .is_true()
    );

    server.send(&format!(r#"{{"jsonrpc":"2.0","id":{definition},"result":[{{"targetUri":"{URI}","targetRange":{{"start":{{"line":0,"character":0}},"end":{{"line":0,"character":5}}}},"targetSelectionRange":{{"start":{{"line":0,"character":1}},"end":{{"line":0,"character":2}}}}}}]}}"#));
    assert!(
        matches!(&events(&client, &wakes)[..], [Event::Response { id, uri, revision: 37, result: Ok(Response::Definition(locations)) }]
        if *id == definition && uri == URI && locations[0].selection.start.character == 1)
    );

    server.send(&format!(r#"{{"jsonrpc":"2.0","id":{hover},"result":{{"contents":[{{"language":"rust","value":"fn x()"}},"**文档**"]}}}}"#));
    assert!(
        matches!(&events(&client, &wakes)[..], [Event::Response { id, result: Ok(Response::Hover(Some(contents))), .. }]
        if *id == hover && contents.contents.len() == 2)
    );

    client.cancel(refs);
    assert_eq!(
        params(&server.receive("$/cancelRequest"))
            .field("id")
            .unwrap()
            .number(),
        Some(refs)
    );
    server.send(&format!(r#"{{"jsonrpc":"2.0","id":{refs},"result":[]}}"#));

    let completion = request(
        &mut client,
        Request::Completion {
            position: pos,
            trigger: CompletionTrigger::Character(".".into()),
        },
        WAIT,
    );
    let message = server.receive("textDocument/completion");
    assert_eq!(
        params(&message)
            .field("context")
            .unwrap()
            .field("triggerKind")
            .unwrap()
            .number(),
        Some(2)
    );
    server.send(&format!(r#"{{"jsonrpc":"2.0","id":{completion},"result":{{"isIncomplete":true,"items":[{{"label":"名称","data":{{"opaque":[0,1]}}}}]}}}}"#));
    let mut batch = events(&client, &wakes);
    assert_eq!(batch.len(), 1);
    let Event::Response {
        result: Ok(Response::Completion(Some(mut completion))),
        ..
    } = batch.pop().unwrap()
    else {
        panic!("expected completion");
    };
    assert!(completion.incomplete);
    let resolve = request(
        &mut client,
        Request::Resolve(Box::new(completion.items.pop().unwrap())),
        WAIT,
    );
    let message = server.receive("completionItem/resolve");
    assert_eq!(
        params(&message).field("data").unwrap().0,
        r#"{"opaque":[0,1]}"#
    );
    server.send(&format!(
        r#"{{"jsonrpc":"2.0","id":{resolve},"result":{{"label":"名称","detail":"详情"}}}}"#
    ));
    assert!(
        matches!(&events(&client, &wakes)[..], [Event::Response { result: Ok(Response::Resolved(item)), .. }]
        if item.detail.as_deref() == Some("详情"))
    );

    let timeout = request(&mut client, Request::Hover(pos), WAIT);
    server.receive("textDocument/hover");
    client.shared.expire(&client.send, Instant::now() + WAIT);
    assert_eq!(
        params(&server.receive("$/cancelRequest"))
            .field("id")
            .unwrap()
            .number(),
        Some(timeout)
    );
    assert!(
        matches!(&events(&client, &wakes)[..], [Event::Response { id, result: Err(RequestError::Timeout), .. }] if *id == timeout)
    );
    client.shutdown();
    server.receive("shutdown");
    server.send(r#"{"jsonrpc":"2.0","id":1,"result":null}"#);
    server.receive("exit");
    drop(server);
    assert!(matches!(
        &events(&client, &wakes)[..],
        [Event::Stopped { error: None }]
    ));
}

/// 验证同一 URI 只保留最新诊断，取走事件后可再次唤醒。
#[test]
fn diagnostics_coalesce_per_uri_and_rearm_the_wake() {
    let (client, mut server, wakes) = Fake::start();
    server.initialize("{}");
    events(&client, &wakes);
    for (uri, version) in [(URI, 1), ("file:///work/b.rs", 7), (URI, 2)] {
        server.send(&format!(r#"{{"jsonrpc":"2.0","method":"textDocument/publishDiagnostics","params":{{"uri":"{uri}","version":{version},"diagnostics":[{{"range":{{"start":{{"line":0,"character":0}},"end":{{"line":0,"character":1}}}},"severity":2,"message":"警告"}}]}}}}"#));
    }
    server.send(r#"{"jsonrpc":"2.0","method":"$/progress","params":{"token":"index","value":{"kind":"begin","title":"Indexing","percentage":40}}}"#);
    server.send(r#"{"jsonrpc":"2.0","id":9,"method":"workspace/workspaceFolders"}"#);
    server.response("9");
    let batch = events(&client, &wakes);
    assert_eq!(batch.len(), 3);
    assert!(batch.iter().any(|event| matches!(
        event,
        Event::Progress(Progress {
            value: crate::ProgressValue::Begin {
                percentage: Some(40),
                ..
            },
            ..
        })
    )));
    for (uri, version) in [(URI, 2), ("file:///work/b.rs", 7)] {
        assert!(batch.iter().any(|event| matches!(event, Event::Diagnostics(d) if d.uri == uri && d.version == Some(version) && d.items[0].message == "警告")));
    }
    assert!(wakes.try_recv().is_err());
    server.send(
        r#"{"jsonrpc":"2.0","method":"window/logMessage","params":{"type":3,"message":"done"}}"#,
    );
    assert!(matches!(
        &events(&client, &wakes)[..],
        [Event::Log(LogMessage { kind: 3, .. })]
    ));
}

/// 全文同步时，应用工作区编辑后的全文先于「已应用」的应答发出，服务器据此看到修改后的文档。
#[test]
fn an_applied_edit_reply_follows_the_pending_full_sync() {
    let (client, mut server, wakes) = Fake::start();
    server.initialize(r#"{"textDocumentSync":{"openClose":true,"change":1}}"#);
    events(&client, &wakes);
    client.did_open(URI.into(), "rust".into(), 1, Rope::from_str("a"));
    server.receive("textDocument/didOpen");
    server.send(&format!(
        r#"{{"jsonrpc":"2.0","id":3,"method":"workspace/applyEdit","params":{{"edit":{{"changes":{{"{URI}":[]}}}}}}}}"#
    ));
    let Some(Event::ApplyEdit { id, .. }) = events(&client, &wakes).into_iter().next() else {
        panic!("expected a workspace edit");
    };
    client.did_change(URI.into(), 2, DocumentChanges::Full(Rope::from_str("b")));
    client.reply_edit(id, Ok(()));
    server.receive("textDocument/didChange");
    let reply = server.response("3");
    assert_eq!(
        Value::parse(&reply).unwrap().field("result").unwrap().0,
        r#"{"applied":true}"#
    );
}

/// 验证文档通知的内容，以及全文同步合并同一文档的连续变更。
#[test]
fn document_notifications_and_debounced_full_sync() {
    let (client, mut server, wakes) = Fake::start();
    server.initialize(
        r#"{"textDocumentSync":{"openClose":true,"change":1,"save":{"includeText":true}}}"#,
    );
    assert!(
        matches!(&events(&client, &wakes)[..], [Event::Ready(caps)] if caps.encoding == PositionEncoding::Utf16)
    );
    let first = "文🙂\r\n";
    client.did_open(URI.into(), "rust".into(), 1, Rope::from_str(first));
    let open = server.receive("textDocument/didOpen");
    let doc = params(&open).field("textDocument").unwrap();
    assert_eq!(doc.field("text").unwrap().text().as_deref(), Some(first));
    assert_eq!(
        doc.field("languageId").unwrap().text().as_deref(),
        Some("rust")
    );
    client.did_change(
        URI.into(),
        2,
        DocumentChanges::Full(Rope::from_str("obsolete")),
    );
    client.did_change(URI.into(), 3, DocumentChanges::Full(Rope::from_str(first)));
    let change = server.receive("textDocument/didChange");
    let params = self::params(&change);
    assert_eq!(
        params
            .field("textDocument")
            .unwrap()
            .field("version")
            .unwrap()
            .number(),
        Some(3)
    );
    let change = params
        .field("contentChanges")
        .unwrap()
        .array()
        .unwrap()
        .next()
        .unwrap();
    assert_eq!(change.field("text").unwrap().text().as_deref(), Some(first));
    assert!(change.field("range").is_none());
    client.did_save(URI.into(), Some(Rope::from_str(first)));
    let save = server.receive("textDocument/didSave");
    assert_eq!(
        self::params(&save).field("text").unwrap().text().as_deref(),
        Some(first)
    );
    client.did_close(URI.into());
    server.receive("textDocument/didClose");
}

/// 重放线上增量改动并核对文本，随后检查全文重载通知。
#[test]
fn incremental_notifications_keep_change_order_and_allow_a_full_reload() {
    let (client, mut server, wakes) = Fake::start();
    server.initialize(r#"{"textDocumentSync":2}"#);
    events(&client, &wakes);
    let encoding = PositionEncoding::Utf16;
    let mut shadow = Rope::from_str("文🙂a\r\n末");
    let a = Position {
        line: 0,
        character: 1,
    };
    let b = Position {
        line: 0,
        character: 3,
    };
    let c = Position {
        line: 0,
        character: 4,
    };
    client.did_change(
        URI.into(),
        8,
        DocumentChanges::Incremental(vec![
            Change {
                range: Range { start: a, end: b },
                text: "先".into(),
            },
            Change {
                range: Range { start: b, end: b },
                text: "后".into(),
            },
            Change {
                range: Range { start: c, end: c },
                text: "🙂".into(),
            },
        ]),
    );
    let message = server.receive("textDocument/didChange");
    let changes = params(&message)
        .field("contentChanges")
        .unwrap()
        .array()
        .unwrap();
    let position = |value: Value<'_>| Position {
        line: value.field("line").unwrap().number().unwrap(),
        character: value.field("character").unwrap().number().unwrap(),
    };
    for change in changes {
        let range = change.field("range").unwrap();
        let range = encoding
            .char_range(
                &shadow,
                Range {
                    start: position(range.field("start").unwrap()),
                    end: position(range.field("end").unwrap()),
                },
            )
            .unwrap();
        shadow.remove(range.clone());
        shadow.insert(
            range.start,
            &change.field("text").unwrap().string().unwrap(),
        );
    }
    assert_eq!(shadow, "文先a后🙂\r\n末");
    client.did_change(
        URI.into(),
        9,
        DocumentChanges::Full(Rope::from_str("reload")),
    );
    let message = server.receive("textDocument/didChange");
    let item = params(&message)
        .field("contentChanges")
        .unwrap()
        .array()
        .unwrap()
        .next()
        .unwrap();
    assert!(item.field("range").is_none());
    assert_eq!(
        item.field("text").unwrap().text().as_deref(),
        Some("reload")
    );
}

/// 验证标准输入写满后仍能按时终止服务器，并保留有界的标准错误末尾。
#[cfg(unix)]
#[test]
fn a_stalled_process_is_killed_even_when_stdin_is_blocked() {
    let root = std::env::current_dir().unwrap();
    let (wake, wakes) = mpsc::channel();
    let client = Client::start(
        root,
        || {
            let mut command = Command::new("/bin/sh");
            command.args([
                "-c",
                r#"
            IFS=' ' read -r header length
            IFS= read -r blank
            /bin/dd bs=1 count="${length%?}" of=/dev/null 2>/dev/null
            result='{"jsonrpc":"2.0","id":0,"result":{"capabilities":{"textDocumentSync":2}}}'
            printf 'Content-Length: %s\r\n\r\n%s' "${#result}" "$result"
            /usr/bin/head -c 70000 /dev/zero >&2
            printf 'tail' >&2
            /bin/sleep 30
        "#,
            ]);
            Ok(command)
        },
        move || {
            let _ = wake.send(());
        },
    )
    .unwrap();
    assert!(matches!(&events(&client, &wakes)[..], [Event::Ready(_)]));
    client.did_open(
        URI.into(),
        "rust".into(),
        1,
        Rope::from_str(&"x".repeat(2 << 20)),
    );
    client.shutdown();
    assert!(
        matches!(&events(&client, &wakes)[..], [Event::Stopped { error: Some(error) }] if error.contains("timed out"))
    );
    let stderr = client.stderr();
    assert_eq!(stderr.len(), LOG_BYTES);
    assert!(stderr.ends_with("tail"));
}

/// 等待监控线程进入无时限阻塞等待。
#[cfg(unix)]
fn wait_until_idle(client: &Client) {
    let deadline = Instant::now() + WAIT;
    while !client.shared.watch_idle.load(Ordering::Acquire) {
        assert!(Instant::now() < deadline, "watcher did not enter idle wait");
        std::thread::sleep(Duration::from_millis(5));
    }
}

/// 验证空闲服务器不触发周期性监控唤醒，请求超时与正常关闭仍按时生效。
#[cfg(unix)]
#[test]
fn idle_server_does_not_wake_watcher_periodically() {
    let root = std::env::current_dir().unwrap();
    let (wake, wakes) = mpsc::channel();
    let mut client = Client::start(
        root,
        || {
            let mut command = Command::new("/bin/sh");
            command.args([
                "-c",
                r#"
            read_frame() {
                IFS=' ' read -r header length || return 1
                IFS= read -r blank || return 1
                body=$(/bin/dd bs=1 count="${length%?}" 2>/dev/null)
            }
            read_frame
            result='{"jsonrpc":"2.0","id":0,"result":{"capabilities":{"hoverProvider":true}}}'
            printf 'Content-Length: %s\r\n\r\n%s' "${#result}" "$result"
            while read_frame; do
                case "$body" in
                    *'"method":"shutdown"'*)
                        reply='{"jsonrpc":"2.0","id":1,"result":null}'
                        printf 'Content-Length: %s\r\n\r\n%s' "${#reply}" "$reply"
                        ;;
                    *'"method":"exit"'*)
                        exit 0
                        ;;
                esac
            done
        "#,
            ]);
            Ok(command)
        },
        move || {
            let _ = wake.send(());
        },
    )
    .unwrap();
    assert!(matches!(&events(&client, &wakes)[..], [Event::Ready(_)]));

    wait_until_idle(&client);
    let before = client.shared.watch_wakeups.load(Ordering::Relaxed);
    std::thread::sleep(Duration::from_millis(300));
    assert_eq!(client.shared.watch_wakeups.load(Ordering::Relaxed), before);
    assert!(client.shared.watch_idle.load(Ordering::Acquire));

    let pos = Position {
        line: 0,
        character: 0,
    };
    let timed_out = client
        .request(
            URI.into(),
            1,
            Request::Hover(pos),
            Duration::from_millis(80),
        )
        .unwrap();
    assert!(matches!(
        &events(&client, &wakes)[..],
        [Event::Response {
            id,
            result: Err(RequestError::Timeout),
            ..
        }] if *id == timed_out
    ));

    wait_until_idle(&client);
    let after_timeout = client.shared.watch_wakeups.load(Ordering::Relaxed);
    std::thread::sleep(Duration::from_millis(250));
    assert_eq!(
        client.shared.watch_wakeups.load(Ordering::Relaxed),
        after_timeout
    );

    client.shutdown();
    assert!(matches!(
        &events(&client, &wakes)[..],
        [Event::Stopped { error: None }]
    ));
}

/// 验证空闲服务器异常退出时立即报告停止并保留标准错误输出。
#[cfg(unix)]
#[test]
fn crashing_server_reports_exit_status_and_stderr() {
    let root = std::env::current_dir().unwrap();
    let (wake, wakes) = mpsc::channel();
    let client = Client::start(
        root,
        || {
            let mut command = Command::new("/bin/sh");
            command.args([
                "-c",
                r#"
            IFS=' ' read -r header length
            IFS= read -r blank
            /bin/dd bs=1 count="${length%?}" of=/dev/null 2>/dev/null
            result='{"jsonrpc":"2.0","id":0,"result":{"capabilities":{"hoverProvider":true}}}'
            printf 'Content-Length: %s\r\n\r\n%s' "${#result}" "$result"
            IFS=' ' read -r header length
            IFS= read -r blank
            /bin/dd bs=1 count="${length%?}" of=/dev/null 2>/dev/null
            printf 'crash-detail' >&2
            exit 7
        "#,
            ]);
            Ok(command)
        },
        move || {
            let _ = wake.send(());
        },
    )
    .unwrap();
    let mut ready = false;
    let mut stopped = None;
    while stopped.is_none() {
        for event in events(&client, &wakes) {
            match event {
                Event::Ready(_) => ready = true,
                Event::Stopped { error } => stopped = Some(error),
                _ => {}
            }
        }
    }
    assert!(ready);
    assert!(stopped.flatten().is_some());
    assert_eq!(client.stderr(), "crash-detail");
}
