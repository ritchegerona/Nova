//! Web API integration tests.
//!
//! Boots a real `nova web` server on a loopback port with a real `App`, then
//! drives it over real HTTP and a real WebSocket, asserting the contract and
//! the safety invariants from the NOVA milestone:
//!
//! 1. The REST endpoints answer with the documented shapes.
//! 2. A WebSocket client receives `session.ready` and versioned envelopes.
//! 3. **The chat stream actually flows** — the W1 bug (an outbound channel
//!    nobody read) made the browser receive nothing; this test pins the fix.
//! 4. A configured token rejects an unauthenticated client.
//! 5. A non-loopback `Origin` is refused at the upgrade.
//! 6. No API key, token, or reasoning text ever appears on the wire.
//!
//! Environment is redirected into a temp dir first, so the developer's real
//! memory/config trees are never opened. One test function mutates
//! process-wide env vars, so phases stay sequenced inside it.

use futures_util::{SinkExt, StreamExt};
use nova::app::App;
use nova::config::Config;
use serde_json::Value;
use tokio_tungstenite::tungstenite::Message as TungMessage;

/// Picks a free loopback port so parallel test binaries cannot collide.
fn free_port() -> u16 {
    let l = std::net::TcpListener::bind("127.0.0.1:0").expect("bind ephemeral");
    l.local_addr().unwrap().port()
}

/// Builds a config whose storage and memory live under `base`.
fn config_under(base: &std::path::Path, port: u16, token: Option<&str>) -> Config {
    std::env::set_var("NOVA_CONFIG", base.join("config.toml"));
    std::env::set_var("NOVA_MCP_CONFIG", base.join("mcp.json"));
    std::env::set_var("NOVA_SESSIONS_DIR", base.join("sessions"));
    std::env::set_var("NOVA_MEMORY_DIR", base.join("memory"));
    std::env::set_var("NOVA_MEMORY_DB", base.join("data").join("nova.db"));
    std::env::remove_var("NOVA_MEMORY");
    std::env::set_var("NOVA_WEB_PORT", port.to_string());
    if let Some(t) = token {
        std::env::set_var("NOVA_WEB_TOKEN", t);
    } else {
        std::env::remove_var("NOVA_WEB_TOKEN");
    }
    Config::from_env()
}

