//! Explicitly approved local MCP tools with typed arguments and a bounded call budget.

use serde::Deserialize;
use serde_json::{Value, json};
use std::collections::BTreeMap;
use std::fs;
use std::io::{BufRead, BufReader, Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::{Mutex, mpsc};
use std::time::Duration;

const MESSAGE_LIMIT: u64 = 64 * 1024;

#[derive(Clone, Deserialize)]
#[serde(rename_all = "snake_case")]
enum Kind {
    Boolean,
    Number,
    Integer,
    Text,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Field {
    kind: Kind,
    #[serde(default)]
    required: bool,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Tool {
    name: String,
    description: String,
    executable: PathBuf,
    #[serde(default)]
    arguments: Vec<String>,
    remote_tool: String,
    inputs: BTreeMap<String, Field>,
    calls: u16,
    timeout_seconds: u16,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Configuration {
    version: u8,
    tools: Vec<Tool>,
}

pub(super) struct ProjectTools {
    tools: BTreeMap<String, Tool>,
    use_count: Mutex<BTreeMap<String, u16>>,
}

fn slug(value: &str) -> bool {
    !value.is_empty()
        && value.len() <= 80
        && value
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"-_.".contains(&b))
}

impl ProjectTools {
    pub(super) fn revision(path: &Path) -> Result<String, &'static str> {
        use sha2::{Digest, Sha256};
        if !path.is_absolute() || !fs::symlink_metadata(path).is_ok_and(|meta| meta.is_file() && meta.len() <= 16 * 1024) {
            return Err("project_tool_config_unavailable");
        }
        let raw = fs::read(path).map_err(|_| "project_tool_config_unavailable")?;
        if raw.len() > 16 * 1024 { return Err("project_tool_config_invalid"); }
        Ok(format!("{:x}",Sha256::digest(&raw)))
    }

    pub(super) fn load(path: &Path) -> Result<Self, &'static str> {
        if !path.is_absolute()
            || !fs::symlink_metadata(path)
                .is_ok_and(|meta| meta.is_file() && meta.len() <= 16 * 1024)
        {
            return Err("project_tool_config_unavailable");
        }
        let raw = fs::read(path).map_err(|_| "project_tool_config_unavailable")?;
        let config: Configuration =
            serde_json::from_slice(&raw).map_err(|_| "project_tool_config_invalid")?;
        if config.version != 1 || config.tools.is_empty() || config.tools.len() > 12 {
            return Err("project_tool_config_invalid");
        }
        let mut tools = BTreeMap::new();
        for tool in config.tools {
            if !slug(&tool.name)
                || !slug(&tool.remote_tool)
                || tool.description.trim().is_empty()
                || tool.description.len() > 200
                || tool.description.chars().any(char::is_control)
                || !tool.executable.is_absolute()
                || !tool.executable.is_file()
                || tool.arguments.len() > 16
                || tool
                    .arguments
                    .iter()
                    .any(|arg| arg.len() > 1024 || arg.chars().any(char::is_control))
                || tool.inputs.len() > 16
                || !tool.inputs.keys().all(|name| slug(name))
                || !(1..=10).contains(&tool.calls)
                || !(1..=30).contains(&tool.timeout_seconds)
                || tools.contains_key(&tool.name)
            {
                return Err("project_tool_config_invalid");
            }
            tools.insert(tool.name.clone(), tool);
        }
        Ok(Self {
            tools,
            use_count: Mutex::new(BTreeMap::new()),
        })
    }

    pub(super) fn describe(&self) -> Value {
        let budget = self.use_count.lock().ok();
        json!(self.tools.values().map(|tool| {
            let properties = tool.inputs.iter().map(|(name, field)| {
                (name, json!({"type":match field.kind { Kind::Boolean=>"boolean",Kind::Number=>"number",Kind::Integer=>"integer",Kind::Text=>"string" },
                    "required":field.required}))
            }).collect::<BTreeMap<_,_>>();
            let used = budget.as_ref().and_then(|rows| rows.get(&tool.name)).copied().unwrap_or(0);
            json!({"name":tool.name,"description":tool.description,"inputs":properties,
                "remaining_calls":tool.calls.saturating_sub(used),"timeout_seconds":tool.timeout_seconds})
        }).collect::<Vec<_>>())
    }

    pub(super) fn call(&self, name: &str, raw: &str) -> Value {
        let Some(tool) = self.tools.get(name) else {
            return json!({"status":"tool_not_approved"});
        };
        let values = serde_json::from_str::<Value>(raw);
        let Ok(values) = values else {
            return json!({"status":"tool_arguments_invalid"});
        };
        if raw.len() > 8192
            || values.as_object().is_none_or(|values| {
                values.keys().any(|key| !tool.inputs.contains_key(key))
                    || tool.inputs.iter().any(|(key, field)| {
                        values
                            .get(key)
                            .map_or(field.required, |value| !match field.kind {
                                Kind::Boolean => value.is_boolean(),
                                Kind::Number => value.is_number(),
                                Kind::Integer => value.is_i64() || value.is_u64(),
                                Kind::Text => value.as_str().is_some_and(|text| {
                                    text.len() <= 512 && !text.chars().any(char::is_control)
                                }),
                            })
                    })
            })
        {
            return json!({"status":"tool_arguments_invalid"});
        }
        let Ok(mut count) = self.use_count.lock() else {
            return json!({"status":"tool_unavailable"});
        };
        let used = count.entry(name.to_owned()).or_default();
        if *used >= tool.calls {
            return json!({"status":"tool_budget_exhausted"});
        }
        *used += 1;
        let remaining = tool.calls - *used;
        drop(count);
        let outcome = exchange(tool, values);
        match outcome {
            Ok(output) => {
                json!({"status":"ready","tool":name,"result":output,"remaining_calls":remaining})
            }
            Err(reason) => json!({"status":reason,"tool":name,"remaining_calls":remaining}),
        }
    }
}

fn frame(reader: &mut BufReader<impl Read>, expected: u64) -> Result<Value, &'static str> {
    let mut line = Vec::new();
    reader
        .take(MESSAGE_LIMIT + 1)
        .read_until(b'\n', &mut line)
        .map_err(|_| "tool_disconnected")?;
    if line.len() as u64 > MESSAGE_LIMIT {
        return Err("tool_response_too_large");
    }
    let value: Value = serde_json::from_slice(&line).map_err(|_| "tool_response_invalid")?;
    if value["jsonrpc"] != "2.0" || value["id"].as_u64() != Some(expected) {
        return Err("tool_response_invalid");
    }
    if value["error"].is_object() || value["result"]["isError"] == true {
        return Err("tool_execution_failed");
    }
    value.get("result").cloned().ok_or("tool_response_invalid")
}

