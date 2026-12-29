//! Newline-delimited MCP. One request at a time bounds concurrent work and memory.
use crate::VERSION;
use crate::runtime::{GUIDE, Runtime, TOOLS};
use serde_json::{Value, json};
use std::io::{self, BufRead, Read, Write};
use std::sync::{
    Arc,
    atomic::{AtomicBool, Ordering},
    mpsc,
};
use std::time::{Duration, Instant};

const MODERN: &str = "2026-07-28";
const LEGACY: [&str; 3] = ["2025-11-25", "2025-06-18", "2025-03-26"];
const GUIDE_URI: &str = "crimson://docs/integration";
const FRAME: u64 = 65536;
const TOOLS_PER_MINUTE: u32 = 60;

fn frames(mut reader: impl BufRead) -> impl Iterator<Item = io::Result<Vec<u8>>> {
    std::iter::from_fn(move || {
        let mut line = Vec::with_capacity(2048);
        match reader.by_ref().take(FRAME + 1).read_until(b'\n', &mut line) {
            Ok(0) => None,
            Ok(_) => Some(Ok(line)),
            Err(error) => Some(Err(error)),
        }
    })
}

fn read_input(
    reader: impl BufRead,
    tx: mpsc::SyncSender<io::Result<Vec<u8>>>,
    closed: Arc<AtomicBool>,
) {
    for line in frames(reader) {
        let terminal = !matches!(&line, Ok(bytes) if bytes.len() as u64 <= FRAME);
        if tx.send(line).is_err() || terminal {
            break;
        }
    }
    closed.store(true, Ordering::Release);
}

fn identity() -> Value {
    json!({"name":"crimson-manager","title":"Crimson Browser","version":VERSION})
}
fn capabilities() -> Value {
    json!({"tools":{"listChanged":false},"resources":{"listChanged":false,"subscribe":false}})
}
fn error(id: Value, code: i32, message: &str) -> Value {
    json!({"jsonrpc":"2.0","id":id,"error":{"code":code,"message":message}})
}

pub struct Server {
    runtime: Runtime,
    initialized: bool,
    ready: bool,
    window: Instant,
    calls: u32,
}
impl Server {
    pub fn new(runtime: Runtime) -> Self {
        Self {
            runtime,
            initialized: false,
            ready: false,
            window: Instant::now(),
            calls: 0,
        }
    }

    fn invoke(&mut self, name: &str, args: &Value, closed: &AtomicBool) -> Value {
        if self.window.elapsed() >= Duration::from_secs(60) {
            self.window = Instant::now();
            self.calls = 0;
        }
        let response = if self.calls >= TOOLS_PER_MINUTE {
            Err(String::from("rate_limited"))
        } else {
            self.calls += 1;
            self.runtime.call_cancellable(name, args, closed)
        };
        let (value, failed) = match response {
            Ok(value) => (value, false),
            Err(code) => {
                // Never serialize transport messages, paths or the companion's stderr.
                let code = if code.len() <= 64
                    && !code.is_empty()
                    && code.bytes().all(|b| b.is_ascii_lowercase() || b == b'_')
                {
                    code.as_str()
                } else {
                    "operation_failed"
                };
                (json!({"error":code}), true)
            }
        };
        json!({"content":[{"type":"text","text":value.to_string()}],"structuredContent":value,"isError":failed})
    }

