//! The MCP (Model Context Protocol) endpoint for developers: `POST /mcp`.
//!
//! A rider's own AI agent presents a developer key (`dev_keys.rs`) and may
//! read that rider's garage, ride history and what Marie knows, and add a
//! maintenance record or a memory. Every call is shown to the rider in "What
//! Marie did" (`actions.rs`), and every change can be undone there.
//!
//! Protocol: Streamable HTTP answered with plain JSON, never a stream. Two
//! forms are served on the one path:
//! - revision 2026-07-28, where every request stands alone and carries its
//!   version in `_meta` and in headers;
//! - the older `initialize` handshake (2025-11-25 and 2025-06-18), served
//!   without sessions.
//!
//! Never offered here: location or navigation, phone notifications, the
//! emergency contact, community posts, music, account details, or anything
//! belonging to another rider.

use std::collections::HashSet;
use std::sync::Arc;

use base64::Engine;
use serde_json::{json, Map, Value};

use crate::actions::{ActionLog, Undo};
use crate::dev_keys::{DevKeyStore, KeyOwner};
use crate::garage::{GarageStore, Kind, Record, PARTS};
use crate::memory::{FactSource, RiderMemory};
use crate::rides::RideStore;

/// The stand-alone revision.
const MODERN: &str = "2026-07-28";
/// Handshake revisions, newest first.
const LEGACY: [&str; 2] = ["2025-11-25", "2025-06-18"];
const META_VERSION: &str = "io.modelcontextprotocol/protocolVersion";
const META_CLIENT_CAPABILITIES: &str = "io.modelcontextprotocol/clientCapabilities";
const META_SERVER_INFO: &str = "io.modelcontextprotocol/serverInfo";

const PARSE_ERROR: i64 = -32700;
const INVALID_REQUEST: i64 = -32600;
const METHOD_NOT_FOUND: i64 = -32601;
const INVALID_PARAMS: i64 = -32602;
const HEADER_MISMATCH: i64 = -32020;
const UNSUPPORTED_PROTOCOL_VERSION: i64 = -32022;
/// Outside the codes the protocol defines: this server's own "slow down".
const TOO_MANY_CALLS: i64 = -32000;

const INSTRUCTIONS: &str = "Surface is a motorcycle rider's app. These tools read and add to the data of the one rider who made the key: their motorcycles and maintenance log, ride history summaries, and what the assistant Marie remembers about them. Every call is shown to the rider, and every change can be undone by them.";

/// What the endpoint works with.
#[derive(Clone)]
pub struct Stores {
    pub keys: Arc<DevKeyStore>,
    pub memory: Option<Arc<RiderMemory>>,
    pub garage: Option<Arc<GarageStore>>,
    pub rides: Arc<RideStore>,
    pub actions: Arc<ActionLog>,
    /// Exact HTTP authorities accepted by `/mcp`, lowercased (including port when configured).
    pub allowed_hosts: Arc<HashSet<String>>,
}

/// One HTTP answer.
#[derive(Debug)]
pub struct Reply {
    pub status: &'static str,
    /// Extra header lines, each ending in `\r\n`.
    pub headers: String,
    /// Empty for an answer with no body.
    pub body: String,
    /// No key, or one that isn't live: the caller counts these per address.
    pub unauthenticated: bool,
}

impl Reply {
    fn json(status: &'static str, body: Value) -> Self {
        Self { status, headers: String::new(), body: body.to_string(), unauthenticated: false }
    }

    fn error(status: &'static str, id: Value, code: i64, message: &str, data: Option<Value>) -> Self {
        let mut error = json!({"code": code, "message": message});
        if let Some(data) = data {
            error["data"] = data;
        }
        Self::json(status, json!({"jsonrpc": "2.0", "id": id, "error": error}))
    }

    fn result(id: Value, result: Value) -> Self {
        Self::json("200 OK", json!({"jsonrpc": "2.0", "id": id, "result": result}))
    }
}

/// A protocol error from a method (not a tool that ran and failed).
struct RpcError {
    code: i64,
    message: String,
}

/// Parses a comma-separated list of exact Host authorities. Each entry must
/// be a hostname or hostname:port with no scheme, path, userinfo, query, or fragment.
pub fn parse_allowed_hosts(raw: &str) -> Result<HashSet<String>, String> {
    let mut hosts = HashSet::new();
    for item in raw.split(',').map(str::trim).filter(|item| !item.is_empty()) {
        let candidate = item.to_ascii_lowercase();
        let parsed = url::Url::parse(&format!("https://{candidate}"))
            .map_err(|_| format!("invalid MCP allowed host: {item}"))?;
        if parsed.host_str().is_none()
            || !parsed.username().is_empty()
            || parsed.password().is_some()
            || parsed.path() != "/"
            || parsed.query().is_some()
            || parsed.fragment().is_some()
            || parsed.host_str().is_some_and(|host| host.contains('*'))
        {
            return Err(format!("invalid MCP allowed host: {item}"));
        }
        let authority = match (parsed.host_str(), parsed.port()) {
            (Some(host), Some(port)) => format!("{host}:{port}"),
            (Some(host), None) => host.to_owned(),
            _ => return Err(format!("invalid MCP allowed host: {item}")),
        };
        hosts.insert(authority);
    }
    if hosts.is_empty() {
        return Err("MCP_ALLOWED_HOSTS must list at least one trusted host".to_owned());
    }
    Ok(hosts)
}

fn supported_versions() -> Vec<&'static str> {
    std::iter::once(MODERN).chain(LEGACY).collect()
}

fn server_info() -> Value {
    json!({"name": "surface", "title": "Surface", "version": env!("CARGO_PKG_VERSION")})
}

