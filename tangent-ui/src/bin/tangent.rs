//! `tangent mcp`: a stdio MCP server for agents that don't speak CDP.
//!
//! The shim holds no authority. It connects to the agent endpoint as an
//! ordinary client, so the user pairs the app that started it (Claude Code,
//! an IDE), never the shim itself, and every command it sends is classified
//! and scrubbed like any other client's.
//!
//!   claude mcp add tangent -- tangent mcp --socket <user-data>/Tangent/agent/endpoint.sock

use std::collections::{HashMap, VecDeque};
use std::io::{BufRead, Read, Write};
use std::os::unix::net::UnixStream;
use std::path::{Path, PathBuf};
use std::sync::mpsc::{self, Sender};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use serde_json::{Value, json};
use tangent_ui::agent::server::socket_target;
use tangent_ui::agent::wire::{Decoder, encode};

/// Pairing is answered by a person, so the first command waits long.
const COMMAND_TIMEOUT: Duration = Duration::from_secs(300);
const NETWORK_LOG: usize = 200;
const MCP_PROTOCOL: &str = "2025-06-18";

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    match args.first().map(String::as_str) {
        Some("mcp") => {
            let socket = flag(&args, "--socket")
                .or_else(|| std::env::var("TANGENT_AGENT_SOCKET").ok())
                .map(PathBuf::from);
            let Some(socket) = socket else {
                eprintln!(
                    "tangent mcp: pass --socket <user-data>/Tangent/agent/endpoint.sock or set TANGENT_AGENT_SOCKET"
                );
                std::process::exit(2);
            };
            serve(socket);
        }
        _ => {
            eprintln!("usage: tangent mcp --socket <path>");
            std::process::exit(2);
        }
    }
}

fn flag(args: &[String], name: &str) -> Option<String> {
    args.iter()
        .position(|a| a == name)
        .and_then(|i| args.get(i + 1).cloned())
}

// ---- CDP client ----------------------------------------------------------

struct Cdp {
    stream: UnixStream,
    next_id: u64,
    waiting: Arc<Mutex<HashMap<u64, Sender<Value>>>>,
    network: Arc<Mutex<VecDeque<String>>>,
    /// targetId → sessionId for tabs this shim attached.
    sessions: HashMap<String, String>,
    current: Option<String>,
}

impl Cdp {
    fn connect(socket: &Path) -> Result<Self, String> {
        // The published path is a link to a socket in a short private
        // directory; sun_path cannot hold most user-data paths.
        let stream = UnixStream::connect(socket_target(socket)).map_err(|e| {
            format!(
                "Tangent is not reachable at {} ({e}). Is Tangent running?",
                socket.display()
            )
        })?;
        let waiting: Arc<Mutex<HashMap<u64, Sender<Value>>>> = Arc::default();
        let network: Arc<Mutex<VecDeque<String>>> = Arc::default();
        let mut reader = stream.try_clone().map_err(|e| e.to_string())?;
        let (w, n) = (waiting.clone(), network.clone());
        std::thread::spawn(move || {
            let mut decoder = Decoder::new();
            let mut buf = vec![0u8; 64 * 1024];
            while let Ok(read) = reader.read(&mut buf) {
                if read == 0 {
                    break;
                }
                let Ok(frames) = decoder.push(&buf[..read]) else {
                    break;
                };
                for frame in frames {
                    let Ok(message) = serde_json::from_slice::<Value>(&frame) else {
                        continue;
                    };
                    if let Some(id) = message["id"].as_u64() {
                        if let Some(tx) = w.lock().unwrap().remove(&id) {
                            let _ = tx.send(message);
                        }
                    } else if message.get("id").is_none() && message.get("error").is_some() {
                        // A connection-level error (pairing declined or
                        // revoked) answers everything outstanding.
                        for (_, tx) in w.lock().unwrap().drain() {
                            let _ = tx.send(message.clone());
                        }
                    } else {
                        record_network(&n, &message);
                    }
                }
            }
            for (_, tx) in w.lock().unwrap().drain() {
                let _ = tx.send(json!({"error": {"message": "Tangent closed the connection"}}));
            }
        });
        Ok(Self {
            stream,
            next_id: 1,
            waiting,
            network,
            sessions: HashMap::new(),
            current: None,
        })
    }