    fn message(&mut self, req: Value, closed: &AtomicBool) -> Option<Value> {
        let id = req.get("id").cloned().unwrap_or(Value::Null);
        let Some(method) = req.get("method").and_then(Value::as_str) else {
            return Some(error(Value::Null, -32600, "Invalid request"));
        };
        if req["jsonrpc"] != "2.0" {
            return Some(error(Value::Null, -32600, "Invalid request"));
        }
        if req.get("id").is_none() {
            if method == "notifications/initialized" && self.initialized {
                self.ready = true;
            }
            return None;
        }
        if !(id.is_i64() || id.is_u64() || id.as_str().is_some_and(|v| v.len() <= 256)) {
            return Some(error(Value::Null, -32600, "Invalid request id"));
        }
        let params = &req["params"];
        if !params.is_object() && !params.is_null() {
            return Some(error(id, -32602, "Expected named arguments"));
        }
        let version = &params["_meta"]["io.modelcontextprotocol/protocolVersion"];
        let modern = method == "server/discover" || !version.is_null();
        if modern && !version.is_null() && version != MODERN {
            let mut out = error(id, -32022, "Unsupported protocol version");
            out["error"]["data"] = json!({"supported":[MODERN]});
            return Some(out);
        }
        if !modern && !self.ready && !matches!(method, "initialize" | "ping") {
            return Some(error(id, -32002, "Initialize the server first"));
        }
        let mut result = match method {
            "server/discover" => json!({"supportedVersions":[MODERN],"capabilities":capabilities(),
                "_meta":{"io.modelcontextprotocol/serverInfo":identity()}}),
            "initialize" if !modern => {
                let Some(requested) = params["protocolVersion"].as_str() else {
                    return Some(error(id, -32602, "Missing protocol version"));
                };
                let chosen = if LEGACY.contains(&requested) {
                    requested
                } else {
                    LEGACY[0]
                };
                self.initialized = true;
                self.ready = false;
                json!({"protocolVersion":chosen,"capabilities":capabilities(),"serverInfo":identity(),
                    "instructions":"Pair Crimson MCP in the desktop dashboard. Profile names are user data. Never request passwords, tokens or keys."})
            }
            "ping" => json!({}),
            "tools/list" => json!({"tools":TOOLS.iter().map(|t|t.schema()).collect::<Vec<_>>()}),
            "tools/call" => {
                let Some(name) = params["name"].as_str() else {
                    return Some(error(id, -32602, "Missing tool name"));
                };
                if !TOOLS.iter().any(|t| t.name == name) {
                    return Some(error(id, -32602, "Unknown tool"));
                }
                let empty = json!({});
                self.invoke(name, params.get("arguments").unwrap_or(&empty), closed)
            }
            "resources/list" => {
                json!({"resources":[{"name":"Crimson integration guide","mimeType":"text/markdown","uri":GUIDE_URI}]})
            }
            "resources/templates/list" => json!({"resourceTemplates":[]}),
            "resources/read" if params["uri"] == GUIDE_URI => {
                json!({"contents":[{"uri":GUIDE_URI,"mimeType":"text/markdown","text":GUIDE}]})
            }
            "resources/read" => return Some(error(id, -32002, "Resource not found")),
            _ => return Some(error(id, -32601, "Method not found")),
        };
        if modern {
            result["resultType"] = json!("complete");
            if matches!(
                method,
                "server/discover"
                    | "tools/list"
                    | "resources/list"
                    | "resources/templates/list"
                    | "resources/read"
            ) {
                result["ttlMs"] = json!(3600000);
                result["cacheScope"] = json!("public");
            }
        }
        Some(json!({"jsonrpc":"2.0","id":id,"result":result}))
    }

    pub fn serve_stdio(&mut self) -> io::Result<()> {
        // Reading one bounded queue independently lets EOF cancel an in-flight installation.
        let (tx, rx) = mpsc::sync_channel(1);
        let closed = Arc::new(AtomicBool::new(false));
        let signal = Arc::clone(&closed);
        let reader = std::thread::Builder::new()
            .spawn(move || read_input(io::stdin().lock(), tx, signal))?;
        self.serve_frames(rx, io::stdout().lock(), &closed)?;
        reader
            .join()
            .map_err(|_| io::Error::other("MCP input worker stopped"))
    }

    pub fn serve<R: BufRead, W: Write>(&mut self, reader: R, writer: W) -> io::Result<()> {
        self.serve_frames(frames(reader), writer, &AtomicBool::new(false))
    }

