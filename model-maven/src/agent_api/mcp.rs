//! Bounded stdio transport. Use Tokitai's JSON-RPC envelopes and protocol fallback.
//! The project-specific discovery and resources are kept in the shared API.
use super::*;
use tokitai_mcp_server::stdio::{
    JsonRpcError, JsonRpcErrorResponse, JsonRpcRequest, JsonRpcResponse, MCP_PROTOCOL_VERSION,
    WireResponse,
};

const PAGE_SIZE: usize = 32;
const RESOURCES: &[(&str, &str, &str, &str)] = &[
    (
        PROJECT_RESOURCE,
        "current-workspace",
        "Current revision, graph, endpoints and draft state.",
        "maven_snapshot",
    ),
    (
        CAPABILITIES_RESOURCE,
        "capabilities",
        "Versioned tools and current authorization.",
        "maven_capabilities",
    ),
    (
        TASKS_RESOURCE,
        "tasks",
        "Saved tasks and handoff links.",
        "maven_task_list",
    ),
    (
        DELIVERY_RESOURCE,
        "delivery",
        "Formal delivery status and its recorded files.",
        "maven_delivery_status",
    ),
];

fn tool_page(session: &Session, cursor: &Value) -> Result<Value, JsonRpcError> {
    let grant = session.grant();
    let available = TOOLS
        .iter()
        .filter(|tool| Session::available(tool, grant.as_ref()))
        .collect::<Vec<_>>();
    let begin = if cursor.is_null() {
        0
    } else {
        let position = available
            .iter()
            .position(|tool| *cursor == tool.name)
            .ok_or_else(|| JsonRpcError::invalid_params("Unknown tool cursor"))?;
        position + 1
    };
    let end = (begin + PAGE_SIZE).min(available.len());
    let mut page = json!({"tools":available[begin..end].iter().map(|tool| tool.definition()).collect::<Vec<_>>()});
    if end < available.len() {
        page["nextCursor"] = json!(available[end - 1].name);
    }
    Ok(page)
}

fn error(id: Value, error: JsonRpcError) -> WireResponse {
    WireResponse::Err(JsonRpcErrorResponse {
        jsonrpc: "2.0",
        id,
        error,
    })
}

fn initialize(params: &Value) -> Result<Value, JsonRpcError> {
    let requested = params["protocolVersion"]
        .as_str()
        .ok_or_else(|| JsonRpcError::invalid_params("initialize requires protocolVersion"))?;
    let version = match requested {
        "2024-11-05" | "2025-03-26" | "2025-06-18" | "2025-11-25" => requested,
        _ => MCP_PROTOCOL_VERSION,
    };
    Ok(json!({
        "protocolVersion":version,
        "serverInfo":{"name":"model-maven","version":env!("CARGO_PKG_VERSION")},
        "capabilities":{"tools":{},"resources":{}},
        "instructions":"Use maven_snapshot to find the current project's revision and named ports. Use maven_capabilities for the versioned tool catalog. Project IDs, capture IDs and task IDs refer to this workspace.",
    }))
}

fn result(report: Report) -> Value {
    let is_error = !report.success();
    let reply = Reply::from(report);
    json!({
        "content":[{"type":"text","text":serde_json::to_string(&reply).expect("serialize tool reply")}],
        "structuredContent":reply,
        "isError":is_error,
    })
}

