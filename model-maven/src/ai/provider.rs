//! Scoped Codex app-server transport for backend-owned modeling turns.
use serde_json::{Value, json};
use std::{
    collections::VecDeque,
    io::{self, BufRead, BufReader, Write},
    path::Path,
    process::{Child, Command, Stdio},
    sync::mpsc::{self, Receiver, RecvTimeoutError},
    thread,
    time::{Duration, Instant},
};

const SERVER: &str = "model_maven_canvas";
const DISABLED_FEATURES: &[&str] = &[
    "shell_tool",
    "codex_hooks",
    "apps",
    "multi_agent",
    "multi_agent_v2",
    "remote_control",
];
const FRAME_LIMIT: usize = 2 * 1024 * 1024;

struct Session {
    child: Child,
    output: Receiver<Value>,
    events: VecDeque<Value>,
    sequence: u64,
    jsonrpc: bool,
}

impl Session {
    fn start(executable: &Path, directory: &Path, options: &[String]) -> io::Result<Self> {
        let mut command = Command::new(executable);
        command.args(["app-server", "--stdio"]).args(options);
        Self::start_command(command, directory, false)
    }

    fn start_command(mut command: Command, directory: &Path, jsonrpc: bool) -> io::Result<Self> {
        command
            .current_dir(directory)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null());
        #[cfg(target_os = "linux")]
        {
            use std::os::unix::process::CommandExt;
            let parent = std::process::id() as libc::pid_t;
            // Both system calls are safe in the child before exec. The parent check
            // closes the window between fork and registering the death signal.
            unsafe {
                command.pre_exec(move || {
                    if libc::prctl(libc::PR_SET_PDEATHSIG, libc::SIGTERM) != 0 {
                        return Err(io::Error::last_os_error());
                    }
                    if libc::getppid() != parent {
                        return Err(io::Error::from_raw_os_error(libc::ESRCH));
                    }
                    Ok(())
                });
            }
        }
        let mut child = command.spawn()?;
        let mut reader = BufReader::new(
            child
                .stdout
                .take()
                .ok_or_else(|| io::Error::other("stdout"))?,
        );
        let (send, output) = mpsc::sync_channel(32);
        thread::spawn(move || {
            use std::io::Read;
            loop {
                let mut line = Vec::new();
                let Ok(read) = reader
                    .by_ref()
                    .take(FRAME_LIMIT as u64 + 1)
                    .read_until(b'\n', &mut line)
                else {
                    break;
                };
                if read == 0 || read > FRAME_LIMIT {
                    break;
                }
                let Ok(frame) = serde_json::from_slice(&line) else {
                    break;
                };
                if send.send(frame).is_err() {
                    break;
                }
            }
        });
        Ok(Self {
            child,
            output,
            events: VecDeque::new(),
            sequence: 0,
            jsonrpc,
        })
    }

    fn send(&mut self, frame: &Value) -> Result<(), &'static str> {
        let input = self.child.stdin.as_mut().ok_or("provider_unavailable")?;
        serde_json::to_writer(&mut *input, frame).map_err(|_| "provider_unavailable")?;
        input.write_all(b"\n").map_err(|_| "provider_unavailable")
    }

    fn frame(
        &mut self,
        until: Instant,
        cancelled: &impl Fn() -> bool,
    ) -> Result<Value, &'static str> {
        loop {
            if cancelled() {
                return Err("cancelled");
            }
            let left = until
                .checked_duration_since(Instant::now())
                .ok_or("provider_timeout")?;
            match self
                .output
                .recv_timeout(left.min(Duration::from_millis(200)))
            {
                Ok(frame) => return Ok(frame),
                Err(RecvTimeoutError::Timeout) => {}
                Err(RecvTimeoutError::Disconnected) => return Err("provider_unavailable"),
            }
        }
    }

    fn reject_server_request(&mut self, frame: &Value) -> Result<(), &'static str> {
        self.send(&json!({"id":frame["id"],"error":{"code":-32601,"message":"Canvas tools use pre-approved grants."}}))
    }

    fn request(
        &mut self,
        method: &str,
        params: Value,
        until: Instant,
        cancelled: &impl Fn() -> bool,
    ) -> Result<Value, &'static str> {
        self.sequence += 1;
        let id = self.sequence;
        let mut frame = json!({"id":id,"method":method,"params":params});
        if self.jsonrpc { frame["jsonrpc"] = json!("2.0"); }
        self.send(&frame)?;
        loop {
            let frame = self.frame(until, cancelled)?;
            if frame["method"].is_string() && !frame["id"].is_null() {
                self.reject_server_request(&frame)?;
            } else if frame["id"] == id {
                return if frame["result"].is_object() {
                    Ok(frame["result"].clone())
                } else {
                    Err("provider_protocol_error")
                };
            } else if frame["method"].is_string() {
                if self.events.len() == 128 {
                    self.events.pop_front();
                }
                self.events.push_back(frame);
            }
        }
    }

    fn initialize(
        &mut self,
        until: Instant,
        cancelled: &impl Fn() -> bool,
    ) -> Result<(), &'static str> {
        self.request(
            "initialize",
            json!({"clientInfo":{"name":"model-maven","version":"1"},
            "capabilities":{"experimentalApi":true}}),
            until,
            cancelled,
        )?;
        self.send(&json!({"method":"initialized"}))
    }
}