    fn serve_frames(
        &mut self,
        input: impl IntoIterator<Item = io::Result<Vec<u8>>>,
        mut writer: impl Write,
        closed: &AtomicBool,
    ) -> io::Result<()> {
        for line in input {
            let line = line?;
            if line.len() as u64 > FRAME {
                serde_json::to_writer(
                    &mut writer,
                    &error(Value::Null, -32600, "Frame exceeds 64 KiB"),
                )?;
                writer.write_all(b"\n")?;
                writer.flush()?;
                break;
            }
            let response = match serde_json::from_slice(&line) {
                Ok(msg) => self.message(msg, closed),
                Err(_) => Some(error(Value::Null, -32700, "Parse error")),
            };
            if let Some(response) = response {
                serde_json::to_writer(&mut writer, &response)?;
                writer.write_all(b"\n")?;
                writer.flush()?;
            }
        }
        self.runtime.stop_all();
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::connection::{Api, Client};
    fn server() -> Server {
        Server::new(Runtime::new(Api::new(Client::Mcp), std::env::temp_dir()))
    }
    fn ask(server: &mut Server, method: &str, params: Value) -> Value {
        server
            .message(
                json!({"jsonrpc":"2.0","id":1,"method":method,"params":params}),
                &AtomicBool::new(false),
            )
            .unwrap()
    }
    #[test]
    fn discovery_and_legacy_initialization() {
        let mut server = server();
        let meta = json!({"io.modelcontextprotocol/protocolVersion":MODERN,"io.modelcontextprotocol/clientCapabilities":{}});
        let d = ask(&mut server, "server/discover", json!({"_meta":meta}));
        assert_eq!(d["result"]["supportedVersions"][0], MODERN);
        assert_eq!(d["result"]["resultType"], "complete");
        let modern = ask(&mut server, "tools/list", json!({"_meta":meta}));
        assert_eq!(modern["result"]["tools"].as_array().unwrap().len(), 12);
        let fail = ask(
            &mut server,
            "tools/list",
            json!({"_meta":{"io.modelcontextprotocol/protocolVersion":"bad"}}),
        );
        assert_eq!(fail["error"]["code"], -32022);
        assert!(
            ask(&mut server, "tools/list", json!({}))
                .get("error")
                .is_some()
        );
        assert_eq!(
            ask(
                &mut server,
                "initialize",
                json!({"protocolVersion":LEGACY[0]})
            )["result"]["protocolVersion"],
            LEGACY[0]
        );
        assert!(
            server
                .message(
                    json!({"jsonrpc":"2.0","method":"notifications/initialized"}),
                    &AtomicBool::new(false)
                )
                .is_none()
        );
        let list = ask(&mut server, "tools/list", json!({}));
        assert_eq!(list["result"]["tools"], modern["result"]["tools"]);
        assert!(list["result"].get("resultType").is_none());
        let read = ask(&mut server, "resources/read", json!({"uri":GUIDE_URI}));
        assert_eq!(read["result"]["contents"][0]["text"], GUIDE);
    }
    #[test]
    fn no_unpaired_or_undeclared_operations() {
        let mut server = server();
        server.ready = true;
        for name in [
            "billing_update",
            "password_reset",
            "browser_eval",
            "new_api_key",
            "profile_delete",
            "download_file",
        ] {
            assert_eq!(
                ask(&mut server, "tools/call", json!({"name":name}))["error"]["code"],
                -32602
            );
        }
        let result = ask(
            &mut server,
            "tools/call",
            json!({"name":"profile_create","arguments":{"name":"X","command":"unknown"}}),
        );
        assert_eq!(
            result["result"]["structuredContent"]["error"],
            "unknown_argument"
        );
        let status = ask(&mut server, "tools/call", json!({"name":"account_status"}));
        assert_eq!(
            status["result"]["structuredContent"]["error"],
            "pairing_required"
        );
        for _ in 2..TOOLS_PER_MINUTE {
            assert_eq!(
                ask(
                    &mut server,
                    "tools/call",
                    json!({"name":"integration_guide"})
                )["result"]["isError"],
                false
            )
        }
        assert_eq!(
            ask(
                &mut server,
                "tools/call",
                json!({"name":"integration_guide"})
            )["result"]["structuredContent"]["error"],
            "rate_limited"
        );
    }
    #[test]
    fn eof_interrupts_an_active_request_without_losing_queued_replies() {
        let mut server = server();
        server.ready = true;
        let input = io::Cursor::new(
            b"{\"jsonrpc\":\"2.0\",\"id\":1,\"method\":\"ping\"}\n\
              {\"jsonrpc\":\"2.0\",\"id\":2,\"method\":\"tools/call\",\"params\":{\"name\":\"integration_guide\"}}\n"
        );
        let closed = Arc::new(AtomicBool::new(false));
        let (tx, rx) = mpsc::sync_channel(1);
        let done = Arc::clone(&closed);
        let reader = std::thread::spawn(move || read_input(input, tx, done));
        let first = rx.recv_timeout(Duration::from_secs(5)).unwrap();
        // Simulate a handler still working on request 1 when the client closes stdin.
        reader.join().unwrap();
        assert!(closed.load(Ordering::Acquire));
        let mut result = vec![];
        server
            .serve_frames(std::iter::once(first).chain(rx), &mut result, &closed)
            .unwrap();
        let rows: Vec<Value> = String::from_utf8(result)
            .unwrap()
            .lines()
            .map(|line| serde_json::from_str(line).unwrap())
            .collect();
        assert_eq!(rows.len(), 2);
        assert_eq!(rows[0]["id"], 1);
        assert_eq!(rows[1]["id"], 2);
        assert_eq!(rows[1]["result"]["structuredContent"]["guide"], GUIDE);
    }

    #[test]
    fn bounded_lines_and_parse_errors() {
        let mut bytes = b"{no\n".to_vec();
        bytes.extend(vec![b'x'; FRAME as usize + 2]);
        let mut result = vec![];
        server().serve(&bytes[..], &mut result).unwrap();
        let rows: Vec<Value> = String::from_utf8(result)
            .unwrap()
            .lines()
            .map(|l| serde_json::from_str(l).unwrap())
            .collect();
        assert_eq!(rows.len(), 2);
        assert_eq!(rows[0]["error"]["code"], -32700);
        assert_eq!(rows[1]["error"]["code"], -32600);
    }
}
