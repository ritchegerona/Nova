//! MCP tool set: bridges MCP servers exposed via stdio into nova's tool
//! dispatch. Each configured server is a [`McpClient`]; the union of all
//! servers' tools is advertised to the model and routed back to the right
//! client on `tools/call`.
//!
//! Configured via `NOVA_MCP_SERVERS`: a JSON array of objects
//! `{"name": "<server-id>", "command": "<bin>", "args": ["a", "b"]}`.

use super::mcp_client::{mcp_tool_schema, McpCallResult, McpClient, McpTool};
use crate::agent::provider::Tool;
use serde_json::Value;
use std::collections::BTreeMap;
use std::sync::{Arc, Mutex};

/// One configured MCP server connection.
#[derive(Debug, Clone)]
pub struct McpServer {
    /// User-visible server id, prefixed onto tool names to avoid collisions.
    pub name: String,
    /// Connected client.
    pub client: Arc<Mutex<Option<McpClient>>>,
}

/// A set of MCP servers and the aggregated tool catalog they expose.
/// `mcp.json` beside NOVA's other settings, or `NOVA_MCP_CONFIG`.
fn config_file() -> std::path::PathBuf {
    std::env::var_os("NOVA_MCP_CONFIG")
        .map(Into::into)
        .unwrap_or_else(|| {
            dirs::config_dir()
                .unwrap_or_default()
                .join("nova")
                .join("mcp.json")
        })
}

/// Names of the servers `mcp.json` asks for.
pub fn configured_names() -> Vec<String> {
    file_configs(&config_file())
        .iter()
        .filter_map(|c| c.get("name")?.as_str().map(str::to_string))
        .collect()
}

/// The servers in a `{"mcpServers": {name: {command, args, env}}}` file, the
/// format other MCP clients use.
fn file_configs(path: &std::path::Path) -> Vec<Value> {
    let Ok(raw) = std::fs::read_to_string(path) else {
        return Vec::new();
    };
    let parsed: Value = match serde_json::from_str(&raw) {
        Ok(v) => v,
        Err(e) => {
            eprintln!("nova mcp: invalid {}: {e}", path.display());
            return Vec::new();
        }
    };
    let Some(servers) = parsed.get("mcpServers").and_then(Value::as_object) else {
        return Vec::new();
    };
    servers
        .iter()
        .filter_map(|(name, config)| {
            let mut config = config.as_object()?.clone();
            config.insert("name".into(), name.clone().into());
            Some(Value::Object(config))
        })
        .collect()
}

#[derive(Debug, Clone, Default)]
pub struct McpToolSet {
    servers: Arc<Mutex<BTreeMap<String, McpServer>>>,
    /// Aggregated (server-prefixed) tool name -> (server name, tool) cache.
    pub catalog: Arc<Mutex<BTreeMap<String, (String, McpTool)>>>,
    /// Connection threads not yet waited for.
    connecting: Arc<Mutex<Vec<std::thread::JoinHandle<()>>>>,
}

impl McpToolSet {
    /// Build from the `NOVA_MCP_SERVERS` environment variable (a JSON array of
    /// `{name, command, args, env}`), else from `mcp.json` in NOVA's config
    /// folder. Missing or malformed yields an empty set (no error, no servers).
    pub fn from_env() -> Self {
        let set = Self::default();
        let raw = match std::env::var("NOVA_MCP_SERVERS") {
            Ok(v) => v,
            Err(_) => return McpToolSet::from_configs(&file_configs(&config_file())),
        };
        let configs: Vec<Value> = match serde_json::from_str(&raw) {
            Ok(v) => v,
            Err(e) => {
                eprintln!("nova mcp: invalid NOVA_MCP_SERVERS JSON: {e}");
                return set;
            }
        };
        McpToolSet::from_configs(&configs)
    }

