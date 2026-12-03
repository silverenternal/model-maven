//! Public project-scoped API shared by JSON CLI and MCP clients.
use crate::{
    cli::{AgentCommand, Cli},
    domain::Report,
    workspace_api::{Request, Workspace},
};
use catalog::{Access, TOOLS, Tool};
use serde::Serialize;
use serde_json::{Value, json};
use std::{
    io::{self, BufRead, Read, Write},
    path::Path,
    process::ExitCode,
};

mod catalog;
mod grants;
mod mcp;

const API_VERSION: u32 = 1;
const MESSAGE_LIMIT: usize = 1024 * 1024;
const PROJECT_RESOURCE: &str = "maven://workspace/snapshot";
const CONTRACT_RESOURCE: &str = "maven://contracts/graph-v1";
const CAPABILITIES_RESOURCE: &str = "maven://workspace/capabilities";
const TASKS_RESOURCE: &str = "maven://workspace/tasks";
const DELIVERY_RESOURCE: &str = "maven://workspace/delivery";
const GRAPH_CONTRACT: &str = include_str!("../docs/contracts/graph-topology-plan-v1.md");

#[derive(Serialize)]
struct Reply {
    api_version: u32,
    #[serde(flatten)]
    report: Report,
}

impl From<Report> for Reply {
    fn from(report: Report) -> Self {
        Self {
            api_version: API_VERSION,
            report,
        }
    }
}

struct Session {
    workspace: Workspace,
    grant: Option<String>,
}

impl Session {
    fn open(cli: &Cli, project: Option<&Path>, grant: Option<&str>) -> io::Result<Self> {
        let current = std::env::current_dir()?;
        Ok(Self {
            workspace: Workspace::open(project.unwrap_or(&current), cli)?,
            grant: grant.map(str::to_owned),
        })
    }

    fn grant(&self) -> Option<grants::Grant> {
        self.grant
            .as_deref()
            .and_then(|id| grants::inspect(&self.workspace, id).ok())
    }

    fn available(tool: &Tool, grant: Option<&grants::Grant>) -> bool {
        tool.access == Access::Read || grant.is_some_and(|grant| grant.permits(tool))
    }

    fn capabilities(&self) -> Report {
        let snapshot = self.workspace.request(Request::Snapshot);
        if !snapshot.success() {
            return snapshot;
        }
        let grant = self.grant();
        let tools = TOOLS
            .iter()
            .map(|tool| {
                let mut descriptor = tool.definition();
                descriptor["available"] = json!(Self::available(tool, grant.as_ref()));
                descriptor
            })
            .collect::<Vec<_>>();
        Report::ok(
            "agent_capabilities",
            json!({
                "api_version":API_VERSION,
                "project_id":snapshot.data["project_id"],
                "revision":snapshot.data["revision"],
                "transport":["mcp-stdio", "json-cli"],
                "grant":grant.map(|grant| grant.describe()),
                "tools":tools,
            }),
        )
    }