#[path = "provider_ollama.rs"]
pub(super) mod ollama;

impl Drop for Session {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

fn overrides() -> Vec<String> {
    let mut args = Vec::new();
    for feature in DISABLED_FEATURES {
        args.extend(["-c".into(), format!("features.{feature}=false")]);
    }
    args.extend([
        "-c".into(),
        "web_search=\"disabled\"".into(),
        "-c".into(),
        "project_doc_max_bytes=0".into(),
    ]);
    args
}

fn configured<'a>(config: &'a Value) -> Result<&'a serde_json::Map<String, Value>, &'static str> {
    if config["features"]["shell_tool"] != false
        || config["features"]["codex_hooks"] != false
        || config["features"]["apps"] != false
        || config["features"]["multi_agent"] != false
        || config["features"]["multi_agent_v2"] != false
        || config["web_search"] != "disabled"
    {
        return Err("provider_permissions_rejected");
    }
    config["mcp_servers"]
        .as_object()
        .ok_or("provider_protocol_error")
}

pub(super) struct Turn<'a> {
    pub executable: &'a Path,
    pub directory: &'a Path,
    pub cli: &'a Path,
    pub profile: &'a str,
    pub model: Option<&'a str>,
    pub mcp_arguments: &'a [String],
    pub tools: &'a [String],
    pub intent: &'a str,
    pub instructions: &'a str,
    pub until: Instant,
}