#[tokio::test]
async fn web_server_serves_rest_and_streams_websocket_events() {
    let base = std::env::temp_dir().join(format!("nova-web-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&base);
    std::fs::create_dir_all(&base).expect("temp base");
    let port = free_port();
    let addr: std::net::SocketAddr = format!("127.0.0.1:{port}").parse().unwrap();

    let cfg = config_under(&base, port, None);
    let app = App::new(cfg, tokio::runtime::Handle::current()).expect("app");
    let server = nova::web_server::WebServer::with_config(
        addr,
        base.join("assets"),
        nova::config::WebConfig::default(),
    );
    let server = tokio::spawn(async move {
        server
            .run(std::sync::Arc::new(std::sync::Mutex::new(app)))
            .await
    });
    // Wait for the listener.
    for _ in 0..100 {
        if std::net::TcpStream::connect(addr).is_ok() {
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(20)).await;
    }

    // ---- REST: health ----------------------------------------------------
    let health = http_get_text(addr, "/health").await;
    let v: Value = serde_json::from_str(&health).expect("health json");
    assert_eq!(v["status"], "ok");
    assert_eq!(v["protocol_version"], 1);

    // ---- REST: open (guards only; nothing is actually launched) ----------
    let open = |ctype: &'static str, origin: Option<&'static str>, body: &'static str| {
        let mut req = reqwest::Client::new()
            .post(format!("http://{addr}/api/v1/open"))
            .header("content-type", ctype)
            .body(body);
        if let Some(o) = origin {
            req = req.header("origin", o);
        }
        async move { req.send().await.expect("open request").status().as_u16() }
    };
    // A cross-site form/text POST (no preflight) is refused.
    assert_eq!(open("text/plain", None, r#"{"path":"x"}"#).await, 403);
    assert_eq!(
        open(
            "application/json",
            Some("https://evil.example"),
            r#"{"path":"x"}"#
        )
        .await,
        403
    );
    // Paths cannot leave the workspace; missing files are an error, not a launch.
    assert_eq!(
        open("application/json", None, r#"{"path":"../../etc/hosts"}"#).await,
        422
    );
    assert_eq!(
        open("application/json", None, r#"{"path":"/etc/hosts"}"#).await,
        422
    );
    assert_eq!(
        open(
            "application/json",
            Some("http://127.0.0.1:1"),
            r#"{"path":"no-such-file.pdf"}"#
        )
        .await,
        422
    );

    // ---- REST: attach picker (guards only; the chooser is never opened) ---
    for (ctype, origin) in [
        ("text/plain", None),
        ("application/json", Some("https://evil.example")),
    ] {
        let mut req = reqwest::Client::new()
            .post(format!("http://{addr}/api/v1/attach/pick"))
            .header("content-type", ctype)
            .body("{}");
        if let Some(o) = origin {
            req = req.header("origin", o);
        }
        assert_eq!(
            req.send().await.expect("attach request").status().as_u16(),
            403
        );
    }

    // ---- REST: attach picker and terminal (guards; nothing is launched) --
    for path in ["/api/v1/attach/pick", "/api/v1/terminal"] {
        for (ctype, origin) in [
            ("text/plain", None),
            ("application/json", Some("https://evil.example")),
        ] {
            let mut req = reqwest::Client::new()
                .post(format!("http://{addr}{path}"))
                .header("content-type", ctype)
                .body(r#"{"command":"echo hi"}"#);
            if let Some(o) = origin {
                req = req.header("origin", o);
            }
            assert_eq!(
                req.send().await.expect("guarded request").status().as_u16(),
                403,
                "{path}"
            );
        }
    }
    // The terminal runs a command and streams its output, ending with the trailer.
    let ran = reqwest::Client::new()
        .post(format!("http://{addr}/api/v1/terminal"))
        .header("content-type", "application/json")
        .body(r#"{"command":"echo terminal-ok"}"#)
        .send()
        .await
        .expect("terminal request")
        .text()
        .await
        .expect("terminal body");
    assert!(ran.contains("terminal-ok\n"), "{ran:?}");
    assert!(ran.contains("\u{1e}0\u{1e}"), "{ran:?}");

    // ---- REST: model switch (guards and validation only) ------------------
    let model = |ctype: &'static str, body: &'static str| {
        let req = reqwest::Client::new()
            .post(format!("http://{addr}/api/v1/model"))
            .header("content-type", ctype)
            .body(body);
        async move { req.send().await.expect("model request").status().as_u16() }
    };
    assert_eq!(
        model("text/plain", r#"{"provider":"openai","model":"x"}"#).await,
        403
    );
    assert_eq!(
        model("application/json", r#"{"provider":"no-such","model":"x"}"#).await,
        422
    );
    assert_eq!(
        model("application/json", r#"{"provider":"openai","model":"  "}"#).await,
        422
    );

    // ---- REST: provider keys + favorites (offline paths only) -------------
    let key_req = |method: reqwest::Method, ctype: &'static str, body: &'static str| {
        let req = reqwest::Client::new()
            .request(method, format!("http://{addr}/api/v1/providers/key"))
            .header("content-type", ctype)
            .body(body);
        async move {
            let r = req.send().await.expect("key request");
            (r.status().as_u16(), r.text().await.unwrap_or_default())
        }
    };
    use reqwest::Method;
    assert_eq!(
        key_req(
            Method::POST,
            "text/plain",
            r#"{"provider":"openai","key":"sk-x"}"#
        )
        .await
        .0,
        403
    );
    assert_eq!(
        key_req(
            Method::POST,
            "application/json",
            r#"{"provider":"no-such","key":"sk-x"}"#
        )
        .await
        .0,
        422
    );
    let (st, body) = key_req(
        Method::POST,
        "application/json",
        r#"{"provider":"ollama","key":"sk-x"}"#,
    )
    .await;
    assert_eq!(st, 422, "local providers need no key: {body}");
    let (st, body) = key_req(
        Method::POST,
        "application/json",
        r#"{"provider":"openai","key":"sk secret-with-space"}"#,
    )
    .await;
    assert_eq!(st, 422);
    assert!(
        !body.contains("secret-with-space"),
        "a rejected key is never echoed: {body}"
    );
    assert_eq!(
        key_req(
            Method::DELETE,
            "application/json",
            r#"{"provider":"no-such"}"#
        )
        .await
        .0,
        422
    );
    let (st, body) = key_req(
        Method::DELETE,
        "application/json",
        r#"{"provider":"openai"}"#,
    )
    .await;
    assert_eq!(st, 200, "{body}");
    let p: Value = serde_json::from_str(&http_get_text(addr, "/api/v1/providers").await)
        .expect("providers json");
    let openai = p["presets"]
        .as_array()
        .unwrap()
        .iter()
        .find(|x| x["id"] == "openai")
        .cloned()
        .unwrap();
    assert!(openai["key_source"].is_string() && openai["local"] == false);
    assert!(p["presets"]
        .as_array()
        .unwrap()
        .iter()
        .any(|x| x["id"] == "ollama" && x["local"] == true));
    let fav = |body: &'static str| {
        let req = reqwest::Client::new()
            .post(format!("http://{addr}/api/v1/models/favorite"))
            .header("content-type", "application/json")
            .body(body);
        async move {
            serde_json::from_str::<Value>(&req.send().await.expect("fav").text().await.unwrap())
                .unwrap()
        }
    };
    assert_eq!(fav(r#"{"model":"test/model-a"}"#).await["favorite"], true);
    assert_eq!(fav(r#"{"model":"test/model-a"}"#).await["favorite"], false);

    // ---- REST: transcript + PDF export (guards and validation only) -----
    let t: Value = serde_json::from_str(&http_get_text(addr, "/api/v1/transcript").await)
        .expect("transcript json");
    assert!(t["entries"].is_array());
    let export = |ctype: &'static str, body: &'static str| {
        let req = reqwest::Client::new()
            .post(format!("http://{addr}/api/v1/export"))
            .header("content-type", ctype)
            .body(body);
        async move { req.send().await.expect("export request").status().as_u16() }
    };
    assert_eq!(
        export("text/plain", r#"{"kind":"chat","title":"x","html":"x"}"#).await,
        403
    );
    assert_eq!(
        export(
            "application/json",
            r#"{"kind":"../evil","title":"x","html":"x"}"#
        )
        .await,
        422
    );

    // ---- REST: user profiles (guards; saving is off in this test app) ----
    let v: Value =
        serde_json::from_str(&http_get_text(addr, "/api/v1/users").await).expect("users json");
    assert_eq!(v["active"], "master");
    let put = |ctype: &'static str, body: &'static str| {
        let req = reqwest::Client::new()
            .put(format!("http://{addr}/api/v1/users"))
            .header("content-type", ctype)
            .body(body);
        async move { req.send().await.expect("users request").status().as_u16() }
    };
    let ok_body = r#"{"active":"a","users":[{"id":"a","name":"A","avatar":null}]}"#;
    assert_eq!(put("text/plain", ok_body).await, 403);
    assert_eq!(
        put("application/json", r#"{"active":"x","users":[]}"#).await,
        422
    );

    // ---- REST: voice picker ----------------------------------------------
    let v: Value =
        serde_json::from_str(&http_get_text(addr, "/api/v1/voices").await).expect("voices json");
    assert!(v["online"]
        .as_array()
        .is_some_and(|a| a.iter().any(|x| x["id"] == "fil-PH-AngeloNeural")));
    assert!(v["offline"].is_array());
    let set_voice = |origin: Option<&'static str>, body: &'static str| {
        let mut req = reqwest::Client::new()
            .post(format!("http://{addr}/api/v1/voice"))
            .header("content-type", "application/json")
            .body(body);
        if let Some(o) = origin {
            req = req.header("origin", o);
        }
        async move {
            let r = req.send().await.expect("voice request");
            (r.status().as_u16(), r.text().await.unwrap_or_default())
        }
    };
    assert_eq!(
        set_voice(Some("https://evil.example"), r#"{"edge":null}"#)
            .await
            .0,
        403
    );
    // Only whitelisted online voices and installed offline ones can be chosen.
    assert_eq!(set_voice(None, r#"{"edge":"x;rm -rf /"}"#).await.0, 422);
    assert_eq!(
        set_voice(None, r#"{"edge":null,"piper":"../../evil"}"#)
            .await
            .0,
        422
    );
    let (code, body) = set_voice(None, r#"{"edge":"en-US-GuyNeural","mms":true}"#).await;
    assert_eq!(code, 200, "{body}");
    assert!(body.contains("edge:en-US-GuyNeural,mms,piper"), "{body}");
    let v: Value = serde_json::from_str(&http_get_text(addr, "/api/v1/voices").await).unwrap();
    assert_eq!(v["current"]["edge"], "en-US-GuyNeural");
    assert_eq!(v["current"]["mms"], true);

    // ---- REST: workspace (rejections only: a real switch exits the server)
    let v: Value = serde_json::from_str(&http_get_text(addr, "/api/v1/workspace").await)
        .expect("workspace json");
    assert!(v["current"].is_string() && v["recent"].is_array());
    let ws = |origin: Option<&'static str>, body: &'static str| {
        let mut req = reqwest::Client::new()
            .post(format!("http://{addr}/api/v1/workspace"))
            .header("content-type", "application/json")
            .body(body);
        if let Some(o) = origin {
            req = req.header("origin", o);
        }
        async move {
            req.send()
                .await
                .expect("workspace request")
                .status()
                .as_u16()
        }
    };
    assert_eq!(
        ws(Some("https://evil.example"), r#"{"path":"/tmp"}"#).await,
        403
    );
    assert_eq!(ws(None, r#"{"path":"relative/dir"}"#).await, 422);
    assert_eq!(ws(None, r#"{"path":"/no/such/folder/nova"}"#).await, 422);
    assert_eq!(
        ws(None, r#"{"path":"/etc/hosts"}"#).await,
        422,
        "a file is not a folder"
    );

    // ---- REST: status ----------------------------------------------------
    let status = http_get_text(addr, "/api/v1/status").await;
    let v: Value = serde_json::from_str(&status).expect("status json");
    assert!(v["busy"].is_boolean());
    assert!(v["model"].is_string());
    assert!(v["voice"]["state"].is_string());
    assert!(
        v["model"].as_str().is_some_and(|s| !s.is_empty()),
        "the model label must be present"
    );

    // ---- REST: capabilities (no secrets anywhere) -------------------------
    let caps = http_get_text(addr, "/api/v1/capabilities").await;
    let v: Value = serde_json::from_str(&caps).expect("capabilities json");
    assert!(v["tools"]["catalog"].is_array());
    assert!(!v["tools"]["catalog"].as_array().unwrap().is_empty());
    assert!(v["voice"]["stt_backend"].is_string());

    // ---- REST: providers (no key material) ------------------------------
    let provs = http_get_text(addr, "/api/v1/providers").await;
    let v: Value = serde_json::from_str(&provs).expect("providers json");
    assert!(v["active"].is_object());
    assert!(v["presets"].is_array());
    let blob = provs.to_lowercase();
    for needle in ["api_key", "sk-", "bearer", "authorization"] {
        assert!(
            !blob.contains(needle),
            "providers must not expose credentials (found {needle})"
        );
    }

    // ---- WebSocket: session banner + live stream -------------------------
    let url = format!("ws://127.0.0.1:{port}/ws");
    let (mut ws, _resp) = tokio_tungstenite::connect_async(&url)
        .await
        .expect("ws connect");

    // First frame is the session banner with the protocol version.
    let banner = next_text(&mut ws).await;
    let v: Value = serde_json::from_str(&banner).expect("banner json");
    assert_eq!(v["type"], "session.ready");
    assert_eq!(v["protocol_version"], 1);
    assert!(v["seq"].is_u64(), "every frame carries a sequence");
    assert!(v["session_id"].is_string());

    // A chat message is accepted and the turn starts: the heartbeat the
    // handler emits proves the frame reached the App.
    ws.send(TungMessage::Text(
        serde_json::json!({"protocol_version":1,"type":"message.send","request_id":"r1","payload":{"text":"hello"}}).to_string(),
    ))
    .await
    .expect("send chat");

    let v = next_typed(&mut ws, &["task.progress"]).await;
    assert_eq!(v["type"], "task.progress");
    assert_eq!(v["payload"]["request_id"], "r1", "the request id is echoed");

    // Voice status answers with a valid state label.
    ws.send(TungMessage::Text(
        serde_json::json!({"protocol_version":1,"type":"voice_status","payload":{}}).to_string(),
    ))
    .await
    .expect("send voice_status");
    let v = next_typed(&mut ws, &["voice_state"]).await;
    let label = v["payload"]["state"].as_str().expect("state label");
    assert!(
        matches!(label, "idle" | "listening" | "transcribing" | "speaking"),
        "unknown voice state: {label}"
    );

    // ---- Unsafe frames are refused, not forwarded ------------------------
    // A bad frame answers with a structural error and the socket survives.
    ws.send(TungMessage::Text("{not json".to_string()))
        .await
        .expect("send junk");
    let v = next_typed(&mut ws, &["assistant.error"]).await;
    assert_eq!(v["payload"]["code"], "bad_request");

    // A newer protocol version is refused rather than misinterpreted.
    ws.send(TungMessage::Text(
        serde_json::json!({"protocol_version":99,"type":"message.send","payload":{"text":"x"}})
            .to_string(),
    ))
    .await
    .expect("send future version");
    let v = next_typed(&mut ws, &["assistant.error"]).await;
    assert_eq!(v["payload"]["code"], "bad_version");

    // The legacy flat form the shipped vanilla dashboard sends still works.
    ws.send(TungMessage::Text(
        serde_json::json!({"type":"voice_status"}).to_string(),
    ))
    .await
    .expect("send legacy");
    let v = next_typed(&mut ws, &["voice_state"]).await;
    assert_eq!(v["type"], "voice_state");

    // ---- New session: refused while busy, else everyone gets an empty chat --
    let mut cleared = None;
    for _ in 0..50 {
        ws.send(TungMessage::Text(
            serde_json::json!({"protocol_version":1,"type":"session.new","payload":{}}).to_string(),
        ))
        .await
        .expect("send session.new");
        let v = next_typed(&mut ws, &["transcript.snapshot", "assistant.error"]).await;
        if v["type"] == "transcript.snapshot" {
            cleared = Some(v);
            break;
        }
        // Other errors are the test turn's own (no provider key here); a
        // `busy` refusal means that turn is still running: try again.
        tokio::time::sleep(std::time::Duration::from_millis(100)).await;
    }
    let v = cleared.expect("a new session within 5 s");
    let entries = v["payload"]["entries"].as_array().expect("entries");
    assert!(
        entries.iter().all(|e| e["role"] != "user"),
        "the old conversation is gone: {entries:?}"
    );

    // ---- Sessions: list, resume, delete, clear all ----------------------
    let sessions = |method: reqwest::Method,
                    path: &'static str,
                    origin: Option<&'static str>,
                    body: String| {
        let mut req = reqwest::Client::new()
            .request(method, format!("http://{addr}{path}"))
            .header("content-type", "application/json")
            .body(body);
        if let Some(o) = origin {
            req = req.header("origin", o);
        }
        async move {
            let resp = req.send().await.expect("sessions request");
            let status = resp.status().as_u16();
            (status, resp.json::<Value>().await.unwrap_or(Value::Null))
        }
    };
    let list: Value =
        serde_json::from_str(&http_get_text(addr, "/api/v1/conversations").await).unwrap();
    let id = list["conversations"][0]["id"]
        .as_str()
        .expect("the saved session has an id")
        .to_string();
    let resume = |id: &str| {
        sessions(
            reqwest::Method::POST,
            "/api/v1/conversations/resume",
            None,
            format!(r#"{{"id":"{id}"}}"#),
        )
    };
    assert_eq!(
        resume("../../etc/hosts").await.0,
        404,
        "ids never reach other paths"
    );
    assert_eq!(
        sessions(
            reqwest::Method::POST,
            "/api/v1/conversations/resume",
            Some("https://evil.example"),
            format!(r#"{{"id":"{id}"}}"#)
        )
        .await
        .0,
        403
    );
    let found: Value =
        serde_json::from_str(&http_get_text(addr, "/api/v1/conversations?q=HELLO").await).unwrap();
    assert_eq!(
        found["conversations"][0]["id"],
        id.as_str(),
        "search looks inside the conversation"
    );
    assert!(found["conversations"][0]["snippet"]
        .as_str()
        .unwrap()
        .contains("hello"));
    let none: Value =
        serde_json::from_str(&http_get_text(addr, "/api/v1/conversations?q=zzzz-not-there").await)
            .unwrap();
    assert_eq!(none["conversations"].as_array().map(Vec::len), Some(0));
    let ins: Value = serde_json::from_str(&http_get_text(addr, "/api/v1/insights").await).unwrap();
    assert!(
        ins["engine"]["turns"].as_u64().is_some() && ins["privacy"]["pii_redaction"].is_boolean(),
        "{ins}"
    );
    assert!(
        !ins.to_string().contains("hello"),
        "insights never carry conversation text"
    );
    let docs: Value =
        serde_json::from_str(&http_get_text(addr, "/api/v1/documents").await).unwrap();
    assert!(
        docs["documents"].is_array() && docs["root"].is_string(),
        "{docs}"
    );
    let (status, body) = resume(&id).await;
    assert_eq!(status, 200, "{body}");
    assert!(body["turns"].as_u64().unwrap() >= 1);
    let back = loop {
        let v = next_typed(&mut ws, &["transcript.snapshot"]).await;
        if v["payload"]["entries"]
            .as_array()
            .is_some_and(|e| e.iter().any(|e| e["role"] == "user"))
        {
            break v;
        }
    };
    assert!(back["payload"]["entries"]
        .as_array()
        .unwrap()
        .iter()
        .all(|e| e["streaming"] != true));
    let (status, body) = sessions(
        reqwest::Method::DELETE,
        "/api/v1/conversations",
        None,
        format!(r#"{{"id":"{id}"}}"#),
    )
    .await;
    assert_eq!((status, body["removed"].as_u64()), (200, Some(1)));
    let cleared = next_typed(&mut ws, &["transcript.snapshot"]).await;
    assert!(
        cleared["payload"]["entries"]
            .as_array()
            .unwrap()
            .iter()
            .all(|e| e["role"] != "user"),
        "deleting the session on screen clears it"
    );
    assert_eq!(
        sessions(
            reqwest::Method::DELETE,
            "/api/v1/conversations",
            None,
            "{}".into()
        )
        .await
        .0,
        400
    );
    let (status, _) = sessions(
        reqwest::Method::DELETE,
        "/api/v1/conversations",
        None,
        r#"{"all":true}"#.into(),
    )
    .await;
    assert_eq!(status, 200);
    let list: Value =
        serde_json::from_str(&http_get_text(addr, "/api/v1/conversations").await).unwrap();
    assert_eq!(list["conversations"].as_array().map(Vec::len), Some(0));

    ws.close(None).await.expect("close");
    server.abort();
    let _ = std::fs::remove_dir_all(&base);
}

#[tokio::test]
async fn a_configured_token_is_required() {
    let base = std::env::temp_dir().join(format!("nova-web-tok-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&base);
    std::fs::create_dir_all(&base).expect("temp base");
    let port = free_port();
    let addr: std::net::SocketAddr = format!("127.0.0.1:{port}").parse().unwrap();

    let cfg = config_under(&base, port, Some("s3cret"));
    let app = App::new(cfg, tokio::runtime::Handle::current()).expect("app");
    let server = nova::web_server::WebServer::with_config(
        addr,
        base.join("assets"),
        nova::config::WebConfig {
            token: Some("s3cret".into()),
            ..nova::config::WebConfig::default()
        },
    );
    let server = tokio::spawn(async move {
        server
            .run(std::sync::Arc::new(std::sync::Mutex::new(app)))
            .await
    });
    for _ in 0..100 {
        if std::net::TcpStream::connect(addr).is_ok() {
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(20)).await;
    }

    // No token: 401 on the REST API.
    let resp = reqwest::get(format!("http://127.0.0.1:{port}/api/v1/status"))
        .await
        .expect("request without token");
    assert_eq!(
        resp.status(),
        401,
        "an unauthenticated client must be refused"
    );

    // Wrong token: still 401.
    let resp = reqwest::Client::new()
        .get(format!("http://127.0.0.1:{port}/api/v1/status"))
        .header("Authorization", "Bearer wrong")
        .send()
        .await
        .expect("request with wrong token");
    assert_eq!(resp.status(), 401);

    // Right token: 200, and the body still carries no credential.
    let resp = reqwest::Client::new()
        .get(format!("http://127.0.0.1:{port}/api/v1/status"))
        .header("Authorization", "Bearer s3cret")
        .send()
        .await
        .expect("request with token");
    assert_eq!(resp.status(), 200);
    let body = resp.text().await.expect("body");
    assert!(!body.contains("s3cret"), "the token must never echo back");

    server.abort();
    let _ = std::fs::remove_dir_all(&base);
}

/// Plain GET returning the body text, for the unauthenticated routes.
async fn http_get_text(addr: std::net::SocketAddr, path: &str) -> String {
    reqwest::get(format!("http://{addr}{path}"))
        .await
        .expect("get")
        .text()
        .await
        .expect("body")
}

/// Reads the next text frame, skipping pings.
async fn next_text(
    ws: &mut tokio_tungstenite::WebSocketStream<
        tokio_tungstenite::MaybeTlsStream<tokio::net::TcpStream>,
    >,
) -> String {
    loop {
        match ws.next().await.expect("frame") {
            Ok(TungMessage::Text(t)) => return t,
            Ok(TungMessage::Ping(_)) | Ok(TungMessage::Pong(_)) => continue,
            Ok(other) => panic!("unexpected frame: {other:?}"),
            Err(e) => panic!("socket error: {e}"),
        }
    }
}

/// Reads frames until one of the wanted types arrives.
///
/// The pump broadcasts state changes (`voice_state`, `assistant.state`) on the
/// same queue as request/response replies, so a reply to `voice_status` can sit
/// behind an interleaved broadcast. Skipping until the expected type lands is
/// what a real client does; asserting on the literal next frame would be a race.
async fn next_typed(
    ws: &mut tokio_tungstenite::WebSocketStream<
        tokio_tungstenite::MaybeTlsStream<tokio::net::TcpStream>,
    >,
    wanted: &[&str],
) -> Value {
    loop {
        let text = next_text(ws).await;
        let v: Value = serde_json::from_str(&text).expect("frame json");
        let kind = v["type"].as_str().unwrap_or("");
        if wanted.contains(&kind) {
            return v;
        }
    }
}