    fn call(&self, name: &str, args: Value) -> Report {
        let Some(tool) = TOOLS.iter().find(|tool| tool.name == name) else {
            return Report::error(
                "agent_api",
                "AGENT_TOOL_UNKNOWN",
                "Unknown Model Maven tool.",
                "Call maven_capabilities for the public tool catalog.",
            );
        };
        if tool.access != Access::Read && self.grant.is_none() {
            return Report::error(
                "agent_api",
                "AGENT_GRANT_REQUIRED",
                format!("This tool requires {} access.", tool.access.label()),
                "",
            );
        }
        let Value::Object(mut fields) = args else {
            return invalid_request("Tool arguments must be a JSON object.");
        };
        let invocation = if tool.requires_invocation() {
            match fields.remove("invocation_id") {
                Some(Value::String(id)) => Some(id),
                _ => return invalid_request("An invocation_id is required for this action."),
            }
        } else {
            None
        };
        match tool.action {
            "capabilities" if fields.is_empty() => self.capabilities(),
            "capabilities" => invalid_request("This tool takes no arguments."),
            "graph_contract" if fields.is_empty() => Report::ok(
                "agent_graph_contract",
                json!({
                    "uri":CONTRACT_RESOURCE,"schema":1,"format":"markdown","text":GRAPH_CONTRACT,
                }),
            ),
            "graph_contract" => invalid_request("This tool takes no arguments."),
            "knowledge_scope" if fields.is_empty() => self.knowledge_scope(tool),
            "knowledge_scope" => invalid_request("This tool takes no arguments."),
            "invocation_status" => {
                let Some(Value::String(id)) = fields.remove("invocation_id") else {
                    return invalid_request("Select an invocation_id.");
                };
                if !fields.is_empty() {
                    return invalid_request("Only invocation_id is accepted.");
                }
                let Some(grant) = self.grant.as_deref() else {
                    return Report::error(
                        "agent_api",
                        "AGENT_GRANT_REQUIRED",
                        "Invocation receipts belong to the connected grant.",
                        "",
                    );
                };
                grants::invocation_status(&self.workspace, grant, &id)
            }
            "training_review" => {
                let (Some(Value::String(name)), Some(Value::Object(parameters))) =
                    (fields.remove("tool"), fields.remove("parameters"))
                else {
                    return invalid_request("Select a training tool and its exact parameters.");
                };
                let Some(target) = TOOLS.iter().find(|target| {
                    target.name == name
                        && target.requires_execution_plan()
                        && target.action != "training.start"
                }) else {
                    return invalid_request("Select a resume, evaluation or export operation.");
                };
                if !fields.is_empty() {
                    return invalid_request("Only tool and parameters are accepted.");
                }
                let payload = Value::Object(parameters);
                match self.decode(target, payload.clone()) {
                    Ok(_) => Report::ok(
                        "agent_training_review",
                        json!({"tool":name,"parameters":payload,"execution_plan":grants::approval(target, &payload)}),
                    ),
                    Err(error) => invalid_request(error),
                }
            }
            "events" => {
                let Some(after) = fields
                    .remove("after")
                    .and_then(|value| value.as_u64())
                    .filter(|_| fields.is_empty())
                else {
                    return invalid_request("Pass a nonnegative integer after cursor.");
                };
                match self.workspace.events(after) {
                    Ok(events) => Report::ok("agent_events", events),
                    Err(error) => Report::error(
                        "agent_events",
                        "WORKSPACE_OPERATION_FAILED",
                        error.to_string(),
                        "",
                    ),
                }
            }
            _ => {
                let payload = Value::Object(fields);
                match self.decode(tool, payload.clone()) {
                    Ok(request) => self.dispatch(tool, invocation.as_deref(), &payload, request),
                    Err(error) => invalid_request(error),
                }
            }
        }
    }

    fn decode(&self, tool: &Tool, mut payload: Value) -> Result<Request, String> {
        if payload.get("action").is_some() {
            return Err("Use the named tool to select an operation.".into());
        }
        if let Some((domain, kind)) = tool.action.split_once('.') {
            if payload.get("kind").is_some() {
                return Err("Do not override the named tool action.".into());
            }
            let mut action = json!({"action":domain});
            if matches!(domain, "decisions" | "experiences") {
                let fields = payload
                    .as_object_mut()
                    .expect("tool parameters are a JSON object");
                if let Some(base) = fields.remove("base") {
                    action["base"] = base;
                }
                if domain == "decisions"
                    && let Some(id) = fields.remove("id")
                {
                    action["id"] = id;
                }
                if kind == "preview_share" && fields.contains_key("confirmation") {
                    return Err("Use the authorized publication tool to confirm.".into());
                }
            }
            payload["kind"] = json!(if kind == "preview_share" {
                "share"
            } else {
                kind
            });
            action["operation"] = payload;
            payload = action;
            if domain == "training"
                && kind == "resume"
                && payload["operation"]["allow_state_reset"] == true
            {
                return Err("Review training state resets in the workbench.".into());
            }
        } else {
            payload["action"] = json!(tool.action);
        }
        serde_json::from_value(payload).map_err(|error| error.to_string())
    }

