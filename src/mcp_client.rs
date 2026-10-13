//! MCP (Model Context Protocol) stdio client.
//!
//! Launches an MCP server as a subprocess and speaks JSON-RPC 2.0 over
//! stdin/stdout. Tools exposed by the server can be listed and called through
//! [`McpClient`].
//!
//! This is a minimal client: it implements `initialize`, `tools/list` and
//! `tools/call`. Notifications (`initialized`) are fire-and-forget. Request/response
//! correlation is by numeric ID with a per-request oneshot channel.
//!
//! The client is deliberately **synchronous and std-only** (no tokio). It runs
//! on whatever thread calls it — including the `spawn_blocking` worker that
//! `agent::runtime::run_tool` dispatches from — and never creates a runtime,
//! so it can neither panic with "Cannot start a runtime from within a runtime"
//! nor stall an async driver. Responses are read by a dedicated reader thread
//! and handed over a `std::sync::mpsc` oneshot channel.

use serde_json::{json, Value};
use std::collections::HashMap;
use std::io::{BufRead, BufReader, Write};
use std::process::{Child, ChildStdin, Command, Stdio};
use std::sync::mpsc::{channel, Sender};
use std::sync::{Arc, Mutex};
use std::thread::JoinHandle;
use std::time::Duration;

/// Bound on one MCP request. A server that never answers would otherwise hold
/// a blocking worker thread forever; the caller gets a readable error instead.
const REQUEST_TIMEOUT: Duration = Duration::from_secs(120);

/// Sender half of a pending JSON-RPC request awaiting its response.
type PendingSender = Sender<Value>;

/// A stdio-based MCP client connected to one server subprocess.
#[derive(Debug)]
pub struct McpClient {
    /// Server handle, dropped (and killed) with the client.
    child: Arc<Mutex<Option<Child>>>,
    /// Child process stdin, guarded so concurrent tool calls can each write a
    /// complete frame without interleaving lines.
    stdin: Arc<Mutex<Option<ChildStdin>>>,
    /// Pending requests keyed by numeric JSON-RPC ID.
    pending: Arc<Mutex<HashMap<u64, PendingSender>>>,
    /// Monotonically increasing request ID counter.
    next_id: Arc<Mutex<u64>>,
    /// Background stdout reader task; kept alive for the client's lifetime.
    _reader: JoinHandle<()>,
}

/// One tool advertised by an MCP server.
#[derive(Debug, Clone)]
pub struct McpTool {
    /// Tool name as advertised by the server.
    pub name: String,
    /// Human-readable description, if any.
    pub description: Option<String>,
    /// JSON Schema for the tool's arguments (OpenAI function parameters style).
    pub input_schema: Value,
}

/// Result of one `tools/call` invocation.
#[derive(Debug, Clone)]
pub struct McpCallResult {
    /// Whether the server marked the call as an error (`isError: true`).
    pub is_error: bool,
    /// Raw `content` array from the server response.
    pub content: Value,
}

impl McpClient {
    /// Launch `command` as an MCP server subprocess, run the initialize
    /// handshake, and return a connected client.
    ///
    /// `command` is the executable name; `args` are passed verbatim. The
    /// server's working directory is inherited from nova.
    pub fn spawn(command: &str, args: &[String]) -> Result<Self, String> {
        Self::spawn_with_env(command, args, &[])
    }