    fn call(
        &mut self,
        method: &str,
        params: Value,
        session: Option<&str>,
    ) -> Result<Value, String> {
        let id = self.next_id;
        self.next_id += 1;
        let (tx, rx) = mpsc::channel();
        self.waiting.lock().unwrap().insert(id, tx);
        let mut message = json!({"id": id, "method": method, "params": params});
        if let Some(session) = session {
            message["sessionId"] = Value::String(session.to_string());
        }
        self.stream
            .write_all(&encode(&message))
            .map_err(|e| format!("Tangent closed the connection ({e})"))?;
        let reply = rx
            .recv_timeout(COMMAND_TIMEOUT)
            .map_err(|_| format!("{method} timed out"))?;
        match reply.get("error") {
            Some(error) => Err(error["message"].as_str().unwrap_or("error").to_string()),
            None => Ok(reply["result"].clone()),
        }
    }

    fn session(&mut self, tab: Option<&str>) -> Result<String, String> {
        let target = match tab.map(str::to_string).or_else(|| self.current.clone()) {
            Some(t) => t,
            None => return Err("no tab: open one with `open`, or pass `tab` from `tabs`".into()),
        };
        if let Some(session) = self.sessions.get(&target) {
            self.current = Some(target);
            return Ok(session.clone());
        }
        let result = self.call(
            "Target.attachToTarget",
            json!({"targetId": target, "flatten": true}),
            None,
        )?;
        let session = result["sessionId"]
            .as_str()
            .ok_or("attach returned no session")?
            .to_string();
        for (method, params) in [
            ("Page.enable", json!({})),
            ("Network.enable", json!({})),
            ("Runtime.enable", json!({})),
        ] {
            self.call(method, params, Some(&session))?;
        }
        self.sessions.insert(target.clone(), session.clone());
        self.current = Some(target);
        Ok(session)
    }
}

fn record_network(log: &Mutex<VecDeque<String>>, message: &Value) {
    let params = &message["params"];
    let line = match message["method"].as_str() {
        Some("Network.requestWillBeSent") => format!(
            "→ {} {} {}",
            params["requestId"].as_str().unwrap_or(""),
            params["request"]["method"].as_str().unwrap_or(""),
            params["request"]["url"].as_str().unwrap_or("")
        ),
        Some("Network.responseReceived") => format!(
            "← {} {} {}",
            params["requestId"].as_str().unwrap_or(""),
            params["response"]["status"],
            params["response"]["mimeType"].as_str().unwrap_or("")
        ),
        _ => return,
    };
    let mut log = log.lock().unwrap();
    if log.len() == NETWORK_LOG {
        log.pop_front();
    }
    log.push_back(line);
}

// ---- tools ---------------------------------------------------------------

