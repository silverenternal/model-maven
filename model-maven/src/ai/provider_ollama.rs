//! Ollama uses the same filtered Tokitai MCP tools and backend approvals as Codex.
use super::*;
use std::{io::Read, net::SocketAddr};
use ureq::Agent;

const MAX_ROUNDS: usize = 10;

pub(in crate::ai) fn models(address: SocketAddr) -> Result<Value, &'static str> {
    let agent: Agent = Agent::config_builder()
        .proxy(None)
        .max_redirects(0)
        .timeout_global(Some(Duration::from_secs(4)))
        .build()
        .into();
    let mut response = agent
        .get(format!("http://{address}/api/tags"))
        .call()
        .map_err(|_| "provider_unavailable")?;
    let mut bytes = Vec::new();
    response
        .body_mut()
        .as_reader()
        .take(FRAME_LIMIT as u64 + 1)
        .read_to_end(&mut bytes)
        .map_err(|_| "provider_protocol_error")?;
    if bytes.len() > FRAME_LIMIT {
        return Err("provider_response_too_large");
    }
    let listing: Value = serde_json::from_slice(&bytes).map_err(|_| "provider_protocol_error")?;
    let entries = listing["models"]
        .as_array()
        .ok_or("provider_protocol_error")?;
    let models: Vec<_> = entries
        .iter()
        .filter_map(|row| row["name"].as_str())
        .filter(|name| !name.is_empty() && name.len() <= 128 && !name.chars().any(char::is_control))
        .take(128)
        .collect();
    Ok(json!({"status":"ready","models":models}))
}

fn post(agent: &Agent, url: &str, body: &Value, deadline: Instant) -> Result<Value, &'static str> {
    let limit = deadline
        .checked_duration_since(Instant::now())
        .ok_or("provider_timeout")?;
    let mut response = agent
        .post(url)
        .config()
        .timeout_global(Some(limit))
        .build()
        .header("Content-Type", "application/json")
        .send(body.to_string().as_bytes())
        .map_err(|error| match error {
            ureq::Error::Timeout(_) => "provider_timeout",
            ureq::Error::StatusCode(404) => "provider_model_unavailable",
            _ => "provider_unavailable",
        })?;
    let mut bytes = Vec::new();
    response
        .body_mut()
        .as_reader()
        .take(FRAME_LIMIT as u64 + 1)
        .read_to_end(&mut bytes)
        .map_err(|_| "provider_protocol_error")?;
    if bytes.len() > FRAME_LIMIT {
        return Err("provider_response_too_large");
    }
    serde_json::from_slice(&bytes).map_err(|_| "provider_protocol_error")
}

fn chat(
    agent: &Agent,
    url: &str,
    body: Value,
    until: Instant,
    cancelled: &impl Fn() -> bool,
) -> Result<Value, &'static str> {
    let agent = agent.clone();
    let url = url.to_owned();
    let (send, receive) = mpsc::sync_channel(1);
    thread::spawn(move || {
        let _ = send.send(post(&agent, &url, &body, until));
    });
    loop {
        if cancelled() {
            return Err("cancelled");
        }
        let remaining = until
            .checked_duration_since(Instant::now())
            .ok_or("provider_timeout")?;
        match receive.recv_timeout(remaining.min(Duration::from_millis(200))) {
            Ok(answer) => return answer,
            Err(RecvTimeoutError::Timeout) => continue,
            Err(RecvTimeoutError::Disconnected) => return Err("provider_unavailable"),
        }
    }
}

