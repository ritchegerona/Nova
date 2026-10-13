//! The owner's yes or no, end to end: a real `nova web` server, a pretend AI
//! provider that asks to run a command, and a real WebSocket that answers.

use futures_util::{SinkExt, StreamExt};
use nova::{app::App, config::Config};
use serde_json::{json, Value};
use std::io::{Read, Write};
use tokio_tungstenite::tungstenite::{client::IntoClientRequest, Message};

type Socket =
    tokio_tungstenite::WebSocketStream<tokio_tungstenite::MaybeTlsStream<tokio::net::TcpStream>>;

/// Asks for one command per user message, then says "done".
fn pretend_provider(command: String) -> u16 {
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    std::thread::spawn(move || {
        for stream in listener.incoming() {
            let mut stream = stream.unwrap();
            let mut raw = Vec::new();
            let mut buf = [0u8; 65536];
            let body = loop {
                let n = stream.read(&mut buf).unwrap_or(0);
                raw.extend_from_slice(&buf[..n]);
                let text = String::from_utf8_lossy(&raw).to_string();
                if let Some((head, body)) = text.split_once("\r\n\r\n") {
                    let want = head
                        .lines()
                        .find_map(|l| {
                            l.to_ascii_lowercase()
                                .strip_prefix("content-length:")
                                .and_then(|v| v.trim().parse::<usize>().ok())
                        })
                        .unwrap_or(0);
                    if raw.len() - head.len() - 4 >= want {
                        break body.to_string();
                    }
                }
                if n == 0 {
                    break String::new();
                }
            };
            let request: Value = serde_json::from_str(&body).unwrap_or_default();
            let last = request["messages"]
                .as_array()
                .and_then(|m| m.last())
                .map(|m| m["role"].clone());
            let delta = if request["tools"].is_array() && last == Some(json!("user")) {
                json!({"tool_calls": [{"index": 0, "id": "c1", "type": "function", "function":
                    {"name": "run_command", "arguments": json!({"command": command}).to_string()}}]})
            } else {
                json!({"content": "done"})
            };
            let events = format!(
                "data: {}\n\ndata: [DONE]\n\n",
                json!({"choices": [{"index": 0, "delta": delta}]})
            );
            let _ = write!(
                stream,
                "HTTP/1.1 200 OK\r\ncontent-type: text/event-stream\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{events}",
                events.len()
            );
        }
    });
    port
}

async fn send(ws: &mut Socket, kind: &str, payload: Value) {
    let frame = json!({"protocol_version": 1, "type": kind, "payload": payload});
    ws.send(Message::Text(frame.to_string())).await.unwrap();
}

/// The payload of the next `kind` frame that `wanted` accepts.
async fn next(ws: &mut Socket, kind: &str, wanted: impl Fn(&Value) -> bool) -> Value {
    let search = async {
        loop {
            let frame = ws.next().await.expect("open socket").expect("frame");
            if let Message::Text(text) = frame {
                let mut v: Value = serde_json::from_str(&text).unwrap();
                if v["type"] == kind && wanted(&v["payload"]) {
                    return v["payload"].take();
                }
            }
        }
    };
    tokio::time::timeout(std::time::Duration::from_secs(20), search)
        .await
        .unwrap_or_else(|_| panic!("no {kind} frame"))
}

fn asked(p: &Value) -> bool {
    p["requests"].as_array().is_some_and(|r| !r.is_empty())
}