/// Answers one request to the MCP path. `http_method` is the HTTP verb,
/// `headers` the raw header block, `body` the request body.
pub async fn handle(stores: &Stores, http_method: &str, headers: &str, body: &[u8]) -> Reply {
    let header = |name: &str| crate::http_guard::header(headers, name);

    // Require a single Host and allow only configured authorities. Validate
    // Origin independently to prevent DNS rebinding and browser cross-site use.
    let hosts: Vec<String> = headers.lines().filter_map(|line| {
        let (name, value) = line.split_once(':')?;
        name.trim().eq_ignore_ascii_case("Host").then(|| value.trim().to_ascii_lowercase())
    }).collect();
    let origins: Vec<String> = headers.lines().filter_map(|line| {
        let (name, value) = line.split_once(':')?;
        name.trim().eq_ignore_ascii_case("Origin").then(|| value.trim().to_owned())
    }).collect();
    let host = hosts.first().cloned();
    let host_ok = hosts.len() == 1 && host.as_ref().is_some_and(|host| stores.allowed_hosts.contains(host));
    if !host_ok || origins.len() > 1 {
        return Reply::error("403 Forbidden", Value::Null, INVALID_REQUEST, "The request host or origin is not allowed.", None);
    }
    if let Some(origin) = origins.first() {
        let parsed = url::Url::parse(origin);
        let origin_ok = parsed.ok().is_some_and(|url| {
            let authority = match (url.host_str(), url.port()) {
                (Some(host), Some(port)) => format!("{host}:{port}"),
                (Some(host), None) => host.to_owned(),
                _ => return false,
            }.to_ascii_lowercase();
            let local_http = url.scheme() == "http" && matches!(url.host_str(), Some("localhost" | "127.0.0.1" | "::1"));
            (url.scheme() == "https" || local_http)
                && url.username().is_empty() && url.password().is_none()
                && (url.path().is_empty() || url.path() == "/")
                && url.query().is_none() && url.fragment().is_none()
                && Some(&authority) == host.as_ref()
                && stores.allowed_hosts.contains(&authority)
        });
        if !origin_ok {
            return Reply::error("403 Forbidden", Value::Null, INVALID_REQUEST, "The request host or origin is not allowed.", None);
        }
    }
    if http_method != "POST" {
        let mut reply = Reply::error("405 Method Not Allowed", Value::Null, INVALID_REQUEST, "Send MCP messages with POST.", None);
        reply.headers = "Allow: POST\r\n".to_owned();
        return reply;
    }
    let presented = header("Authorization").and_then(|value| value.strip_prefix("Bearer ").map(|key| key.trim().to_owned()));
    let owner = match presented.as_deref() {
        Some(key) => stores.keys.authenticate(key).await,
        None => None,
    };
    let Some(owner) = owner else {
        let mut reply = Reply::error("401 Unauthorized", Value::Null, INVALID_REQUEST, "A Surface developer key is needed.", None);
        reply.headers = "WWW-Authenticate: Bearer realm=\"Surface MCP\"\r\n".to_owned();
        reply.unauthenticated = true;
        return reply;
    };

    let Ok(message) = serde_json::from_slice::<Value>(body) else {
        return Reply::error("400 Bad Request", Value::Null, PARSE_ERROR, "The request body is not JSON.", None);
    };
    let Some(object) = message.as_object() else {
        return Reply::error("400 Bad Request", Value::Null, INVALID_REQUEST, "Send one JSON-RPC message per request.", None);
    };
    let Some(method) = object.get("method").and_then(Value::as_str) else {
        return Reply::error("400 Bad Request", Value::Null, INVALID_REQUEST, "The message has no method.", None);
    };
    // A message without an id is a notification: accepted, nothing to answer.
    let Some(id) = object.get("id").filter(|id| !id.is_null()).cloned() else {
        return Reply { status: "202 Accepted", headers: String::new(), body: String::new(), unauthenticated: false };
    };
    let empty = Value::Null;
    let params = object.get("params").unwrap_or(&empty);
    let declared = params.get("_meta").and_then(|meta| meta.get(META_VERSION)).and_then(Value::as_str);
    let version_header = header("MCP-Protocol-Version");

    match declared {
        Some(version) if method != "initialize" => modern(stores, &owner, id, method, params, version, version_header.as_deref(), &header).await,
        // The stand-alone revision named in the header but not in the message.
        None if method != "initialize" && version_header.as_deref() == Some(MODERN) => {
            Reply::error("400 Bad Request", id, INVALID_PARAMS, &format!("The request must carry its protocol version in _meta[\"{META_VERSION}\"]."), None)
        }
        _ => legacy(stores, &owner, id, method, params, version_header.as_deref()).await,
    }
}

/// Revision 2026-07-28: no handshake, every request checked on its own.
async fn modern(stores: &Stores, owner: &KeyOwner, id: Value, method: &str, params: &Value, version: &str, version_header: Option<&str>, header: &impl Fn(&str) -> Option<String>) -> Reply {
    if version != MODERN {
        // The older revisions are reached through `initialize`.
        return Reply::error("400 Bad Request", id, UNSUPPORTED_PROTOCOL_VERSION, "Unsupported protocol version", Some(json!({"supported": supported_versions(), "requested": version})));
    }
    if version_header != Some(version) {
        return Reply::error("400 Bad Request", id, HEADER_MISMATCH, "Header mismatch: the MCP-Protocol-Version header must match the version in the request body.", None);
    }
    if header("Mcp-Method").as_deref() != Some(method) {
        return Reply::error("400 Bad Request", id, HEADER_MISMATCH, "Header mismatch: the Mcp-Method header must match the method in the request body.", None);
    }
    if !params.get("_meta").and_then(|meta| meta.get(META_CLIENT_CAPABILITIES)).is_some_and(Value::is_object) {
        return Reply::error("400 Bad Request", id, INVALID_PARAMS, &format!("The request must carry _meta[\"{META_CLIENT_CAPABILITIES}\"]."), None);
    }
    match method {
        "server/discover" => Reply::result(id, json!({
            "resultType": "complete",
            "supportedVersions": supported_versions(),
            "capabilities": {"tools": {}},
            "instructions": INSTRUCTIONS,
            // What is offered is the same for every key, but it is only told to a key holder.
            "ttlMs": 3_600_000,
            "cacheScope": "private",
            "_meta": {META_SERVER_INFO: server_info()},
        })),
        "tools/list" => Reply::result(id, json!({"resultType": "complete", "tools": tool_definitions(), "ttlMs": 3_600_000, "cacheScope": "private"})),
        "tools/call" => {
            let name = params.get("name").and_then(Value::as_str).unwrap_or("");
            if header("Mcp-Name").as_deref().map(decode_header_value).as_deref() != Some(name) {
                return Reply::error("400 Bad Request", id, HEADER_MISMATCH, "Header mismatch: the Mcp-Name header must match the tool name in the request body.", None);
            }
            match call(stores, owner, params).await {
                Ok(mut result) => {
                    result["resultType"] = json!("complete");
                    Reply::result(id, result)
                }
                Err(error) => rpc_error_reply(id, error, true),
            }
        }
        _ => Reply::error("404 Not Found", id, METHOD_NOT_FOUND, "Method not found", None),
    }
}