fn tools() -> Value {
    let tab = json!({"type": "string", "description": "targetId from `tabs`; defaults to the last tab used"});
    let target = json!({
        "ref": {"type": "integer", "description": "a node ref from `tree`"},
        "x": {"type": "number"}, "y": {"type": "number"}, "tab": tab,
    });
    let tool = |name: &str, description: &str, properties: Value, required: Value| {
        json!({"name": name, "description": description,
               "inputSchema": {"type": "object", "properties": properties, "required": required}})
    };
    json!([
        tool(
            "tabs",
            "List the tabs this app may drive, in the Tangent profile it is paired with.",
            json!({}),
            json!([])
        ),
        tool(
            "open",
            "Open a tab in this app's Tangent space. It runs in the background as if visible; the user's view never moves.",
            json!({"url": {"type": "string"}}),
            json!(["url"])
        ),
        tool("close", "Close a tab.", json!({"tab": tab}), json!([])),
        tool(
            "tree",
            "The tab's accessibility tree, one node per line as `[ref] role \"name\"`.",
            json!({"tab": tab}),
            json!([])
        ),
        tool(
            "click",
            "Click a node (by ref) or a point.",
            target.clone(),
            json!([])
        ),
        tool(
            "hover",
            "Move the pointer over a node (by ref) or a point.",
            target.clone(),
            json!([])
        ),
        tool(
            "fill",
            "Replace a field's value.",
            json!({"ref": {"type": "integer"}, "text": {"type": "string"}, "tab": tab}),
            json!(["ref", "text"])
        ),
        tool(
            "type",
            "Type text into the focused element.",
            json!({"text": {"type": "string"}, "tab": tab}),
            json!(["text"])
        ),
        tool(
            "key",
            "Press a key: Enter, Tab, Escape, Backspace, Delete, ArrowUp/Down/Left/Right, Home, End, PageUp, PageDown, or one character.",
            json!({"key": {"type": "string"}, "tab": tab}),
            json!(["key"])
        ),
        tool(
            "scroll",
            "Scroll by dx, dy pixels at a point (default: the middle of the page).",
            json!({"dx": {"type": "number"}, "dy": {"type": "number"}, "x": {"type": "number"}, "y": {"type": "number"}, "tab": tab}),
            json!([])
        ),
        tool(
            "text",
            "The page's visible text.",
            json!({"tab": tab}),
            json!([])
        ),
        tool(
            "eval",
            "Evaluate a JavaScript expression in the page and return its value.",
            json!({"expression": {"type": "string"}, "tab": tab}),
            json!(["expression"])
        ),
        tool(
            "upload",
            "Set a file input's files. Files must be inside this app's Tangent upload directory.",
            json!({"ref": {"type": "integer"}, "files": {"type": "array", "items": {"type": "string"}}, "tab": tab}),
            json!(["ref", "files"])
        ),
        tool(
            "shot",
            "A PNG screenshot of the tab.",
            json!({"tab": tab}),
            json!([])
        ),
        tool(
            "network",
            "Recent requests and responses in tabs this shim attached (credentials are scrubbed by Tangent).",
            json!({}),
            json!([])
        ),
    ])
}

enum Content {
    Text(String),
    Png(String),
}

