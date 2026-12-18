# Surface MCP connection

Surface has an MCP (Model Context Protocol) endpoint so that an AI agent you run can work with **your own** Surface data: your motorcycles and maintenance log, your ride history, and what Marie remembers about you.

- Endpoint: `https://surface-marie.fly.dev/mcp`
- Transport: Streamable HTTP. Every answer is plain `application/json`; the server never opens a stream.
- Access: a developer key that you create in the app.

## 1. Create a key

1. Open Surface, go to **Marie**, then **Settings**, then **Developer keys**.
2. Name the key after what will use it and choose **Create a key**. You will be asked for the 6-digit code from your authenticator app.
3. Copy the key. It starts with `sfk_` and is shown once; Surface keeps only a digest of it.

You can have up to 5 keys. Revoke one in the same place (this also asks for your authenticator code). Resetting your password revokes all of them.

Treat a key like a password. Keep it out of source control and logs, and pass it to your agent from an environment variable. The examples below use `${SURFACE_MCP_KEY}` as a placeholder.

## 2. Connect a client

Send the key on every request:

```
Authorization: Bearer ${SURFACE_MCP_KEY}
```

For a client configured with JSON, the entry looks like this:

```json
{
  "mcpServers": {
    "surface": {
      "type": "http",
      "url": "https://surface-marie.fly.dev/mcp",
      "headers": { "Authorization": "Bearer ${SURFACE_MCP_KEY}" }
    }
  }
}
```

Check how your client expands environment variables; some need the value written by a wrapper script instead.

## 3. Tools

| Tool | What it does | Changes data |
|---|---|---|
| `get_garage` | Your motorcycles, each with odometer, every maintenance and repair record, and what is due. Also lists the part names a record can use. | No |
| `list_rides` | Ride summaries, newest first: start time, duration, distance, top speed, motorcycle. `limit` 1 to 100, default 20. No route or location is stored. | No |
| `get_memory` | The facts Marie remembers about you and where each came from. | No |
| `add_maintenance_record` | Adds one record to a motorcycle. Needs `part` and `title`; optional `bike_id`, `kind` (`maintenance` or `repair`), `note`, `date`, `odometer`, `due_odometer`, `due_date`. | Yes |
| `remember_fact` | Adds one short fact (up to 200 characters) to Marie's memory. | Yes |
| `forget_fact` | Removes one fact. Give its text exactly as `get_memory` returns it. | Yes |

Results come back both as `structuredContent` and as the same JSON in a text block. A tool that ran but could not do what was asked returns `isError: true` with a plain message.

### What you will see in the app

Every call appears under **What Marie did** on the Marie page, marked with your key's name. The three tools that change data have an **Undo** button there. Repeated reads are shown once, not once per call.

A fact added with `remember_fact` is treated by Marie as something you told her. Only add what you would tell her yourself.

### Not available

By design, a key cannot reach your location or navigation, phone notifications, emergency contact, community posts, music, or account details, and never another rider's data.

## 4. Limits and errors

| Situation | Answer |
|---|---|
| No key, or a wrong or revoked key | `401`, with `WWW-Authenticate: Bearer` |
| Too many tries without a valid key from one address | `429`, `Retry-After: 30` |
| More than 30 tool calls a minute on one key | `429`, `Retry-After: 2`, JSON-RPC error `-32000` |
| A browser `Origin` from another site, or an unexpected `Host` | `403` |
| `GET` or `DELETE` | `405` |
| A body that is not JSON, or a JSON array | `400` (`-32700`, `-32600`) |
| An unknown tool | JSON-RPC error `-32602` |

Request bodies are limited to 256 KB. One message per request: batches are not accepted.

## 5. Protocol versions

Both forms are served on the same path.

- **2026-07-28** (no handshake). Each request carries `_meta["io.modelcontextprotocol/protocolVersion"]` and `_meta["io.modelcontextprotocol/clientCapabilities"]`, with matching `MCP-Protocol-Version` and `Mcp-Method` headers, and `Mcp-Name` on `tools/call`. Methods: `server/discover`, `tools/list`, `tools/call`. A mismatch is `400` with `-32020`; another version is `400` with `-32022` and the supported list.
- **2025-11-25 and 2025-06-18** (handshake). `initialize`, `notifications/initialized` (answered `202`), `ping`, `tools/list`, `tools/call`. No session id is issued and none is needed.

### Try it with curl

```sh
curl -s https://surface-marie.fly.dev/mcp \
  -H "Authorization: Bearer ${SURFACE_MCP_KEY}" \
  -H "Content-Type: application/json" \
  -H "Accept: application/json, text/event-stream" \
  -H "MCP-Protocol-Version: 2025-11-25" \
  -d '{"jsonrpc":"2.0","id":1,"method":"tools/call","params":{"name":"get_garage","arguments":{}}}'
```

## Running it locally

`cargo run -- hud-server 8787` serves the endpoint at `http://localhost:8787/mcp`. With `MCP_ALLOWED_HOSTS` unset it answers only to `localhost:8787` and `127.0.0.1:8787`. To serve it under another name, set `MCP_ALLOWED_HOSTS` to a comma-separated list of exact hosts (`name` or `name:port`).