    /// Build from server configs. The servers connect side by side in the
    /// background so startup does not wait for them; [`wait`](Self::wait)
    /// does. A server that fails is skipped with a notice instead of taking
    /// the app down.
    pub fn from_configs(configs: &[Value]) -> Self {
        let set = Self::default();
        for config in configs {
            let name = config
                .get("name")
                .and_then(|v| v.as_str())
                .unwrap_or("mcp")
                .to_string();
            let command = match config.get("command").and_then(|v| v.as_str()) {
                Some(c) => c.to_string(),
                None => {
                    eprintln!("nova mcp: server {name} missing 'command'");
                    continue;
                }
            };
            let args: Vec<String> = config
                .get("args")
                .and_then(|v| v.as_array())
                .map(|arr| {
                    arr.iter()
                        .filter_map(|v| v.as_str().map(|s| s.to_string()))
                        .collect()
                })
                .unwrap_or_default();

            let env: Vec<(String, String)> = config
                .get("env")
                .and_then(|v| v.as_object())
                .map(|map| {
                    map.iter()
                        .filter_map(|(k, v)| Some((k.clone(), v.as_str()?.to_string())))
                        .collect()
                })
                .unwrap_or_default();

            let server = McpServer {
                name: name.clone(),
                client: Arc::new(Mutex::new(None)),
            };
            let client_clone = server.client.clone();
            let name_clone = name.clone();
            let command_clone = command.clone();
            let args_clone = args.clone();
            let catalog = Arc::clone(&set.catalog);
            // Connect on a dedicated blocking thread: the handshake is a
            // blocking, std-only exchange over the server's pipes.
            let handle = std::thread::spawn(move || {
                match McpClient::spawn_with_env(&command_clone, &args_clone, &env) {
                    Ok(client) => {
                        let tools = client.list_tools().unwrap_or_else(|e| {
                            eprintln!("nova mcp: server {name_clone} tools/list failed: {e}");
                            Vec::new()
                        });
                        // The client first: a listed tool must be callable.
                        *client_clone.lock().unwrap_or_else(|p| p.into_inner()) = Some(client);
                        let mut catalog = catalog.lock().unwrap_or_else(|p| p.into_inner());
                        for tool in tools {
                            let prefixed = format!("{name_clone}__{}", tool.name);
                            catalog.insert(prefixed, (name_clone.clone(), tool));
                        }
                    }
                    Err(e) => {
                        eprintln!("nova mcp: could not connect to server {name_clone}: {e}");
                    }
                }
            });
            set.connecting
                .lock()
                .unwrap_or_else(|p| p.into_inner())
                .push(handle);

            set.servers
                .lock()
                .unwrap_or_else(|p| p.into_inner())
                .insert(name, server);
        }
        set
    }

    /// Blocks until every server has connected or failed. The lock is held
    /// meanwhile, so a second caller waits too.
    pub fn wait(&self) {
        let mut connecting = self.connecting.lock().unwrap_or_else(|p| p.into_inner());
        for handle in connecting.drain(..) {
            let _ = handle.join();
        }
    }

    /// Re-scan all connected servers and rebuild the aggregated catalog.
    pub fn refresh_catalog(&self) {
        let mut catalog = BTreeMap::new();
        let servers = self.servers.lock().unwrap_or_else(|p| p.into_inner());
        for (server_name, server) in servers.iter() {
            let client_guard = server.client.lock().unwrap_or_else(|p| p.into_inner());
            if let Some(client) = client_guard.as_ref() {
                match client.list_tools() {
                    Ok(tools) => {
                        for tool in tools {
                            let prefixed = format!("{server_name}__{}", tool.name);
                            catalog.insert(prefixed, (server_name.clone(), tool));
                        }
                    }
                    Err(e) => {
                        eprintln!("nova mcp: server {server_name} tools/list failed: {e}");
                    }
                }
            }
        }
        drop(servers);
        *self.catalog.lock().unwrap_or_else(|p| p.into_inner()) = catalog;
    }

    /// All known MCP tools as OpenAI-compatible schema entries. Names carry the
    /// `<server>__<tool>` prefix: the schema the model calls must be exactly the
    /// name [`run`](Self::run) matches, and the prefix is what makes two servers
    /// exposing the same tool name routable.
    pub fn tool_schemas(&self) -> Vec<Tool> {
        let catalog = self.catalog.lock().unwrap_or_else(|p| p.into_inner());
        catalog
            .iter()
            .map(|(prefixed, (_, tool))| {
                let mut schema = mcp_tool_schema(tool);
                schema.function.name = prefixed.clone();
                schema
            })
            .collect()
    }

    /// Tool names known to this set.
    pub fn names(&self) -> Vec<String> {
        self.catalog
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .keys()
            .cloned()
            .collect()
    }

    /// Check whether this set knows a tool by name.
    pub fn contains(&self, name: &str) -> bool {
        self.catalog
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .contains_key(name)
    }