fn exchange(tool: &Tool, values: Value) -> Result<Value, &'static str> {
    let mut child = Command::new(&tool.executable)
        .args(&tool.arguments)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .map_err(|_| "tool_start_failed")?;
    let mut writer = child.stdin.take().ok_or("tool_disconnected")?;
    let stdout = child.stdout.take().ok_or("tool_disconnected")?;
    let remote = tool.remote_tool.clone();
    let (send, receive) = mpsc::sync_channel(1);
    std::thread::spawn(move || {
        let outcome = (|| {
            let mut reader = BufReader::new(stdout);
            let mut write = |value: Value| {
                writeln!(writer, "{value}")
                    .and_then(|_| writer.flush())
                    .map_err(|_| "tool_disconnected")
            };
            write(
                json!({"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":"2024-11-05",
                "capabilities":{},"clientInfo":{"name":"Model-Maven","version":env!("CARGO_PKG_VERSION")}}}),
            )?;
            frame(&mut reader, 1)?;
            write(json!({"jsonrpc":"2.0","method":"notifications/initialized"}))?;
            write(
                json!({"jsonrpc":"2.0","id":2,"method":"tools/call","params":{"name":remote,"arguments":values}}),
            )?;
            frame(&mut reader, 2)
        })();
        let _ = send.send(outcome);
    });
    let outcome = receive
        .recv_timeout(Duration::from_secs(u64::from(tool.timeout_seconds)))
        .unwrap_or(Err("tool_timeout"));
    let _ = child.kill();
    let _ = child.wait();
    outcome
}