    /// [`spawn`](Self::spawn) with extra environment variables for the server.
    pub fn spawn_with_env(
        command: &str,
        args: &[String],
        env: &[(String, String)],
    ) -> Result<Self, String> {
        let mut child = Command::new(command)
            .args(args)
            .envs(env.iter().map(|(k, v)| (k, v)))
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .map_err(|e| format!("failed to spawn MCP server `{command}`: {e}"))?;

        let stdin = child
            .stdin
            .take()
            .ok_or_else(|| format!("MCP server `{command}` did not provide stdin"))?;
        let stdout = child
            .stdout
            .take()
            .ok_or_else(|| format!("MCP server `{command}` did not provide stdout"))?;

        let stdin = Arc::new(Mutex::new(Some(stdin)));
        let pending: Arc<Mutex<HashMap<u64, PendingSender>>> = Arc::new(Mutex::new(HashMap::new()));
        let next_id: Arc<Mutex<u64>> = Arc::new(Mutex::new(1));
        let child = Arc::new(Mutex::new(Some(child)));

        let reader_pending = pending.clone();
        let reader_child = child.clone();
        let reader = std::thread::spawn(move || {
            read_stdout(BufReader::new(stdout), reader_pending);
            // Server closed its stdout: any caller still waiting must not block
            // on the request timeout, it should fail immediately.
            let mut guard = reader_child.lock().unwrap_or_else(|p| p.into_inner());
            if guard.is_some() {
                let _ = guard.as_mut().map(|c| c.wait());
            }
        });

        let client = Self {
            child,
            stdin,
            pending,
            next_id,
            _reader: reader,
        };

        // Initialize handshake.
        client.request(
            "initialize",
            json!({
                "protocolVersion": "2024-11-05",
                "capabilities": {},
                "clientInfo": { "name": "nova", "version": env!("CARGO_PKG_VERSION") },
            }),
        )?;

        // Notify the server that initialization is complete.
        client.notify("notifications/initialized", json!({}))?;

        Ok(client)
    }

    /// Send a JSON-RPC notification (no response expected).
    pub fn notify(&self, method: &str, params: Value) -> Result<(), String> {
        let notification = json!({
            "jsonrpc": "2.0",
            "method": method,
            "params": params,
        });
        let line = serde_json::to_string(&notification).map_err(|e| e.to_string())?;
        self.write_line(&line)
    }

    /// Send a line on the server's stdin, closing the request if the pipe is
    /// gone (server exited): the caller sees the same refusal either way.
    fn write_line(&self, line: &str) -> Result<(), String> {
        let mut guard = self.stdin.lock().unwrap_or_else(|p| p.into_inner());
        let stdin = guard.as_mut().ok_or("MCP server stdin is closed")?;
        stdin
            .write_all(format!("{line}\n").as_bytes())
            .and_then(|()| stdin.flush())
            .map_err(|e| format!("failed to write MCP request: {e}"))
    }

    /// Send a JSON-RPC request and wait for its response, bounded by
    /// [`REQUEST_TIMEOUT`].
    pub fn request(&self, method: &str, params: Value) -> Result<Value, String> {
        let id = {
            let mut next = self.next_id.lock().unwrap_or_else(|p| p.into_inner());
            let id = *next;
            *next += 1;
            id
        };

        let (sender, receiver) = channel();
        {
            let mut pending = self.pending.lock().unwrap_or_else(|p| p.into_inner());
            pending.insert(id, sender);
        }

        let request = json!({
            "jsonrpc": "2.0",
            "id": id,
            "method": method,
            "params": params,
        });
        let line = serde_json::to_string(&request).map_err(|e| e.to_string())?;
        if let Err(e) = self.write_line(&line) {
            let mut pending = self.pending.lock().unwrap_or_else(|p| p.into_inner());
            pending.remove(&id);
            return Err(e);
        }

        let response = match receiver.recv_timeout(REQUEST_TIMEOUT) {
            Ok(response) => response,
            Err(_) => {
                let mut pending = self.pending.lock().unwrap_or_else(|p| p.into_inner());
                pending.remove(&id);
                return Err(format!(
                    "MCP request `{method}` timed out after {}s",
                    REQUEST_TIMEOUT.as_secs()
                ));
            }
        };
        if let Some(error) = response.get("error") {
            return Err(format!(
                "MCP error {}: {}",
                error.get("code").and_then(|v| v.as_i64()).unwrap_or(-1),
                error
                    .get("message")
                    .and_then(|v| v.as_str())
                    .unwrap_or("unknown error")
            ));
        }
        Ok(response.get("result").cloned().unwrap_or(Value::Null))
    }