fn call_tool(cdp: &mut Cdp, name: &str, args: &Value) -> Result<Content, String> {
    let tab = args["tab"].as_str();
    let text = |s: String| Ok(Content::Text(s));
    match name {
        "tabs" => {
            let result = cdp.call("Target.getTargets", json!({}), None)?;
            let lines: Vec<String> = result["targetInfos"]
                .as_array()
                .into_iter()
                .flatten()
                .map(|t| {
                    format!(
                        "{}  {}  {}",
                        t["targetId"].as_str().unwrap_or(""),
                        t["url"].as_str().unwrap_or(""),
                        t["title"].as_str().unwrap_or("")
                    )
                })
                .collect();
            text(if lines.is_empty() {
                "no tabs".into()
            } else {
                lines.join("\n")
            })
        }
        "open" => {
            let url = args["url"].as_str().ok_or("url is required")?;
            let result = cdp.call("Target.createTarget", json!({"url": url}), None)?;
            let target = result["targetId"]
                .as_str()
                .ok_or("no targetId")?
                .to_string();
            cdp.session(Some(&target))?;
            text(format!("opened {target}"))
        }
        "close" => {
            let target = tab
                .map(str::to_string)
                .or_else(|| cdp.current.clone())
                .ok_or("no tab")?;
            cdp.call("Target.closeTarget", json!({"targetId": target}), None)?;
            cdp.sessions.remove(&target);
            if cdp.current.as_deref() == Some(target.as_str()) {
                cdp.current = None;
            }
            text(format!("closed {target}"))
        }
        "tree" => {
            let s = cdp.session(tab)?;
            let result = cdp.call("Accessibility.getFullAXTree", json!({}), Some(&s))?;
            text(render_tree(&result["nodes"]))
        }
        "click" | "hover" => {
            let s = cdp.session(tab)?;
            let (x, y) = point(cdp, &s, args)?;
            mouse(cdp, &s, "mouseMoved", x, y)?;
            if name == "click" {
                mouse(cdp, &s, "mousePressed", x, y)?;
                mouse(cdp, &s, "mouseReleased", x, y)?;
            }
            text(format!("{name} at {x:.0},{y:.0}"))
        }
        "fill" => {
            let s = cdp.session(tab)?;
            let node = args["ref"].as_i64().ok_or("ref is required")?;
            let value = args["text"].as_str().ok_or("text is required")?;
            cdp.call("DOM.focus", json!({"backendNodeId": node}), Some(&s))?;
            let object = cdp.call("DOM.resolveNode", json!({"backendNodeId": node}), Some(&s))?;
            let object_id = object["object"]["objectId"]
                .as_str()
                .ok_or("node has no object")?
                .to_string();
            cdp.call(
                "Runtime.callFunctionOn",
                json!({"objectId": object_id, "functionDeclaration":
                    "function(){ if ('value' in this) { this.value=''; } else { this.textContent=''; } this.dispatchEvent(new Event('input',{bubbles:true})); }"}),
                Some(&s),
            )?;
            cdp.call("Input.insertText", json!({"text": value}), Some(&s))?;
            text("filled".into())
        }
        "type" => {
            let s = cdp.session(tab)?;
            let value = args["text"].as_str().ok_or("text is required")?;
            cdp.call("Input.insertText", json!({"text": value}), Some(&s))?;
            text("typed".into())
        }
        "key" => {
            let s = cdp.session(tab)?;
            let key = args["key"].as_str().ok_or("key is required")?;
            let (code, vk, text_value) =
                key_info(key).ok_or_else(|| format!("unknown key {key}"))?;
            let mut down =
                json!({"type": "keyDown", "key": key, "code": code, "windowsVirtualKeyCode": vk});
            if let Some(t) = &text_value {
                down["text"] = Value::String(t.clone());
            }
            cdp.call("Input.dispatchKeyEvent", down, Some(&s))?;
            cdp.call(
                "Input.dispatchKeyEvent",
                json!({"type": "keyUp", "key": key, "code": code, "windowsVirtualKeyCode": vk}),
                Some(&s),
            )?;
            text(format!("pressed {key}"))
        }
        "scroll" => {
            let s = cdp.session(tab)?;
            let metrics = cdp.call("Page.getLayoutMetrics", json!({}), Some(&s))?;
            let x = args["x"].as_f64().unwrap_or(
                metrics["cssVisualViewport"]["clientWidth"]
                    .as_f64()
                    .unwrap_or(800.0)
                    / 2.0,
            );
            let y = args["y"].as_f64().unwrap_or(
                metrics["cssVisualViewport"]["clientHeight"]
                    .as_f64()
                    .unwrap_or(600.0)
                    / 2.0,
            );
            cdp.call(
                "Input.dispatchMouseEvent",
                json!({"type": "mouseWheel", "x": x, "y": y,
                       "deltaX": args["dx"].as_f64().unwrap_or(0.0), "deltaY": args["dy"].as_f64().unwrap_or(0.0)}),
                Some(&s),
            )?;
            text("scrolled".into())
        }
        "text" => {
            let s = cdp.session(tab)?;
            let result = cdp.call(
                "Runtime.evaluate",
                json!({"expression": "document.body ? document.body.innerText : ''", "returnByValue": true}),
                Some(&s),
            )?;
            text(result["result"]["value"].as_str().unwrap_or("").to_string())
        }
        "eval" => {
            let s = cdp.session(tab)?;
            let expression = args["expression"]
                .as_str()
                .ok_or("expression is required")?;
            let result = cdp.call(
                "Runtime.evaluate",
                json!({"expression": expression, "returnByValue": true, "awaitPromise": true}),
                Some(&s),
            )?;
            if let Some(details) = result.get("exceptionDetails") {
                return Err(details["exception"]["description"]
                    .as_str()
                    .unwrap_or("exception")
                    .to_string());
            }
            text(serde_json::to_string_pretty(&result["result"]["value"]).unwrap_or_default())
        }
        "upload" => {
            let s = cdp.session(tab)?;
            let node = args["ref"].as_i64().ok_or("ref is required")?;
            cdp.call(
                "DOM.setFileInputFiles",
                json!({"backendNodeId": node, "files": args["files"]}),
                Some(&s),
            )?;
            text("files set".into())
        }
        "shot" => {
            let s = cdp.session(tab)?;
            let result = cdp.call("Page.captureScreenshot", json!({"format": "png"}), Some(&s))?;
            Ok(Content::Png(
                result["data"].as_str().ok_or("no image")?.to_string(),
            ))
        }
        "network" => {
            let log = cdp.network.lock().unwrap();
            text(if log.is_empty() {
                "no traffic yet".into()
            } else {
                log.iter().cloned().collect::<Vec<_>>().join("\n")
            })
        }
        other => Err(format!("unknown tool {other}")),
    }
}