/// The handshake revisions, served without sessions: `initialize` is answered
/// and nothing is remembered about it.
async fn legacy(stores: &Stores, owner: &KeyOwner, id: Value, method: &str, params: &Value, version_header: Option<&str>) -> Reply {
    if method != "initialize" && version_header.is_some_and(|version| !LEGACY.contains(&version)) {
        return Reply::error("400 Bad Request", id, UNSUPPORTED_PROTOCOL_VERSION, "Unsupported protocol version", Some(json!({"supported": supported_versions(), "requested": version_header})));
    }
    match method {
        "initialize" => {
            let requested = params.get("protocolVersion").and_then(Value::as_str).unwrap_or("");
            // The client's own version when it is one of ours; otherwise our newest handshake revision.
            let version = LEGACY.iter().copied().find(|version| *version == requested).unwrap_or(LEGACY[0]);
            Reply::result(id, json!({"protocolVersion": version, "capabilities": {"tools": {}}, "serverInfo": server_info(), "instructions": INSTRUCTIONS}))
        }
        "ping" => Reply::result(id, json!({})),
        "tools/list" => Reply::result(id, json!({"tools": tool_definitions()})),
        "tools/call" => match call(stores, owner, params).await {
            Ok(result) => Reply::result(id, result),
            Err(error) => rpc_error_reply(id, error, false),
        },
        _ => Reply::error("200 OK", id, METHOD_NOT_FOUND, "Method not found", None),
    }
}

fn rpc_error_reply(id: Value, error: RpcError, modern: bool) -> Reply {
    if error.code == TOO_MANY_CALLS {
        let mut reply = Reply::error("429 Too Many Requests", id, error.code, &error.message, None);
        reply.headers = "Retry-After: 2\r\n".to_owned();
        return reply;
    }
    Reply::error(if modern { "400 Bad Request" } else { "200 OK" }, id, error.code, &error.message, None)
}

/// A header value as sent: plain, or `=?base64?…?=` when it isn't plain ASCII.
fn decode_header_value(value: &str) -> String {
    value
        .strip_prefix("=?base64?")
        .and_then(|rest| rest.strip_suffix("?="))
        .and_then(|encoded| base64::engine::general_purpose::STANDARD.decode(encoded).ok())
        .and_then(|bytes| String::from_utf8(bytes).ok())
        .unwrap_or_else(|| value.to_owned())
}

fn tool_definitions() -> Value {
    let read_only = json!({"readOnlyHint": true, "destructiveHint": false, "idempotentHint": true, "openWorldHint": false});
    let adds = json!({"readOnlyHint": false, "destructiveHint": false, "idempotentHint": false, "openWorldHint": false});
    let no_arguments = json!({"type": "object", "additionalProperties": false});
    json!([
        {
            "name": "get_garage",
            "title": "Motorcycles and maintenance",
            "description": "The rider's motorcycles, each with its odometer reading, every maintenance and repair record, and a summary of what is due. Also lists the part names a record can be filed under.",
            "inputSchema": no_arguments,
            "annotations": read_only,
        },
        {
            "name": "list_rides",
            "title": "Ride history",
            "description": "Summaries of the rider's recorded rides, newest first: when it started, how long, how far, top speed and which motorcycle. No route or location is stored.",
            "inputSchema": {"type": "object", "additionalProperties": false, "properties": {
                "limit": {"type": "integer", "minimum": 1, "maximum": 100, "description": "How many rides to return. 20 if omitted."},
            }},
            "annotations": read_only,
        },
        {
            "name": "get_memory",
            "title": "What Marie knows",
            "description": "The facts the assistant Marie remembers about the rider, each with where it came from (told by the rider, or picked up in conversation).",
            "inputSchema": no_arguments,
            "annotations": read_only,
        },
        {
            "name": "add_maintenance_record",
            "title": "Add a maintenance record",
            "description": "Adds one maintenance or repair record to a motorcycle's log. The rider sees it in \"What Marie did\" and can undo it.",
            "inputSchema": {"type": "object", "additionalProperties": false, "required": ["part", "title"], "properties": {
                "bike_id": {"type": "string", "description": "A motorcycle id from get_garage. The motorcycle in use if omitted."},
                "part": {"type": "string", "enum": PARTS, "description": "The part of the motorcycle the record is about."},
                "title": {"type": "string", "maxLength": 80, "description": "What was done, or what is wrong, e.g. \"Oil and filter change\"."},
                "kind": {"type": "string", "enum": ["maintenance", "repair"], "description": "\"maintenance\" for service carried out (the default); \"repair\" for a fault that still needs fixing."},
                "note": {"type": "string", "maxLength": 500},
                "date": {"type": "string", "description": "YYYY-MM-DD: when the work was done or the fault was noticed. Today if omitted."},
                "odometer": {"type": "integer", "minimum": 0, "description": "The odometer reading at the time, in the motorcycle's unit."},
                "due_odometer": {"type": "integer", "minimum": 0, "description": "Maintenance only: the reading at which to do it again."},
                "due_date": {"type": "string", "description": "Maintenance only: YYYY-MM-DD by which to do it again."},
            }},
            "annotations": adds,
        },
        {
            "name": "remember_fact",
            "title": "Add to what Marie knows",
            "description": "Adds one short fact about the rider to Marie's memory, e.g. \"Prefers back roads\". Marie will treat it as something the rider told her. The rider sees it in \"What Marie did\" and can undo it.",
            "inputSchema": {"type": "object", "additionalProperties": false, "required": ["fact"], "properties": {
                "fact": {"type": "string", "maxLength": 200},
            }},
            "annotations": adds,
        },
        {
            "name": "forget_fact",
            "title": "Remove from what Marie knows",
            "description": "Removes one fact from Marie's memory. Give the fact's text exactly as get_memory returns it. The rider sees it in \"What Marie did\" and can undo it.",
            "inputSchema": {"type": "object", "additionalProperties": false, "required": ["fact"], "properties": {
                "fact": {"type": "string"},
            }},
            "annotations": {"readOnlyHint": false, "destructiveHint": true, "idempotentHint": true, "openWorldHint": false},
        },
    ])
}