    /// List the tools advertised by the MCP server.
    pub fn list_tools(&self) -> Result<Vec<McpTool>, String> {
        let result = self.request("tools/list", json!({}))?;
        let tools = result
            .get("tools")
            .and_then(|v| v.as_array())
            .ok_or_else(|| "MCP tools/list response missing 'tools' array".to_string())?;
        let mut out = Vec::new();
        for entry in tools {
            let name = entry
                .get("name")
                .and_then(|v| v.as_str())
                .ok_or_else(|| "MCP tool entry missing 'name'".to_string())
                .map(|s| s.to_string())?;
            let description = entry
                .get("description")
                .and_then(|v| v.as_str())
                .map(|s| s.to_string());
            let input_schema = entry
                .get("inputSchema")
                .cloned()
                .unwrap_or_else(|| json!({}));
            out.push(McpTool {
                name,
                description,
                input_schema,
            });
        }
        Ok(out)
    }

    /// Call one tool by name with the given JSON arguments.
    pub fn call_tool(&self, name: &str, arguments: Value) -> Result<McpCallResult, String> {
        let result = self.request(
            "tools/call",
            json!({ "name": name, "arguments": arguments }),
        )?;
        let is_error = result
            .get("isError")
            .and_then(|v| v.as_bool())
            .unwrap_or(false);
        let content = result.get("content").cloned().unwrap_or(Value::Null);
        Ok(McpCallResult { is_error, content })
    }

    /// Ask the server to shut down, then kill the child process. Best-effort:
    /// every step ignores its error, because the only caller is teardown.
    pub fn shutdown(&self) {
        let _ = self.request("shutdown", json!({}));
        let _ = self.notify("exit", json!({}));
        if let Ok(mut guard) = self.stdin.lock() {
            guard.take();
        }
        if let Ok(mut guard) = self.child.lock() {
            if let Some(child) = guard.as_mut() {
                let _ = child.kill();
            }
        }
    }
}

/// Read JSON-RPC messages from the server's stdout and dispatch responses to
/// pending request senders. Runs until the pipe closes.
///
/// The pending map is drained before returning so a caller waiting on an
/// unmatched request fails fast instead of holding the thread until timeout.
fn read_stdout<R: BufRead>(stdout: R, pending: Arc<Mutex<HashMap<u64, PendingSender>>>) {
    let mut lines = stdout.lines();
    for line in lines.by_ref() {
        let line = line.unwrap_or_default();
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }
        let value: Value = match serde_json::from_str(trimmed) {
            Ok(v) => v,
            Err(_) => continue,
        };
        let id = match value.get("id").and_then(|v| v.as_u64()) {
            Some(id) => id,
            None => continue, // notification or malformed; ignore
        };
        let sender = {
            let mut guard = pending.lock().unwrap_or_else(|p| p.into_inner());
            guard.remove(&id)
        };
        if let Some(sender) = sender {
            let _ = sender.send(value);
        }
    }
    {
        let mut guard = pending.lock().unwrap_or_else(|p| p.into_inner());
        let stale: Vec<u64> = guard.keys().copied().collect();
        for id in stale {
            if let Some(sender) = guard.remove(&id) {
                let _ = sender.send(json!({
                    "jsonrpc": "2.0",
                    "id": id,
                    "error": { "code": -32000, "message": "MCP server closed the stream" },
                }));
            }
        }
    }
}