    fn dispatch(
        &self,
        tool: &Tool,
        invocation: Option<&str>,
        payload: &Value,
        request: Request,
    ) -> Report {
        if tool.access == Access::Read {
            if tool.action == "task_status"
                && self
                    .grant()
                    .is_some_and(|grant| !grant.allows_task(&payload["id"]))
            {
                return Report::error(
                    "agent_api",
                    "AGENT_SCOPE_DENIED",
                    "The task is outside the granted scope.",
                    "",
                );
            }
            let mut report = self.workspace.request(request);
            if tool.action == "task_status" && report.success() {
                report.data = json!({"task":report.data["task"],"status":report.data["status"],
                    "stage":report.data["canvas_stage"],"graph_identity":report.data["canvas_graph"],
                    "approved_checks":report.data["approved_checks"],"external_review":report.data["external_review"]});
            }
            if tool.action == "ai_tasks"
                && let Some(grant) = self.grant()
                && let Some(tasks) = report.data["journal"]["tasks"].as_array_mut()
            {
                tasks.retain(|task| grant.allows_task(&task["id"]));
                if !grant.allows_task(&report.data["journal"]["active"]) {
                    report.data["journal"]["active"] = Value::Null;
                }
            }
            return report;
        }
        let token = self
            .grant
            .as_deref()
            .expect("granted action requires a token");
        let Some(invocation) = invocation else {
            return match grants::check(&self.workspace, token, tool, payload) {
                Ok(()) if tool.access == Access::Knowledge => {
                    self.read_scoped_knowledge(token, tool, payload, request)
                }
                Ok(()) => self.workspace.request(request),
                Err(report) => report,
            };
        };
        match grants::reserve(&self.workspace, token, tool, invocation, payload) {
            Ok(grants::Reservation::Execute { receipt, seconds }) => {
                let report = if tool.access == Access::Knowledge {
                    self.read_scoped_knowledge(token, tool, payload, request)
                } else {
                    self.workspace.within_timeout(seconds).request(request)
                };
                match grants::complete(&receipt, &report)
                    .and_then(|_| grants::bind_started_run(&self.workspace, token, tool, &report))
                {
                    Ok(()) => report,
                    Err(_) => Report::error(
                        "agent_api",
                        "AGENT_RECEIPT_UNAVAILABLE",
                        "The invocation finished but its replay receipt could not be saved.",
                        "Inspect task or project state before retrying.",
                    ),
                }
            }
            Ok(grants::Reservation::Replayed(report)) => {
                let _ = grants::bind_started_run(&self.workspace, token, tool, &report);
                report
            }
            Err(report) => report,
        }
    }

    fn knowledge_scope(&self, tool: &Tool) -> Report {
        let id = self
            .grant
            .as_deref()
            .expect("knowledge scope requires a grant");
        if let Err(report) = grants::check(&self.workspace, id, tool, &Value::Null) {
            return report;
        }
        let Some(grant) = self.grant() else {
            return source_denied();
        };
        let state = self.workspace.request(Request::AiSettings);
        if !state.success() {
            return state;
        }
        let scope = &state.data["knowledge"];
        let allowed = scope["sources"]
            .as_array()
            .into_iter()
            .flatten()
            .filter(|label| grant.contains_source(label))
            .collect::<Vec<_>>();
        let load = serde_json::from_value::<Request>(json!({
            "action":"knowledge","operation":"capabilities","parameters":{},
        }))
        .expect("known knowledge capability action");
        let readiness = self.workspace.request(load);
        let mut details = readiness.data["result"].clone();
        if let Some(groups) = details["source_groups"].as_array_mut() {
            groups.retain(|group| grant.contains_source(&group["label"]));
        }
        Report::ok(
            "agent_knowledge_scope",
            json!({"status":scope["status"],"snapshot":scope["snapshot_id"],"sources":allowed,
                "availability":if readiness.success() {"observed"} else {"unavailable"},
                "capabilities":details}),
        )
    }