pub(in crate::ai) fn execute(
    turn: Turn<'_>,
    address: SocketAddr,
    thinking: Option<bool>,
    cancelled: impl Fn() -> bool,
    mut progress: impl FnMut(&str, Option<&str>),
) -> Result<String, &'static str> {
    let model = turn.model.ok_or("invalid_provider_configuration")?;
    let agent: Agent = Agent::config_builder()
        .proxy(None)
        .max_redirects(0)
        .timeout_connect(Some(Duration::from_secs(2)))
        .build()
        .into();
    let route = format!("http://{address}");
    progress("provider_discovery", None);
    let model_info = chat(
        &agent,
        &format!("{route}/api/show"),
        json!({"model":model}),
        turn.until,
        &cancelled,
    )?;
    if !model_info["capabilities"]
        .as_array()
        .is_some_and(|items| items.iter().any(|item| item == "tools"))
    {
        return Err("provider_tools_unavailable");
    }

    let mut command = Command::new(turn.cli);
    command.args(turn.mcp_arguments);
    let mut session = Session::start_command(command, turn.directory, true)
        .map_err(|_| "provider_unavailable")?;
    session.request(
        "initialize",
        json!({"protocolVersion":"2024-11-05","capabilities":{},
        "clientInfo":{"name":"model-maven","version":"1"}}),
        turn.until,
        &cancelled,
    )?;
    session.send(&json!({"jsonrpc":"2.0","method":"notifications/initialized"}))?;
    let listed = session.request("tools/list", json!({}), turn.until, &cancelled)?;
    let tools = listed["tools"]
        .as_array()
        .ok_or("provider_protocol_error")?;
    if tools.len() != turn.tools.len()
        || turn
            .tools
            .iter()
            .any(|name| !tools.iter().any(|entry| entry["name"] == *name))
    {
        return Err("provider_permissions_rejected");
    }
    let tools: Vec<_> = tools
        .iter()
        .map(|tool| {
            json!({"type":"function","function":{
        "name":tool["name"],"description":tool["description"],"parameters":tool["inputSchema"]}})
        })
        .collect();
    let mut messages = vec![
        json!({"role":"system","content":turn.instructions}),
        json!({"role":"user","content":turn.intent}),
    ];
    let endpoint = format!("{route}/api/chat");
    let mut requested_visible_reply = false;
    progress("model_running", None);
    for _ in 0..MAX_ROUNDS {
        let mut request = json!({"model":model,"stream":false,"messages":messages,"tools":tools});
        if let Some(value) = thinking {
            request["think"] = json!(value);
        }
        let response = chat(&agent, &endpoint, request, turn.until, &cancelled)?;
        let message = &response["message"];
        if message["role"] != "assistant" || response["done"] != true {
            return Err("provider_protocol_error");
        }
        let calls = message["tool_calls"]
            .as_array()
            .map_or(&[][..], Vec::as_slice);
        if calls.is_empty() {
            if let Some(content) = message["content"]
                .as_str()
                .filter(|content| !content.trim().is_empty() && content.len() <= 128 * 1024)
            {
                return Ok(content.to_owned());
            }
            if !requested_visible_reply && messages.iter().any(|row| row["role"] == "tool") {
                requested_visible_reply = true;
                messages.push(json!({"role":"user","content":
                    "Provide a short visible answer based on the tool results, including any unresolved conditions."}));
                continue;
            }
            return Err("provider_empty_response");
        }
        if calls.len() > 4 {
            return Err("provider_tool_budget_exhausted");
        }
        messages.push(message.clone());
        for call in calls {
            let tool = &call["function"];
            let name = tool["name"].as_str().ok_or("provider_protocol_error")?;
            let arguments = &tool["arguments"];
            if !turn.tools.iter().any(|allowed| name == allowed) || !arguments.is_object() {
                return Err("provider_permissions_rejected");
            }
            progress("tool_running", Some(name));
            let result = session.request(
                "tools/call",
                json!({"name":name,"arguments":arguments}),
                turn.until,
                &cancelled,
            )?;
            let content = result.to_string();
            if content.len() > 128 * 1024 {
                return Err("provider_tool_result_too_large");
            }
            messages.push(json!({"role":"tool","tool_name":name,"content":content}));
        }
    }
    Err("provider_tool_budget_exhausted")
}