/// Runs `tools/call`. `Err` is a protocol error; a tool that ran and failed
/// is an `Ok` result marked `isError`.
async fn call(stores: &Stores, owner: &KeyOwner, params: &Value) -> Result<Value, RpcError> {
    let name = params.get("name").and_then(Value::as_str).unwrap_or("");
    let no_arguments = Map::new();
    let arguments = match params.get("arguments") {
        None | Some(Value::Null) => &no_arguments,
        Some(Value::Object(arguments)) => arguments,
        Some(_) => return Err(RpcError { code: INVALID_PARAMS, message: "arguments must be an object".to_owned() }),
    };
    if !tool_definitions().as_array().is_some_and(|tools| tools.iter().any(|tool| tool["name"] == name)) {
        return Err(RpcError { code: INVALID_PARAMS, message: format!("Unknown tool: {}", name.chars().take(60).collect::<String>()) });
    }
    if !stores.keys.allow_call(&owner.key_id) {
        return Err(RpcError { code: TOO_MANY_CALLS, message: "Too many tool calls with this key. Wait a few seconds and try again.".to_owned() });
    }
    let outcome = match name {
        "get_garage" => get_garage(stores, owner).await,
        "list_rides" => list_rides(stores, owner, arguments).await,
        "get_memory" => get_memory(stores, owner).await,
        "add_maintenance_record" => add_maintenance_record(stores, owner, arguments).await,
        "remember_fact" => remember_fact(stores, owner, arguments).await,
        "forget_fact" => forget_fact(stores, owner, arguments).await,
        _ => Err("That tool is not available.".to_owned()),
    };
    // The tool's name and whether it worked; never what it was given or returned.
    tracing::info!(rider = %crate::log_id(&owner.email), key = %owner.key_id, tool = name, ok = outcome.is_ok(), "mcp_tool_call");
    Ok(match outcome {
        Ok(structured) => json!({"content": [{"type": "text", "text": structured.to_string()}], "structuredContent": structured, "isError": false}),
        Err(message) => json!({"content": [{"type": "text", "text": message}], "isError": true}),
    })
}

/// "… · key “label”": how an entry in "What Marie did" names who did it.
fn via(owner: &KeyOwner, detail: &str) -> String {
    if detail.is_empty() {
        format!("Developer key “{}”", owner.label)
    } else {
        format!("{detail} · developer key “{}”", owner.label)
    }
}

async fn get_garage(stores: &Stores, owner: &KeyOwner) -> Result<Value, String> {
    let garage = stores.garage.as_deref().ok_or("The garage is turned off on this server.")?;
    let paddock = garage.get(&owner.email).await;
    let today = crate::garage::today();
    let active = paddock.active().map(|bike| bike.id.clone());
    let bikes: Vec<Value> = paddock
        .bikes
        .iter()
        .map(|bike| {
            json!({
                "id": bike.id,
                "name": bike.name(),
                "year": bike.year,
                "make": bike.make,
                "model": bike.model,
                "trim": bike.trim,
                "nickname": bike.nickname,
                "in_use": active.as_deref() == Some(bike.id.as_str()),
                "odometer": bike.log.odometer,
                "unit": bike.log.unit,
                "records": bike.log.records,
                "summary": bike.log.summary(&today),
            })
        })
        .collect();
    stores.actions.record_once(&owner.email, "mcp_get_garage", &via(owner, ""));
    Ok(json!({"motorcycles": bikes, "parts": PARTS}))
}

async fn list_rides(stores: &Stores, owner: &KeyOwner, arguments: &Map<String, Value>) -> Result<Value, String> {
    let limit = match arguments.get("limit") {
        None | Some(Value::Null) => 20,
        Some(value) => value.as_u64().filter(|limit| (1..=100).contains(limit)).ok_or("limit must be a whole number from 1 to 100")? as usize,
    };
    let rides = stores.rides.list(&owner.email).await;
    stores.actions.record_once(&owner.email, "mcp_list_rides", &via(owner, ""));
    Ok(json!({"total": rides.len(), "rides": rides.into_iter().take(limit).collect::<Vec<_>>()}))
}

async fn get_memory(stores: &Stores, owner: &KeyOwner) -> Result<Value, String> {
    let memory = stores.memory.as_deref().ok_or("Memory is turned off on this server.")?;
    let profile = memory.profile(&owner.email).await;
    stores.actions.record_once(&owner.email, "mcp_get_memory", &via(owner, ""));
    Ok(json!({"facts": profile.facts.iter().map(|fact| json!({"text": fact.text, "source": fact.source, "learned_at_unix": fact.learned_at_unix})).collect::<Vec<_>>()}))
}

fn text_argument<'a>(arguments: &'a Map<String, Value>, name: &str) -> Result<Option<&'a str>, String> {
    match arguments.get(name) {
        None | Some(Value::Null) => Ok(None),
        Some(Value::String(text)) => Ok(Some(text.as_str())),
        Some(_) => Err(format!("{name} must be text")),
    }
}

fn reading_argument(arguments: &Map<String, Value>, name: &str) -> Result<Option<u32>, String> {
    match arguments.get(name) {
        None | Some(Value::Null) => Ok(None),
        Some(value) => value.as_u64().and_then(|reading| u32::try_from(reading).ok()).map(Some).ok_or_else(|| format!("{name} must be a whole number")),
    }
}

async fn add_maintenance_record(stores: &Stores, owner: &KeyOwner, arguments: &Map<String, Value>) -> Result<Value, String> {
    let garage = stores.garage.as_deref().ok_or("The garage is turned off on this server.")?;
    let part = text_argument(arguments, "part")?.ok_or("part is required")?;
    let title = text_argument(arguments, "title")?.ok_or("title is required")?;
    let kind = match text_argument(arguments, "kind")? {
        None | Some("maintenance") => Kind::Maintenance,
        Some("repair") => Kind::Repair,
        Some(_) => return Err("kind must be maintenance or repair".to_owned()),
    };
    let mut suffix = [0u8; 6];
    rand::RngCore::fill_bytes(&mut rand::rngs::OsRng, &mut suffix);
    let record = Record {
        id: format!("mcp-{}", hex::encode(suffix)),
        part: part.to_owned(),
        kind,
        title: title.to_owned(),
        note: text_argument(arguments, "note")?.unwrap_or("").to_owned(),
        done: kind == Kind::Maintenance,
        date: text_argument(arguments, "date")?.map(str::to_owned).unwrap_or_else(crate::garage::today),
        odometer: reading_argument(arguments, "odometer")?,
        due_odometer: reading_argument(arguments, "due_odometer")?,
        due_date: text_argument(arguments, "due_date")?.map(str::to_owned),
    };
    let (bike_id, stored) = garage.add_record(&owner.email, text_argument(arguments, "bike_id")?, record).await?;
    let detail = format!("{} ({})", stored.title, stored.part.replace('_', " "));
    stores.actions.record(&owner.email, "mcp_add_maintenance_record", &via(owner, &detail), Some(Undo::RemoveRecord { bike_id: bike_id.clone(), record_id: stored.id.clone() }));
    Ok(json!({"status": "added", "bike_id": bike_id, "record": stored}))
}