    fn read_scoped_knowledge(
        &self,
        token: &str,
        tool: &Tool,
        payload: &Value,
        request: Request,
    ) -> Report {
        let Ok(grant) = grants::inspect(&self.workspace, token) else {
            return source_denied();
        };
        if !within_sources(&grant, payload) {
            return source_denied();
        }
        if matches!(tool.action, "experiences.inspect" | "experiences.adapt")
            && payload["evidence"]["mode"] == "exact_record"
        {
            let Some(hit) = payload["evidence"]["evidence"]
                .as_array()
                .and_then(|hits| hits.iter().find(|hit| hit["id"] == payload["citation"]))
            else {
                return source_denied();
            };
            let resolve = serde_json::from_value::<Request>(json!({
                "action":"experiences","base":payload["base"],"operation":{
                    "kind":"resolve","record":hit["record_id"],"document":hit["exact_document"],
                },
            }));
            let Ok(resolve) = resolve else {
                return source_denied();
            };
            let live = self.workspace.request(resolve);
            if !live.success() {
                return live;
            }
            if !within_sources(&grant, &live.data) {
                return source_denied();
            }
        }
        if matches!(tool.action, "decisions.run" | "decisions.collect") {
            let list = serde_json::from_value::<Request>(json!({
                "action":"decisions","base":payload["base"],"id":payload["id"],"operation":{"kind":"read"}
            })).expect("checked request fields");
            let report = self.workspace.request(list);
            if !report.success() {
                return report;
            }
            if !report.data["decisions"].as_array().is_some_and(|rows| {
                rows.iter().any(|row| {
                    row["id"] == payload["decision"]
                        && row["version"] == payload["version"]
                        && within_sources(&grant, row)
                })
            }) {
                return source_denied();
            }
        }
        if tool.action == "cite_contract" {
            let (Some(id), Some(job)) = (payload["id"].as_str(), payload["job"].as_str()) else {
                return source_denied();
            };
            let observed = self.workspace.request(Request::TaskEvidence {
                id: id.into(),
                job: Some(job.into()),
            });
            let quoted = observed.data["result"]["evidence"]
                .as_array()
                .into_iter()
                .flatten()
                .any(|hit| {
                    hit["id"] == payload["evidence"]
                        && grant.contains_source(&hit["source_category"])
                });
            if !quoted {
                return source_denied();
            }
        }
        let mut observed = self.workspace.request(request);
        if tool.action == "decisions.read"
            && let Some(decisions) = observed.data["decisions"].as_array_mut()
        {
            decisions.retain(|row| within_sources(&grant, row));
        }
        if tool.action == "task_evidence"
            && observed.data["result"]["evidence"]
                .as_array()
                .is_some_and(|hits| {
                    hits.iter()
                        .any(|hit| !grant.contains_source(&hit["source_category"]))
                })
        {
            return source_denied();
        }
        if matches!(
            tool.action,
            "experiences.search"
                | "experiences.resolve"
                | "experiences.inspect"
                | "experiences.adapt"
        ) && observed.success()
            && !within_sources(&grant, &observed.data)
        {
            return source_denied();
        }
        observed
    }
}

fn within_sources(grant: &grants::Grant, value: &Value) -> bool {
    match value {
        Value::Object(fields) => {
            fields
                .get("source_category")
                .is_none_or(|label| grant.contains_source(label))
                && fields.values().all(|child| within_sources(grant, child))
        }
        Value::Array(items) => items.iter().all(|child| within_sources(grant, child)),
        _ => true,
    }
}

fn source_denied() -> Report {
    Report::error(
        "agent_api",
        "AGENT_KNOWLEDGE_SCOPE_DENIED",
        "The evidence is outside the granted NewEra sources.",
        "Search using maven_knowledge_scope first.",
    )
}

fn invalid_request(message: impl ToString) -> Report {
    Report::error(
        "agent_api",
        "AGENT_REQUEST_INVALID",
        message.to_string(),
        "Check the named tool's inputSchema.",
    )
}

fn args_from_stdin() -> Result<Value, Report> {
    let mut bytes = Vec::new();
    io::stdin()
        .take((MESSAGE_LIMIT + 1) as u64)
        .read_to_end(&mut bytes)
        .map_err(invalid_request)?;
    if bytes.len() > MESSAGE_LIMIT {
        return Err(invalid_request("Tool arguments exceed 1 MiB."));
    }
    serde_json::from_slice(&bytes).map_err(invalid_request)
}

pub(crate) fn command(cli: &Cli, command: &AgentCommand) -> ExitCode {
    let (project, grant) = match command {
        AgentCommand::Describe { project, grant } | AgentCommand::Call { project, grant, .. } => {
            (project, grant.as_deref())
        }
        AgentCommand::Authorize { project, .. } | AgentCommand::Revoke { project, .. } => {
            (project, None)
        }
    };
    let report = match Session::open(cli, project.as_deref(), grant) {
        Ok(session) => match command {
            AgentCommand::Describe { .. } => session.capabilities(),
            AgentCommand::Call { tool, .. } => args_from_stdin()
                .map(|args| session.call(tool, args))
                .unwrap_or_else(|report| report),
            AgentCommand::Authorize {
                allow,
                seconds,
                checks,
                task,
                source,
                library,
                delivery_plan,
                publication_plan,
                execution_plan,
                run,
                ..
            } => {
                let request = grants::Authority {
                    allow,
                    seconds: *seconds,
                    checks: *checks,
                    task: task.as_deref(),
                    sources: source,
                    libraries: library,
                    delivery_plan: delivery_plan.as_deref(),
                    publication_plan: publication_plan.as_deref(),
                    execution_plan: execution_plan.as_deref(),
                    runs: run,
                };
                authorization_report(grants::authorize(&session.workspace, request))
            }
            AgentCommand::Revoke { id, .. } => {
                authorization_report(grants::revoke(&session.workspace, id))
            }
        },
        Err(error) => Report::error("agent_api", "PROJECT_UNAVAILABLE", error.to_string(), ""),
    };
    let code = report.exit_code();
    let mut stdout = io::stdout().lock();
    if serde_json::to_writer(&mut stdout, &Reply::from(report)).is_err()
        || stdout.write_all(b"\n").is_err()
    {
        return ExitCode::FAILURE;
    }
    ExitCode::from(code as u8)
}