fn point(cdp: &mut Cdp, session: &str, args: &Value) -> Result<(f64, f64), String> {
    if let (Some(x), Some(y)) = (args["x"].as_f64(), args["y"].as_f64()) {
        return Ok((x, y));
    }
    let node = args["ref"].as_i64().ok_or("pass ref, or x and y")?;
    cdp.call(
        "DOM.scrollIntoViewIfNeeded",
        json!({"backendNodeId": node}),
        Some(session),
    )?;
    let model = cdp.call(
        "DOM.getBoxModel",
        json!({"backendNodeId": node}),
        Some(session),
    )?;
    let quad: Vec<f64> = model["model"]["content"]
        .as_array()
        .ok_or("node has no box")?
        .iter()
        .filter_map(Value::as_f64)
        .collect();
    if quad.len() != 8 {
        return Err("node has no box".into());
    }
    Ok((
        (quad[0] + quad[2] + quad[4] + quad[6]) / 4.0,
        (quad[1] + quad[3] + quad[5] + quad[7]) / 4.0,
    ))
}

fn mouse(cdp: &mut Cdp, session: &str, kind: &str, x: f64, y: f64) -> Result<(), String> {
    cdp.call(
        "Input.dispatchMouseEvent",
        json!({"type": kind, "x": x, "y": y, "button": "left", "clickCount": 1}),
        Some(session),
    )
    .map(|_| ())
}

fn key_info(key: &str) -> Option<(String, i64, Option<String>)> {
    let named = |code: &str, vk: i64, text: Option<&str>| {
        Some((code.to_string(), vk, text.map(str::to_string)))
    };
    match key {
        "Enter" => named("Enter", 13, Some("\r")),
        "Tab" => named("Tab", 9, None),
        "Escape" => named("Escape", 27, None),
        "Backspace" => named("Backspace", 8, None),
        "Delete" => named("Delete", 46, None),
        "ArrowUp" => named("ArrowUp", 38, None),
        "ArrowDown" => named("ArrowDown", 40, None),
        "ArrowLeft" => named("ArrowLeft", 37, None),
        "ArrowRight" => named("ArrowRight", 39, None),
        "Home" => named("Home", 36, None),
        "End" => named("End", 35, None),
        "PageUp" => named("PageUp", 33, None),
        "PageDown" => named("PageDown", 34, None),
        _ => {
            let mut chars = key.chars();
            let c = chars.next()?;
            if chars.next().is_some() {
                return None;
            }
            let upper = c.to_ascii_uppercase();
            let code = if upper.is_ascii_alphabetic() {
                format!("Key{upper}")
            } else if c.is_ascii_digit() {
                format!("Digit{c}")
            } else {
                String::new()
            };
            Some((code, upper as i64, Some(c.to_string())))
        }
    }
}

fn render_tree(nodes: &Value) -> String {
    let mut lines = Vec::new();
    for node in nodes.as_array().into_iter().flatten() {
        if node["ignored"].as_bool() == Some(true) {
            continue;
        }
        let role = node["role"]["value"].as_str().unwrap_or("");
        let name = node["name"]["value"].as_str().unwrap_or("");
        if matches!(role, "none" | "generic" | "InlineTextBox") && name.is_empty() {
            continue;
        }
        let reference = node["backendDOMNodeId"]
            .as_i64()
            .map(|r| format!("[{r}] "))
            .unwrap_or_default();
        lines.push(format!("{reference}{role} {name:?}"));
    }
    lines.join("\n")
}