fn handle(session: &Session, request: JsonRpcRequest, initialized: &mut bool) -> WireResponse {
    let id = request.id;
    if request.jsonrpc != "2.0" || !(id.is_string() || id.is_number()) {
        return error(
            Value::Null,
            JsonRpcError {
                code: -32600,
                message: "Invalid JSON-RPC request".into(),
                data: None,
            },
        );
    }
    let params = request.params;
    let reply = match (request.method.as_str(), *initialized) {
        ("initialize", false) => initialize(&params).inspect(|_| *initialized = true),
        ("initialize", true) => Err(JsonRpcError::invalid_params("This session is initialized")),
        ("ping", _) => Ok(json!({})),
        (_, false) => Err(JsonRpcError::server_error(
            -32000,
            "Initialize the session first",
        )),
        ("tools/list", true) => tool_page(session, &params["cursor"]),
        ("resources/list", true) if params["cursor"].is_null() => {
            let mut resources = RESOURCES.iter().map(|(uri, name, description, _)| {
                json!({"uri":uri,"name":name,"description":description,"mimeType":"application/json"})
            }).collect::<Vec<_>>();
            resources.push(json!({"uri":CONTRACT_RESOURCE,"name":"graph-operations",
                "description":"Graph operation contract and examples.","mimeType":"text/markdown"}));
            Ok(json!({"resources":resources}))
        }
        ("resources/list", true) => Err(JsonRpcError::invalid_params("Unknown page cursor")),
        ("tools/call", true) => params["name"]
            .as_str()
            .ok_or_else(|| JsonRpcError::invalid_params("Supply a public tool name"))
            .map(|name| {
                result(
                    session.call(
                        name,
                        params
                            .get("arguments")
                            .cloned()
                            .unwrap_or_else(|| json!({})),
                    ),
                )
            }),
        ("resources/read", true) if params["uri"] == CONTRACT_RESOURCE => Ok(json!({
            "contents":[{"uri":CONTRACT_RESOURCE,"mimeType":"text/markdown","text":GRAPH_CONTRACT}]
        })),
        ("resources/read", true) => {
            let Some((uri, _, _, tool)) = RESOURCES
                .iter()
                .find(|resource| params["uri"] == resource.0)
            else {
                return error(
                    id,
                    JsonRpcError::server_error(-32002, "Unknown resource URI"),
                );
            };
            let report = session.call(tool, json!({}));
            if report.success() {
                let text = serde_json::to_string(&Reply::from(report)).expect("serialize resource");
                Ok(json!({"contents":[{"uri":uri,"mimeType":"application/json","text":text}]}))
            } else {
                Err(JsonRpcError::server_error(
                    -32002,
                    "The current workspace is unavailable",
                ))
            }
        }
        (method, true) => Err(JsonRpcError::method_not_found(method)),
    };
    match reply {
        Ok(result) => WireResponse::Ok(JsonRpcResponse {
            jsonrpc: "2.0",
            id,
            result,
        }),
        Err(failure) => error(id, failure),
    }
}

pub(super) fn serve(
    session: &Session,
    mut input: impl BufRead,
    mut output: impl Write,
) -> io::Result<()> {
    let mut initialized = false;
    let mut frame = Vec::new();
    loop {
        frame.clear();
        if input
            .by_ref()
            .take((MESSAGE_LIMIT + 1) as u64)
            .read_until(b'\n', &mut frame)?
            == 0
        {
            return Ok(());
        }
        if frame.len() > MESSAGE_LIMIT {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "MCP message exceeds 1 MiB",
            ));
        }
        if frame.iter().all(u8::is_ascii_whitespace) {
            continue;
        }
        let reply = match serde_json::from_slice::<Value>(&frame) {
            Ok(message) => {
                if message.get("id").is_none()
                    && message["jsonrpc"] == "2.0"
                    && message["method"].is_string()
                {
                    continue;
                }
                match serde_json::from_value::<JsonRpcRequest>(message) {
                    Ok(request) => handle(session, request, &mut initialized),
                    Err(_) => error(
                        Value::Null,
                        JsonRpcError {
                            code: -32600,
                            message: "Invalid JSON-RPC request".into(),
                            data: None,
                        },
                    ),
                }
            }
            Err(_) => error(Value::Null, JsonRpcError::parse_error("Invalid JSON")),
        };
        writeln!(output, "{}", reply.to_line())?;
        output.flush()?;
    }
}