fn authorization_report(result: io::Result<Value>) -> Report {
    match result {
        Ok(value) => Report::ok("agent_authorization", value),
        Err(error) => Report::error(
            "agent_authorization",
            "AGENT_GRANT_UNAVAILABLE",
            error.to_string(),
            "",
        ),
    }
}

pub(crate) fn authorize_task(
    workspace: &Workspace,
    task: &str,
    seconds: u32,
    checks: u32,
    sources: &[String],
) -> Report {
    if !(30..=3600).contains(&seconds) || checks > 32 {
        return invalid_request("Choose a lifetime from 30 to 3600 seconds and at most 32 checks.");
    }
    let mut tools = vec!["maven_propose"];
    if checks > 0 {
        tools.extend([
            "maven_preview_data",
            "maven_capture_batch",
            "maven_latest_capture",
            "maven_check_task_candidate",
            "maven_task_candidate_checks",
            "maven_measure_experiment",
        ]);
    }
    if !sources.is_empty() {
        let state = workspace.request(Request::AiSettings);
        if !state.data["knowledge"]["sources"]
            .as_array()
            .is_some_and(|allowed| {
                sources
                    .iter()
                    .all(|source| allowed.iter().any(|label| label == source))
            })
        {
            return source_denied();
        }
        tools.extend([
            "maven_knowledge_scope",
            "maven_start_evidence",
            "maven_task_evidence",
            "maven_cite_contract",
            "maven_control_evidence",
            "maven_decision_list",
            "maven_decision_save",
        ]);
    }
    let allowed = tools
        .iter()
        .map(|tool| (*tool).to_owned())
        .collect::<Vec<_>>();
    let scope = grants::Authority {
        allow: &allowed,
        seconds,
        checks,
        task: Some(task),
        sources,
        libraries: &[],
        delivery_plan: None,
        publication_plan: None,
        execution_plan: None,
        runs: &[],
    };
    authorization_report(grants::authorize(workspace, scope).map(|mut grant| {
        if let Some(id) = grant["grant"].as_str() {
            grant["connection"] = workspace.agent_connection(Some(id), &tools);
        }
        grant
    }))
}

pub(crate) fn revoke_task(workspace: &Workspace, grant: &str) -> Report {
    authorization_report(grants::revoke(workspace, grant))
}

pub(crate) fn launch_codex(
    cli: &Cli,
    project: Option<&Path>,
    grant: Option<&str>,
    args: &[std::ffi::OsString],
) -> io::Result<ExitCode> {
    let directory = project.unwrap_or(Path::new("."));
    let workspace = Workspace::open(directory, cli)?;
    if let Some(id) = grant && !grants::inspect(&workspace, id)?.live() {
        return Err(io::Error::new(io::ErrorKind::PermissionDenied, "The project grant expired or was revoked"));
    }
    let server = workspace.mcp_server_config(grant);
    let env = server["env"]
        .as_object().expect("server environment is a map").iter()
        .map(|(name, value)| format!("{name} = {value}"))
        .collect::<Vec<_>>().join(", ");
    let config = format!(
        "mcp_servers.model_maven={{command={},args={},env={{{env}}},enabled=true}}",
        server["command"], server["args"]
    );
    let executable = std::env::var_os("MODEL_MAVEN_CODEX").unwrap_or_else(|| "codex".into());
    let mut child = std::process::Command::new(executable);
    child.current_dir(directory).arg("-c").arg(config).args(args);
    #[cfg(unix)]
    {
        use std::os::unix::process::CommandExt;
        Err(child.exec())
    }
    #[cfg(not(unix))]
    {
        Ok(ExitCode::from(child.status()?.code().unwrap_or(1) as u8))
    }
}

pub(crate) fn serve(cli: &Cli, project: Option<&Path>, grant: Option<&str>) -> io::Result<()> {
    let session = Session::open(cli, project, grant)?;
    let _ = session.workspace.ensure_local_knowledge(true);
    mcp::serve(&session, io::stdin().lock(), io::stdout().lock())
}