pub(super) fn execute(
    turn: Turn<'_>,
    cancelled: impl Fn() -> bool,
    mut progress: impl FnMut(&str, Option<&str>),
) -> Result<String, &'static str> {
    let mut options = overrides();
    let cwd = turn
        .directory
        .to_str()
        .ok_or("invalid_provider_configuration")?;
    let cli = turn.cli.to_str().ok_or("invalid_provider_configuration")?;
    progress("provider_discovery", None);
    {
        let mut probe = Session::start(turn.executable, turn.directory, &options)
            .map_err(|_| "provider_unavailable")?;
        probe.initialize(turn.until, &cancelled)?;
        let configuration =
            probe.request("config/read", json!({"cwd":cwd}), turn.until, &cancelled)?;
        for name in configured(&configuration["config"])?.keys() {
            if name == SERVER
                || name.is_empty()
                || !name
                    .bytes()
                    .all(|ch| ch.is_ascii_alphanumeric() || b"_-".contains(&ch))
            {
                return Err("provider_permissions_rejected");
            }
            options.extend(["-c".into(), format!("mcp_servers.{name}.enabled=false")]);
        }
    }
    for (field, value) in [
        ("enabled", json!(true)),
        ("command", json!(cli)),
        ("args", json!(turn.mcp_arguments)),
        ("cwd", json!(cwd)),
        ("required", json!(true)),
        ("default_tools_approval_mode", json!("approve")),
        ("enabled_tools", json!(turn.tools)),
    ] {
        options.extend(["-c".into(), format!("mcp_servers.{SERVER}.{field}={value}")]);
    }
    let mut session = Session::start(turn.executable, turn.directory, &options)
        .map_err(|_| "provider_unavailable")?;
    session.initialize(turn.until, &cancelled)?;
    let reply = session.request("config/read", json!({"cwd":cwd}), turn.until, &cancelled)?;
    let servers = configured(&reply["config"])?;
    let own = servers.get(SERVER).ok_or("provider_permissions_rejected")?;
    if servers
        .iter()
        .any(|(name, item)| name != SERVER && item["enabled"] != false)
        || own["command"] != cli
        || own["cwd"] != cwd
        || own["args"] != json!(turn.mcp_arguments)
        || own["enabled"] != true
        || own["default_tools_approval_mode"] != "approve"
        || !own["url"].is_null()
        || !own["env"].is_null()
        || !own["env_vars"].is_null()
    {
        return Err("provider_permissions_rejected");
    }
    let mut thread_parameters = json!({
        "cwd":cwd,"permissions":turn.profile,"approvalPolicy":"never","ephemeral":true,
        "environments":[],"runtimeWorkspaceRoots":[],
        "config":{
            format!("permissions.{}.filesystem",turn.profile):{":minimal":"read"},
            format!("permissions.{}.network.enabled",turn.profile):false,
            "default_permissions":turn.profile,"features.goals":false,"features.memories":false,
            "features.default_mode_request_user_input":false
        },
        "developerInstructions":turn.instructions
    });
    if let Some(model) = turn.model {
        thread_parameters["model"] = json!(model);
    }
    let thread = session.request("thread/start", thread_parameters, turn.until, &cancelled)?;
    if thread["cwd"] != cwd
        || thread["approvalPolicy"] != "never"
        || thread["sandbox"]["type"] != "readOnly"
        || thread["sandbox"]["networkAccess"] != false
        || thread["activePermissionProfile"]["id"] != turn.profile
        || !thread["activePermissionProfile"]["extends"].is_null()
    {
        return Err("provider_permissions_rejected");
    }
    let thread_id = thread["thread"]["id"]
        .as_str()
        .ok_or("provider_protocol_error")?;
    let status = session.request(
        "mcpServerStatus/list",
        json!({"threadId":thread_id}),
        turn.until,
        &cancelled,
    )?;
    let mut listed = false;
    for server in status["data"].as_array().ok_or("provider_protocol_error")? {
        let tools = server["tools"]
            .as_object()
            .ok_or("provider_protocol_error")?;
        if server["name"] == SERVER {
            listed = tools.len() == turn.tools.len()
                && turn.tools.iter().all(|name| tools.contains_key(name));
        } else if !tools.is_empty() {
            return Err("provider_permissions_rejected");
        }
    }
    if !listed {
        return Err("tools_unavailable");
    }
    progress("model_running", None);
    let started = session.request(
        "turn/start",
        json!({"threadId":thread_id,
        "environments":[],"input":[{"type":"text","text":turn.intent,"text_elements":[]}]}),
        turn.until,
        &cancelled,
    )?;
    let turn_id = started["turn"]["id"]
        .as_str()
        .ok_or("provider_protocol_error")?;
    let mut message = String::new();
    loop {
        let frame = match session.events.pop_front() {
            Some(event) => event,
            None => session.frame(turn.until, &cancelled)?,
        };
        if frame["method"].is_string() && !frame["id"].is_null() {
            session.reject_server_request(&frame)?;
            continue;
        }
        let params = &frame["params"];
        if params["threadId"] != thread_id {
            continue;
        }
        match frame["method"].as_str() {
            Some("item/agentMessage/delta") if params["turnId"] == turn_id => {
                if let Some(delta) = params["delta"].as_str() {
                    let remaining = 12_000usize.saturating_sub(message.len());
                    if remaining > 0 {
                        let mut end = delta.len().min(remaining);
                        while !delta.is_char_boundary(end) {
                            end -= 1;
                        }
                        message.push_str(&delta[..end]);
                    }
                }
            }
            Some("item/started")
                if params["turnId"] == turn_id
                    && params["item"]["type"] == "mcpToolCall"
                    && params["item"]["server"] == SERVER =>
            {
                let tool = params["item"]["tool"]
                    .as_str()
                    .filter(|name| turn.tools.iter().any(|item| item == name));
                if let Some(tool) = tool {
                    progress("tool_running", Some(tool));
                }
            }
            Some("turn/completed") if params["turn"]["id"] == turn_id => {
                return if params["turn"]["status"] == "completed" {
                    Ok(message)
                } else {
                    Err("provider_turn_failed")
                };
            }
            _ => {}
        }
    }
}