async fn remember_fact(stores: &Stores, owner: &KeyOwner, arguments: &Map<String, Value>) -> Result<Value, String> {
    let memory = stores.memory.as_deref().ok_or("Memory is turned off on this server.")?;
    let fact = text_argument(arguments, "fact")?.ok_or("fact is required")?;
    // The memory store returns the exact inserted value while holding its write
    // lock, avoiding a racy follow-up read that could capture another call's fact.
    let Some(stored) = memory.remember_fact(&owner.email, fact, FactSource::Rider).await else {
        return Err("Nothing was added: the fact was empty, or Marie already knows it.".to_owned());
    };
    stores.actions.record(&owner.email, "mcp_remember_fact", &via(owner, &stored), Some(Undo::ForgetFact(stored.clone())));
    Ok(json!({"status": "remembered", "fact": stored}))
}

async fn forget_fact(stores: &Stores, owner: &KeyOwner, arguments: &Map<String, Value>) -> Result<Value, String> {
    let memory = stores.memory.as_deref().ok_or("Memory is turned off on this server.")?;
    let fact = text_argument(arguments, "fact")?.ok_or("fact is required")?;
    let known = memory.profile(&owner.email).await.facts.into_iter().find(|known| known.text == fact);
    let Some(known) = known else {
        return Err("Marie doesn't know that fact. Give its text exactly as get_memory returns it.".to_owned());
    };
    if !memory.forget_exact(&owner.email, &known.text).await {
        return Err("Marie doesn't know that fact any more.".to_owned());
    }
    stores.actions.record(&owner.email, "mcp_forget_fact", &via(owner, &known.text), Some(Undo::RememberFacts(vec![(known.text.clone(), known.source)])));
    Ok(json!({"status": "forgotten", "fact": known.text}))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::garage::{Bike, Paddock};
    use crate::rides::Ride;

    const RIDER: &str = "rider@example.com";

    fn stores() -> Stores {
        Stores {
            keys: Arc::new(DevKeyStore::in_memory()),
            memory: Some(Arc::new(RiderMemory::in_memory())),
            garage: Some(Arc::new(GarageStore::in_memory())),
            rides: Arc::new(RideStore::in_memory()),
            actions: Arc::new(ActionLog::default()),
            allowed_hosts: Arc::new(HashSet::from(["surface.example".to_owned()])), 
        }
    }

    async fn key_for(stores: &Stores, email: &str) -> String {
        stores.keys.create(email, "Test agent").await.unwrap().0
    }

    async fn with_a_bike(stores: &Stores, email: &str) {
        let bike = Bike { id: "b1".into(), year: 2024, make: "Yamaha".into(), model: "MT-10".into(), trim: "SP".into(), ..Bike::default() };
        stores.garage.as_ref().unwrap().replace(email, Paddock { bikes: vec![bike], ..Paddock::default() }).await.unwrap();
    }

    fn body_of(reply: &Reply) -> Value {
        serde_json::from_str(&reply.body).unwrap_or(Value::Null)
    }

    /// A request in the handshake form.
    async fn legacy_post(stores: &Stores, key: &str, message: Value) -> Reply {
        let headers = format!("Host: surface.example\r\nAuthorization: Bearer {key}\r\nMCP-Protocol-Version: 2025-11-25\r\n");
        handle(stores, "POST", &headers, message.to_string().as_bytes()).await
    }

    async fn legacy_call(stores: &Stores, key: &str, tool: &str, arguments: Value) -> Value {
        let reply = legacy_post(stores, key, json!({"jsonrpc": "2.0", "id": 7, "method": "tools/call", "params": {"name": tool, "arguments": arguments}})).await;
        assert_eq!(reply.status, "200 OK", "{}", reply.body);
        body_of(&reply)["result"].clone()
    }

    /// A request in the stand-alone form, with the headers it requires.
    async fn modern_post(stores: &Stores, key: &str, method: &str, mut params: Value) -> Reply {
        params["_meta"] = json!({META_VERSION: MODERN, META_CLIENT_CAPABILITIES: {}});
        let mut headers = format!("Host: surface.example\r\nAuthorization: Bearer {key}\r\nMCP-Protocol-Version: {MODERN}\r\nMcp-Method: {method}\r\n");
        if let Some(name) = params.get("name").and_then(Value::as_str) {
            headers.push_str(&format!("Mcp-Name: {name}\r\n"));
        }
        handle(stores, "POST", &headers, json!({"jsonrpc": "2.0", "id": "a", "method": method, "params": params}).to_string().as_bytes()).await
    }

    #[tokio::test]
    async fn nothing_is_answered_without_a_live_key() {
        let stores = stores();
        let list = json!({"jsonrpc": "2.0", "id": 1, "method": "tools/list"}).to_string();
        let no_key = handle(&stores, "POST", "Host: surface.example\r\n", list.as_bytes()).await;
        assert_eq!(no_key.status, "401 Unauthorized");
        assert!(no_key.unauthenticated);
        assert!(no_key.headers.contains("WWW-Authenticate: Bearer"));
        assert!(!no_key.body.contains("get_garage"));

        let wrong = legacy_post(&stores, "sfk_0000000000000000000000000000000000000000000000000000000000000000", json!({"jsonrpc": "2.0", "id": 1, "method": "tools/list"})).await;
        assert_eq!(wrong.status, "401 Unauthorized");
        assert!(wrong.unauthenticated);

        // A sign-in token is not a developer key.
        let session = legacy_post(&stores, "0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef", json!({"jsonrpc": "2.0", "id": 1, "method": "tools/list"})).await;
        assert_eq!(session.status, "401 Unauthorized");

        let (key, public) = stores.keys.create(RIDER, "agent").await.unwrap();
        assert_eq!(legacy_post(&stores, &key, json!({"jsonrpc": "2.0", "id": 1, "method": "tools/list"})).await.status, "200 OK");
        stores.keys.revoke(RIDER, &public.id).await.unwrap();
        let revoked = legacy_post(&stores, &key, json!({"jsonrpc": "2.0", "id": 1, "method": "tools/list"})).await;
        assert_eq!(revoked.status, "401 Unauthorized");
    }

    #[tokio::test]
    async fn another_website_and_other_verbs_are_refused() {
        let stores = stores();
        let key = key_for(&stores, RIDER).await;
        let list = json!({"jsonrpc": "2.0", "id": 1, "method": "tools/list"}).to_string();
        let untrusted_host = format!("Host: attacker.example\r\nOrigin: https://attacker.example\r\nAuthorization: Bearer {key}\r\n");
        let denied = handle(&stores, "POST", &untrusted_host, list.as_bytes()).await;
        assert_eq!(denied.status, "403 Forbidden", "matching attacker-controlled Host and Origin must still be rejected");
        let duplicate_host = format!("Host: surface.example\r\nHost: surface.example\r\nAuthorization: Bearer {key}\r\n");
        assert_eq!(handle(&stores, "POST", &duplicate_host, list.as_bytes()).await.status, "403 Forbidden");
        let malformed_origin = format!("Host: surface.example\r\nOrigin: https://surface.example.attacker.test\r\nAuthorization: Bearer {key}\r\n");
        assert_eq!(handle(&stores, "POST", &malformed_origin, list.as_bytes()).await.status, "403 Forbidden");
        let foreign = format!("Host: surface.example\r\nOrigin: https://evil.example\r\nAuthorization: Bearer {key}\r\n");
        let reply = handle(&stores, "POST", &foreign, list.as_bytes()).await;
        assert_eq!(reply.status, "403 Forbidden");
        assert!(!reply.body.contains("get_garage"));
        let own = format!("Host: surface.example\r\nOrigin: https://surface.example\r\nAuthorization: Bearer {key}\r\n");
        assert_eq!(handle(&stores, "POST", &own, list.as_bytes()).await.status, "200 OK");
        for verb in ["GET", "DELETE"] {
            let reply = handle(&stores, verb, &format!("Host: surface.example\r\nAuthorization: Bearer {key}\r\n"), b"").await;
            assert_eq!(reply.status, "405 Method Not Allowed");
            assert!(reply.headers.contains("Allow: POST"));
        }
    }

    #[tokio::test]
    async fn the_handshake_form_works_without_sessions() {
        let stores = stores();
        let key = key_for(&stores, RIDER).await;
        let hello = legacy_post(&stores, &key, json!({"jsonrpc": "2.0", "id": 1, "method": "initialize", "params": {"protocolVersion": "2025-06-18", "capabilities": {}, "clientInfo": {"name": "t", "version": "1"}}})).await;
        let result = &body_of(&hello)["result"];
        assert_eq!(result["protocolVersion"], "2025-06-18", "the client's own version when it is one of ours");
        assert_eq!(result["serverInfo"]["name"], "surface");
        assert!(result["capabilities"]["tools"].is_object());
        assert!(!hello.headers.to_lowercase().contains("mcp-session-id"));

        let older = legacy_post(&stores, &key, json!({"jsonrpc": "2.0", "id": 1, "method": "initialize", "params": {"protocolVersion": "2024-11-05"}})).await;
        assert_eq!(body_of(&older)["result"]["protocolVersion"], "2025-11-25", "otherwise our newest handshake revision");

        let ready = legacy_post(&stores, &key, json!({"jsonrpc": "2.0", "method": "notifications/initialized"})).await;
        assert_eq!((ready.status, ready.body.as_str()), ("202 Accepted", ""));

        let ping = legacy_post(&stores, &key, json!({"jsonrpc": "2.0", "id": "p", "method": "ping"})).await;
        assert_eq!(body_of(&ping), json!({"jsonrpc": "2.0", "id": "p", "result": {}}));

        let list = legacy_post(&stores, &key, json!({"jsonrpc": "2.0", "id": 2, "method": "tools/list"})).await;
        let tools = body_of(&list)["result"]["tools"].as_array().unwrap().clone();
        let names: Vec<&str> = tools.iter().map(|tool| tool["name"].as_str().unwrap()).collect();
        assert_eq!(names, ["get_garage", "list_rides", "get_memory", "add_maintenance_record", "remember_fact", "forget_fact"]);
        for tool in &tools {
            assert_eq!(tool["inputSchema"]["type"], "object");
            assert!(tool["description"].as_str().is_some_and(|text| !text.is_empty()));
        }

        let unknown = legacy_post(&stores, &key, json!({"jsonrpc": "2.0", "id": 3, "method": "resources/list"})).await;
        assert_eq!(body_of(&unknown)["error"]["code"], METHOD_NOT_FOUND);
        let no_tool = legacy_post(&stores, &key, json!({"jsonrpc": "2.0", "id": 4, "method": "tools/call", "params": {"name": "start_navigation"}})).await;
        assert_eq!(body_of(&no_tool)["error"]["code"], INVALID_PARAMS);

        let headers = format!("Host: surface.example\r\nAuthorization: Bearer {key}\r\nMCP-Protocol-Version: 1999-01-01\r\n");
        let bad_version = handle(&stores, "POST", &headers, json!({"jsonrpc": "2.0", "id": 5, "method": "tools/list"}).to_string().as_bytes()).await;
        assert_eq!(bad_version.status, "400 Bad Request");
    }

    #[tokio::test]
    async fn the_stand_alone_form_checks_every_request() {
        let stores = stores();
        let key = key_for(&stores, RIDER).await;
        let discover = modern_post(&stores, &key, "server/discover", json!({})).await;
        assert_eq!(discover.status, "200 OK", "{}", discover.body);
        let result = &body_of(&discover)["result"];
        assert_eq!(result["resultType"], "complete");
        assert_eq!(result["supportedVersions"], json!(["2026-07-28", "2025-11-25", "2025-06-18"]));
        assert!(result["capabilities"]["tools"].is_object());
        assert_eq!(result["cacheScope"], "private");
        assert!(result["ttlMs"].is_u64());
        assert_eq!(result["_meta"][META_SERVER_INFO]["name"], "surface");

        let list = modern_post(&stores, &key, "tools/list", json!({})).await;
        let result = &body_of(&list)["result"];
        assert_eq!((result["resultType"].as_str(), result["cacheScope"].as_str()), (Some("complete"), Some("private")));
        assert_eq!(result["tools"].as_array().unwrap().len(), 6);

        let called = modern_post(&stores, &key, "tools/call", json!({"name": "get_memory", "arguments": {}})).await;
        assert_eq!(called.status, "200 OK", "{}", called.body);
        assert_eq!(body_of(&called)["result"]["resultType"], "complete");
        assert_eq!(body_of(&called)["result"]["isError"], false);

        let unknown = modern_post(&stores, &key, "prompts/list", json!({})).await;
        assert_eq!((unknown.status, body_of(&unknown)["error"]["code"].as_i64()), ("404 Not Found", Some(METHOD_NOT_FOUND)));

        let base = format!("Host: surface.example\r\nAuthorization: Bearer {key}\r\n");
        let message = |version: &str, name: &str| json!({"jsonrpc": "2.0", "id": 1, "method": "tools/call", "params": {"name": name, "_meta": {META_VERSION: version, META_CLIENT_CAPABILITIES: {}}}}).to_string();
        let post = |headers: String, body: String| { let stores = stores.clone(); async move { handle(&stores, "POST", &headers, body.as_bytes()).await } };

        let future = post(format!("{base}MCP-Protocol-Version: 2031-01-01\r\nMcp-Method: tools/call\r\nMcp-Name: get_memory\r\n"), message("2031-01-01", "get_memory")).await;
        assert_eq!(future.status, "400 Bad Request");
        assert_eq!(body_of(&future)["error"]["code"], UNSUPPORTED_PROTOCOL_VERSION);
        assert_eq!(body_of(&future)["error"]["data"]["requested"], "2031-01-01");
        assert_eq!(body_of(&future)["error"]["data"]["supported"][0], MODERN);

        let no_version_header = post(format!("{base}Mcp-Method: tools/call\r\nMcp-Name: get_memory\r\n"), message(MODERN, "get_memory")).await;
        assert_eq!(body_of(&no_version_header)["error"]["code"], HEADER_MISMATCH);
        let wrong_method = post(format!("{base}MCP-Protocol-Version: {MODERN}\r\nMcp-Method: tools/list\r\nMcp-Name: get_memory\r\n"), message(MODERN, "get_memory")).await;
        assert_eq!(body_of(&wrong_method)["error"]["code"], HEADER_MISMATCH);
        let wrong_name = post(format!("{base}MCP-Protocol-Version: {MODERN}\r\nMcp-Method: tools/call\r\nMcp-Name: get_garage\r\n"), message(MODERN, "get_memory")).await;
        assert_eq!((wrong_name.status, body_of(&wrong_name)["error"]["code"].as_i64()), ("400 Bad Request", Some(HEADER_MISMATCH)));
        let encoded = base64::engine::general_purpose::STANDARD.encode("get_memory");
        let encoded_name = post(format!("{base}MCP-Protocol-Version: {MODERN}\r\nMcp-Method: tools/call\r\nMcp-Name: =?base64?{encoded}?=\r\n"), message(MODERN, "get_memory")).await;
        assert_eq!(encoded_name.status, "200 OK", "{}", encoded_name.body);

        let no_meta = post(format!("{base}MCP-Protocol-Version: {MODERN}\r\nMcp-Method: tools/list\r\n"), json!({"jsonrpc": "2.0", "id": 1, "method": "tools/list"}).to_string()).await;
        assert_eq!((no_meta.status, body_of(&no_meta)["error"]["code"].as_i64()), ("400 Bad Request", Some(INVALID_PARAMS)));
        let no_capabilities = post(format!("{base}MCP-Protocol-Version: {MODERN}\r\nMcp-Method: tools/list\r\n"), json!({"jsonrpc": "2.0", "id": 1, "method": "tools/list", "params": {"_meta": {META_VERSION: MODERN}}}).to_string()).await;
        assert_eq!(body_of(&no_capabilities)["error"]["code"], INVALID_PARAMS);
    }

    #[tokio::test]
    async fn malformed_messages_get_a_plain_refusal() {
        let stores = stores();
        let key = key_for(&stores, RIDER).await;
        let headers = format!("Host: surface.example\r\nAuthorization: Bearer {key}\r\n");
        let not_json = handle(&stores, "POST", &headers, b"{nope").await;
        assert_eq!((not_json.status, body_of(&not_json)["error"]["code"].as_i64()), ("400 Bad Request", Some(PARSE_ERROR)));
        let batch = handle(&stores, "POST", &headers, br#"[{"jsonrpc":"2.0","id":1,"method":"ping"}]"#).await;
        assert_eq!((batch.status, body_of(&batch)["error"]["code"].as_i64()), ("400 Bad Request", Some(INVALID_REQUEST)));
        let no_method = handle(&stores, "POST", &headers, br#"{"jsonrpc":"2.0","id":1}"#).await;
        assert_eq!(no_method.status, "400 Bad Request");
        let bad_arguments = legacy_post(&stores, &key, json!({"jsonrpc": "2.0", "id": 1, "method": "tools/call", "params": {"name": "get_memory", "arguments": [1]}})).await;
        assert_eq!(body_of(&bad_arguments)["error"]["code"], INVALID_PARAMS);
    }

    #[tokio::test]
    async fn a_key_reads_only_its_own_riders_data() {
        let stores = stores();
        let (mine, theirs) = (key_for(&stores, RIDER).await, key_for(&stores, "other@example.com").await);
        with_a_bike(&stores, RIDER).await;
        stores.memory.as_ref().unwrap().remember(RIDER, "Prefers back roads", FactSource::Rider).await;
        stores.rides.save(RIDER, Ride { id: "r1".into(), started_unix: 1_796_000_000, duration_s: 3_600, distance_m: 80_000.0, max_speed_mps: 31.0, bike: "2024 Yamaha MT-10 SP".into() }).await.unwrap();

        let garage = legacy_call(&stores, &mine, "get_garage", json!({})).await;
        assert_eq!(garage["isError"], false);
        assert_eq!(garage["structuredContent"]["motorcycles"][0]["id"], "b1");
        assert_eq!(garage["structuredContent"]["motorcycles"][0]["in_use"], true);
        assert_eq!(garage["content"][0]["type"], "text");
        let rides = legacy_call(&stores, &mine, "list_rides", json!({"limit": 5})).await;
        assert_eq!(rides["structuredContent"]["total"], 1);
        assert_eq!(rides["structuredContent"]["rides"][0]["distance_m"], 80_000.0);
        let memory = legacy_call(&stores, &mine, "get_memory", json!({})).await;
        assert_eq!(memory["structuredContent"]["facts"][0]["text"], "Prefers back roads");

        assert_eq!(legacy_call(&stores, &theirs, "get_garage", json!({})).await["structuredContent"]["motorcycles"], json!([]));
        assert_eq!(legacy_call(&stores, &theirs, "list_rides", json!({})).await["structuredContent"]["total"], 0);
        assert_eq!(legacy_call(&stores, &theirs, "get_memory", json!({})).await["structuredContent"]["facts"], json!([]));
        // Nor can it change the other rider's data.
        let wrote = legacy_call(&stores, &theirs, "add_maintenance_record", json!({"bike_id": "b1", "part": "chain", "title": "Lubed"})).await;
        assert_eq!(wrote["isError"], true);
        assert!(stores.garage.as_ref().unwrap().get(RIDER).await.bikes[0].log.records.is_empty());
        assert_eq!(legacy_call(&stores, &theirs, "forget_fact", json!({"fact": "Prefers back roads"})).await["isError"], true);
        assert_eq!(stores.memory.as_ref().unwrap().profile(RIDER).await.facts.len(), 1);

        assert_eq!(legacy_call(&stores, &mine, "list_rides", json!({"limit": 0})).await["isError"], true);
    }

    #[tokio::test]
    async fn every_change_is_shown_to_the_rider_and_can_be_undone() {
        let stores = stores();
        let key = key_for(&stores, RIDER).await;
        with_a_bike(&stores, RIDER).await;
        let garage = stores.garage.as_ref().unwrap();
        let memory = stores.memory.as_ref().unwrap();

        let added = legacy_call(&stores, &key, "add_maintenance_record", json!({"part": "engine", "title": "Oil and filter change", "odometer": 5200, "due_odometer": 9200, "date": "2026-12-01"})).await;
        assert_eq!(added["isError"], false, "{added}");
        let record_id = added["structuredContent"]["record"]["id"].as_str().unwrap().to_owned();
        assert!(record_id.starts_with("mcp-"));
        assert_eq!(garage.get(RIDER).await.bikes[0].log.records[0].title, "Oil and filter change");

        let remembered = legacy_call(&stores, &key, "remember_fact", json!({"fact": "  Rides to work on Fridays  "})).await;
        assert_eq!(remembered["structuredContent"]["fact"], "Rides to work on Fridays");
        assert_eq!(legacy_call(&stores, &key, "remember_fact", json!({"fact": "Rides to work on Fridays"})).await["isError"], true, "a repeat adds nothing");

        memory.remember(RIDER, "Has a top box", FactSource::Learned).await;
        assert_eq!(legacy_call(&stores, &key, "forget_fact", json!({"fact": "Has a top box"})).await["isError"], false);
        assert_eq!(legacy_call(&stores, &key, "forget_fact", json!({"fact": "has a top"})).await["isError"], true, "only an exact fact is removed");

        let list = stores.actions.list(RIDER);
        let entries = list.as_array().unwrap();
        let tools: Vec<&str> = entries.iter().map(|entry| entry["tool"].as_str().unwrap()).collect();
        assert_eq!(tools, ["mcp_forget_fact", "mcp_remember_fact", "mcp_add_maintenance_record"]);
        assert!(entries.iter().all(|entry| entry["can_undo"] == true));
        assert!(entries.iter().all(|entry| entry["detail"].as_str().unwrap().contains("developer key “Test agent”")));
        assert!(entries[2]["detail"].as_str().unwrap().starts_with("Oil and filter change (engine)"));

        let undo = |index: usize| stores.actions.take_undo(RIDER, entries[index]["id"].as_str().unwrap()).unwrap();
        assert_eq!(undo(0), Undo::RememberFacts(vec![("Has a top box".to_owned(), FactSource::Learned)]));
        assert_eq!(undo(1), Undo::ForgetFact("Rides to work on Fridays".to_owned()));
        assert_eq!(undo(2), Undo::RemoveRecord { bike_id: "b1".to_owned(), record_id: record_id.clone() });
        assert!(garage.remove_record(RIDER, "b1", &record_id).await);

        // A refused record changes nothing and leaves no entry.
        for arguments in [json!({"part": "wings", "title": "x"}), json!({"part": "engine"}), json!({"part": "engine", "title": "x", "kind": "upgrade"}), json!({"part": "engine", "title": "x", "date": "last week"}), json!({"part": "engine", "title": "x", "odometer": -4}), json!({"part": "engine", "title": "x", "bike_id": "nope"})] {
            assert_eq!(legacy_call(&stores, &key, "add_maintenance_record", arguments.clone()).await["isError"], true, "{arguments}");
        }
        assert!(garage.get(RIDER).await.bikes[0].log.records.is_empty());
        assert_eq!(stores.actions.list(RIDER).as_array().unwrap().len(), 3);
    }

    #[tokio::test]
    async fn reading_is_shown_once_not_every_time() {
        let stores = stores();
        let key = key_for(&stores, RIDER).await;
        for _ in 0..3 {
            legacy_call(&stores, &key, "get_memory", json!({})).await;
        }
        let list = stores.actions.list(RIDER);
        assert_eq!(list.as_array().unwrap().len(), 1);
        assert_eq!(list[0]["tool"], "mcp_get_memory");
        assert_eq!(list[0]["can_undo"], false);
    }

    #[tokio::test]
    async fn a_key_is_slowed_after_thirty_calls() {
        let stores = stores();
        let key = key_for(&stores, RIDER).await;
        for _ in 0..30 {
            legacy_call(&stores, &key, "get_memory", json!({})).await;
        }
        let reply = legacy_post(&stores, &key, json!({"jsonrpc": "2.0", "id": 1, "method": "tools/call", "params": {"name": "get_memory"}})).await;
        assert_eq!(reply.status, "429 Too Many Requests");
        assert!(reply.headers.contains("Retry-After"));
        assert_eq!(body_of(&reply)["error"]["code"], TOO_MANY_CALLS);
        // Listing tools is not a tool call, and another rider's key is unaffected.
        assert_eq!(legacy_post(&stores, &key, json!({"jsonrpc": "2.0", "id": 1, "method": "tools/list"})).await.status, "200 OK");
        let other = key_for(&stores, "other@example.com").await;
        assert_eq!(legacy_call(&stores, &other, "get_memory", json!({})).await["isError"], false);
    }

    #[tokio::test]
    async fn with_memory_or_the_garage_off_the_tools_say_so() {
        let mut stores = stores();
        stores.memory = None;
        stores.garage = None;
        let key = key_for(&stores, RIDER).await;
        for tool in ["get_garage", "get_memory"] {
            assert_eq!(legacy_call(&stores, &key, tool, json!({})).await["isError"], true);
        }
    }
}