#[tokio::test(flavor = "multi_thread")]
async fn a_command_waits_for_the_owner() {
    let base = std::env::temp_dir().join(format!("nova-gate-{}", std::process::id()));
    let work = base.join("work");
    std::fs::create_dir_all(&work).unwrap();
    let made = work.join("made.txt");
    let provider = pretend_provider(format!("echo yes >> '{}'", made.display()));
    let port = {
        let free = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        free.local_addr().unwrap().port()
    };
    for (name, value) in [
        (
            "NOVA_CONFIG",
            base.join("config.toml").display().to_string(),
        ),
        (
            "NOVA_SESSIONS_DIR",
            base.join("sessions").display().to_string(),
        ),
        ("NOVA_TASKS_DIR", base.join("tasks").display().to_string()),
        ("NOVA_TOOLS_DIR", base.join("tools").display().to_string()),
        // Never start the MCP servers of whoever runs the tests.
        (
            "NOVA_MCP_CONFIG",
            base.join("mcp.json").display().to_string(),
        ),
        ("NOVA_MEMORY", "0".into()),
        ("NOVA_HERDR", "0".into()),
        ("NOVA_BASE_URL", format!("http://127.0.0.1:{provider}/v1")),
        ("NOVA_API_KEY", "x".into()),
        ("NOVA_MODEL", "pretend".into()),
    ] {
        std::env::set_var(name, value);
    }
    std::env::remove_var("NOVA_CONFIRM_EXTERNAL");
    let app = App::new(Config::from_env(), tokio::runtime::Handle::current()).expect("app");
    let server = nova::web_server::WebServer::with_config(
        ([127, 0, 0, 1], port).into(),
        base.join("assets"),
        nova::config::WebConfig::default(),
    );
    let server = tokio::spawn(async move {
        server
            .run(std::sync::Arc::new(std::sync::Mutex::new(app)))
            .await
    });
    while std::net::TcpStream::connect(("127.0.0.1", port)).is_err() {
        tokio::time::sleep(std::time::Duration::from_millis(20)).await;
    }

    // Another website, or a page with no origin of its own, cannot connect.
    let url = format!("ws://127.0.0.1:{port}/ws");
    for origin in ["https://evil.example", "null"] {
        let mut request = url.as_str().into_client_request().unwrap();
        request
            .headers_mut()
            .insert("origin", origin.parse().unwrap());
        assert!(
            tokio_tungstenite::connect_async(request).await.is_err(),
            "{origin} connected"
        );
    }

    let (mut ws, _) = tokio_tungstenite::connect_async(&url).await.unwrap();

    // No: the command does not run and the turn goes on.
    send(&mut ws, "message.send", json!({"text": "one"})).await;
    let p = next(&mut ws, "permission.pending", asked).await;
    let request = &p["requests"][0];
    assert_eq!(request["tool"], "run_command");
    assert!(request["text"].as_str().unwrap().contains("made.txt"));
    let id = request["id"].clone();
    // A tab opened now sees the same question.
    let (mut second, _) = tokio_tungstenite::connect_async(&url).await.unwrap();
    let same = next(&mut second, "permission.pending", |_| true).await;
    assert_eq!(same["requests"][0]["id"], id);
    // Neither a wrong id nor an unclear answer is a yes.
    send(
        &mut ws,
        "permission.answer",
        json!({"id": "x", "allow": true}),
    )
    .await;
    send(
        &mut ws,
        "permission.answer",
        json!({"id": id, "allow": "true"}),
    )
    .await;
    let row = next(&mut ws, "tool.completed", |_| true).await;
    assert_eq!(row["ok"], false, "{row}");
    next(&mut ws, "assistant.completed", |_| true).await;
    assert!(!made.exists());

    // Yes: it runs, once, and the prompt closes. The old id answers nothing.
    send(&mut ws, "message.send", json!({"text": "two"})).await;
    let p = next(&mut ws, "permission.pending", asked).await;
    send(
        &mut ws,
        "permission.answer",
        json!({"id": id, "allow": true}),
    )
    .await;
    tokio::time::sleep(std::time::Duration::from_millis(300)).await;
    assert!(!made.exists(), "an old answer must not count");
    send(
        &mut ws,
        "permission.answer",
        json!({"id": p["requests"][0]["id"], "allow": true}),
    )
    .await;
    next(&mut ws, "permission.pending", |p| !asked(p)).await;
    next(&mut ws, "assistant.completed", |_| true).await;
    assert_eq!(std::fs::read_to_string(&made).unwrap(), "yes\n");

    server.abort();
    let _ = std::fs::remove_dir_all(&base);
}