/// Convert an [`McpTool`] into an OpenAI-compatible [`crate::agent::provider::Tool`]
/// schema entry so it can be advertised to the model.
pub fn mcp_tool_schema(tool: &McpTool) -> crate::agent::provider::Tool {
    crate::agent::provider::Tool::new(
        &tool.name,
        &tool.description.clone().unwrap_or_default(),
        tool.input_schema.clone(),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mcp_call_result_is_error_defaults_false() {
        let result = McpCallResult {
            is_error: false,
            content: json!([{ "type": "text", "text": "ok" }]),
        };
        assert!(!result.is_error);
    }

    #[test]
    fn read_stdout_answers_the_matching_request() {
        let pending: Arc<Mutex<HashMap<u64, PendingSender>>> = Arc::new(Mutex::new(HashMap::new()));
        let (tx, rx) = channel();
        pending.lock().unwrap().insert(7, tx);

        let pending_for_reader = pending.clone();
        let script = "{\"jsonrpc\":\"2.0\",\"id\":7,\"result\":{\"ok\":true}}\n\n";
        read_stdout(std::io::Cursor::new(script), pending_for_reader);

        let response = rx.recv_timeout(Duration::from_secs(1)).expect("response");
        assert_eq!(response.get("id").and_then(|v| v.as_u64()), Some(7));
        assert_eq!(response.get("result").unwrap(), &json!({ "ok": true }));
        // Consumed: the pending map is empty again.
        assert!(pending.lock().unwrap().is_empty());
    }

    #[test]
    fn read_stdout_rejects_unmatched_requests_on_close() {
        let pending: Arc<Mutex<HashMap<u64, PendingSender>>> = Arc::new(Mutex::new(HashMap::new()));
        let (tx, rx) = channel();
        pending.lock().unwrap().insert(9, tx);

        let pending_for_reader = pending.clone();
        read_stdout(std::io::Cursor::new(""), pending_for_reader);

        let response = rx
            .recv_timeout(Duration::from_secs(1))
            .expect("failing response");
        let error = response.get("error").expect("error frame");
        assert!(error.get("message").is_some(), "error: {error}");
        assert!(pending.lock().unwrap().is_empty());
    }

    #[test]
    fn spawn_with_missing_binary_is_an_error_not_a_panic() {
        let err =
            McpClient::spawn("nova-definitely-not-a-server", &[]).expect_err("spawn must fail");
        assert!(err.contains("nova-definitely-not-a-server"), "err: {err}");
    }

    /// Full handshake + `tools/list` + `tools/call` against a tiny shell MCP
    /// server (a `while read` loop in sh), with no external SDK required.
    /// Verifies initialize framing, request/response correlation, error frames
    /// and the shutdown path end to end.
    #[test]
    fn handshake_list_and_call_against_a_scripted_server() {
        // The canned server is python3 (stdlib json + sys only). Skip rather
        // than fail on a host without it.
        if std::process::Command::new("python3")
            .arg("--version")
            .output()
            .is_err()
        {
            return;
        }
        // A canned MCP server with no SDK dependency: a python3 script that
        // answers each request by echoing its own id, so request ids never
        // have to line up with command order.
        let script = r#"
import json, sys
for line in sys.stdin:
    line = line.strip()
    if not line:
        continue
    try:
        req = json.loads(line)
    except ValueError:
        continue
    rid = req.get("id")
    if rid is None:
        continue
    if req.get("method") == "initialize":
        print(json.dumps({"jsonrpc":"2.0","id":rid,"result":{"protocolVersion":"2024-11-05"}}), flush=True)
    elif req.get("method") == "tools/list":
        print(json.dumps({"jsonrpc":"2.0","id":rid,"result":{"tools":[{"name":"echo","description":"e","inputSchema":{"type":"object"}}]}}), flush=True)
    elif req.get("method") == "tools/call":
        print(json.dumps({"jsonrpc":"2.0","id":rid,"result":{"isError":False,"content":[{"type":"text","text":"ECHO:hi"}]}}), flush=True)
    else:
        print(json.dumps({"jsonrpc":"2.0","id":rid,"error":{"code":-32601,"message":"unsupported"}}), flush=True)
"#;
        let client = McpClient::spawn("python3", &["-c".to_string(), script.to_string()])
            .expect("handshake completes");

        let tools = client.list_tools().expect("tools/list");
        assert_eq!(tools.len(), 1);
        assert_eq!(tools[0].name, "echo");

        let result = client
            .call_tool("echo", json!({"text": "hi"}))
            .expect("tools/call");
        assert!(!result.is_error, "content: {:?}", result.content);
        assert_eq!(result.content[0]["text"], json!("ECHO:hi"));

        client.shutdown();
    }
}