// ---- MCP over stdio -------------------------------------------------------

fn serve(socket: PathBuf) {
    let stdin = std::io::stdin();
    let mut stdout = std::io::stdout();
    let mut cdp: Option<Cdp> = None;
    for line in stdin.lock().lines() {
        let Ok(line) = line else { break };
        if line.trim().is_empty() {
            continue;
        }
        let Ok(request) = serde_json::from_str::<Value>(&line) else {
            write_line(
                &mut stdout,
                &json!({"jsonrpc": "2.0", "id": null,
                "error": {"code": -32700, "message": "parse error"}}),
            );
            continue;
        };
        let Some(id) = request.get("id").cloned() else {
            continue; // a notification
        };
        let result = match request["method"].as_str().unwrap_or("") {
            "initialize" => Ok(json!({
                "protocolVersion": MCP_PROTOCOL,
                "capabilities": {"tools": {}},
                "serverInfo": {"name": "tangent", "version": env!("CARGO_PKG_VERSION")},
            })),
            "ping" => Ok(json!({})),
            "tools/list" => Ok(json!({"tools": tools()})),
            "tools/call" => {
                let name = request["params"]["name"].as_str().unwrap_or("").to_string();
                let args = request["params"]["arguments"].clone();
                let outcome = match &mut cdp {
                    Some(c) => call_tool(c, &name, &args),
                    None => Err(String::new()),
                };
                // Reconnect once when Tangent restarted or was not yet up.
                let outcome = match outcome {
                    Err(e) if cdp.is_none() || e.contains("closed the connection") => {
                        match Cdp::connect(&socket) {
                            Ok(mut c) => {
                                let r = call_tool(&mut c, &name, &args);
                                cdp = Some(c);
                                r
                            }
                            Err(e) => Err(e),
                        }
                    }
                    other => other,
                };
                Ok(match outcome {
                    Ok(Content::Text(t)) => json!({"content": [{"type": "text", "text": t}]}),
                    Ok(Content::Png(data)) => {
                        json!({"content": [{"type": "image", "data": data, "mimeType": "image/png"}]})
                    }
                    Err(e) => json!({"content": [{"type": "text", "text": e}], "isError": true}),
                })
            }
            _ => Err(json!({"code": -32601, "message": "method not found"})),
        };
        let response = match result {
            Ok(result) => json!({"jsonrpc": "2.0", "id": id, "result": result}),
            Err(error) => json!({"jsonrpc": "2.0", "id": id, "error": error}),
        };
        write_line(&mut stdout, &response);
    }
}

fn write_line(out: &mut std::io::Stdout, value: &Value) {
    let _ = writeln!(out, "{value}");
    let _ = out.flush();
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tools_have_object_schemas_and_unique_names() {
        let tools = tools();
        let mut names = std::collections::BTreeSet::new();
        for tool in tools.as_array().unwrap() {
            assert!(names.insert(tool["name"].as_str().unwrap().to_string()));
            assert_eq!(tool["inputSchema"]["type"], "object");
        }
        assert!(names.contains("shot") && names.contains("tree") && names.contains("open"));
    }

    #[test]
    fn keys_map_to_codes() {
        assert_eq!(key_info("Enter").unwrap().1, 13);
        assert_eq!(key_info("a").unwrap().0, "KeyA");
        assert_eq!(key_info("7").unwrap().0, "Digit7");
        assert!(key_info("NotAKey").is_none());
    }

    #[test]
    fn tree_lines_carry_refs_and_skip_noise() {
        let nodes = json!([
            {"ignored": false, "role": {"value": "button"}, "name": {"value": "Sign in"}, "backendDOMNodeId": 42},
            {"ignored": true, "role": {"value": "button"}, "name": {"value": "hidden"}},
            {"ignored": false, "role": {"value": "generic"}, "name": {"value": ""}},
        ]);
        assert_eq!(render_tree(&nodes), "[42] button \"Sign in\"");
    }
}