    /// Dispatch a tool call to the right MCP server. Blocking: the caller may
    /// be any thread, including a `spawn_blocking` worker inside the agent loop.
    pub fn run(&self, name: &str, args_json: &str) -> Result<McpCallResult, String> {
        let catalog = self.catalog.lock().unwrap_or_else(|p| p.into_inner());
        let (server_name, tool) = match catalog.get(name) {
            Some(entry) => entry.clone(),
            None => return Err(format!("unknown MCP tool `{name}`")),
        };
        drop(catalog);

        let servers = self.servers.lock().unwrap_or_else(|p| p.into_inner());
        let server = match servers.get(&server_name) {
            Some(s) => s.clone(),
            None => return Err(format!("MCP server `{server_name}` not found")),
        };
        drop(servers);

        // One call at a time per server: the client serializes writes on the
        // server's stdin, and a server must finish one call before the next or
        // its responses interleave.
        let client_guard = server.client.lock().unwrap_or_else(|p| p.into_inner());
        let client = match client_guard.as_ref() {
            Some(c) => c,
            None => return Err(format!("MCP server `{server_name}` not connected")),
        };

        let args: Value = serde_json::from_str(args_json).unwrap_or(Value::Null);
        client.call_tool(&tool.name, args)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    /// A canned stdio MCP server, as a python3 script with no MCP SDK: answers
    /// each request frame by echoing its own id, so request ids never have to
    /// line up with command order. Notifications (no id) are ignored.
    fn canned_server() -> String {
        r#"
import json, sys
TOOLS = [{"name": "echo", "description": "e",
          "inputSchema": {"type": "object",
                          "properties": {"text": {"type": "string"}}}}]
for line in sys.stdin:
    line = line.strip()
    if not line:
        continue
    try:
        req = json.loads(line)
    except ValueError:
        continue
    rid = req.get("id")
    if rid is None:            # notification, e.g. "initialized"
        continue
    method = req.get("method")
    if method == "initialize":
        print(json.dumps({"jsonrpc": "2.0", "id": rid, "result": {
            "protocolVersion": "2024-11-05",
            "capabilities": {"tools": {}},
            "serverInfo": {"name": "canned", "version": "1"}}}), flush=True)
    elif method == "tools/list":
        print(json.dumps({"jsonrpc": "2.0", "id": rid,
                          "result": {"tools": TOOLS}}), flush=True)
    elif method == "tools/call":
        params = req.get("params") or {}
        name = params.get("name")
        args = params.get("arguments") or {}
        if name == "echo":
            print(json.dumps({"jsonrpc": "2.0", "id": rid, "result": {
                "isError": False,
                "content": [{"type": "text",
                             "text": "ECHO:" + str(args.get("text", ""))}]}}),
                  flush=True)
        else:
            print(json.dumps({"jsonrpc": "2.0", "id": rid,
                              "error": {"code": -32601,
                                        "message": "unknown tool"}}), flush=True)
    else:
        print(json.dumps({"jsonrpc": "2.0", "id": rid,
                          "error": {"code": -32601,
                                    "message": "unsupported method"}}), flush=True)
"#
        .to_string()
    }

    /// True when the canned python3 server can actually be started: the test
    /// is skipped rather than failed on a host without it.
    fn canned_available() -> bool {
        if std::process::Command::new("python3")
            .arg("--version")
            .output()
            .is_err()
        {
            return false;
        }
        McpClient::spawn("python3", &["-c".to_string(), canned_server()]).is_ok()
    }

    /// Names are prefixed, schemas advertise the routable prefixed name, and
    /// `run` routes a prefixed call to the owning server.
    #[test]
    fn connected_server_exposes_prefixed_routable_tools() {
        if !canned_available() {
            return;
        }
        let set = McpToolSet::from_configs(&[json!({
            "name": "toolbox",
            "command": "python3",
            "args": ["-c", canned_server()],
        })]);

        set.wait();
        assert_eq!(set.names(), vec!["toolbox__echo".to_string()]);
        assert!(set.contains("toolbox__echo"));
        // The bare server tool name is NOT callable: the prefix is the name.
        assert!(!set.contains("echo"));

        // The schema name is the prefixed name the model is told to call.
        let schemas = set.tool_schemas();
        let names: Vec<String> = schemas.iter().map(|s| s.function.name.clone()).collect();
        assert_eq!(names, vec!["toolbox__echo".to_string()]);

        let result = set
            .run("toolbox__echo", r#"{"text":"hi"}"#)
            .expect("call routes to the owning server");
        assert!(!result.is_error);
        assert_eq!(result.content[0]["text"], json!("ECHO:hi"));

        let err = set.run("other__echo", "{}").expect_err("unknown");
        assert!(err.contains("unknown MCP tool"), "err: {err}");
    }

    #[test]
    fn no_servers_is_empty_not_an_error() {
        let set = McpToolSet::default();
        assert!(set.names().is_empty());
        assert!(set.tool_schemas().is_empty());
        assert!(!set.contains("anything__here"));
    }

    #[test]
    fn malformed_config_is_skipped() {
        // No 'command' -> no server, no panic.
        let set = McpToolSet::from_configs(&[json!({ "name": "broken" })]);
        assert!(set.names().is_empty(), "no 'command' -> no server");
    }

    #[test]
    #[ignore = "starts this machine's configured MCP servers"]
    fn installed_servers_connect() {
        let names = McpToolSet::from_env().names();
        println!("{} tools: {}", names.len(), names.join(", "));
        assert!(!names.is_empty());
    }

    #[test]
    fn the_config_file_lists_servers_by_name() {
        let path = std::env::temp_dir().join(format!("nova-mcp-{}.json", std::process::id()));
        std::fs::write(
            &path,
            r#"{"mcpServers":{"web":{"command":"x","env":{"A":"1"}}}}"#,
        )
        .unwrap();
        let configs = file_configs(&path);
        assert_eq!(configs[0]["name"], "web");
        assert_eq!(configs[0]["env"]["A"], "1");
        let _ = std::fs::remove_file(&path);
        assert!(file_configs(&path).is_empty());
    }
}
