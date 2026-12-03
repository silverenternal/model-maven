//! Owner-issued scope and replay receipts for public tool invocations.
use super::{catalog::Tool, *};
use crate::workspace_api::{lock, read, sha};
use serde::Deserialize;
use std::{
    collections::BTreeMap,
    path::PathBuf,
    time::{SystemTime, UNIX_EPOCH},
};

const STATE_LIMIT: usize = 4 * 1024 * 1024;
const MAX_INVOCATIONS: usize = 128;

#[derive(Deserialize, Serialize)]
pub(super) struct Grant {
    version: u32,
    project: String,
    tools: Vec<String>,
    expires: u64,
    remaining_checks: u32,
    task: Option<String>,
    sources: Vec<String>,
    libraries: Vec<String>,
    delivery_plan: Option<String>,
    #[serde(default)]
    publication_plan: Option<String>,
    #[serde(default)]
    execution_plan: Option<String>,
    #[serde(default)]
    runs: Vec<String>,
    revoked: bool,
    invocations: BTreeMap<String, String>,
}

pub(super) struct Authority<'a> {
    pub(super) allow: &'a [String],
    pub(super) seconds: u32,
    pub(super) checks: u32,
    pub(super) task: Option<&'a str>,
    pub(super) sources: &'a [String],
    pub(super) libraries: &'a [String],
    pub(super) delivery_plan: Option<&'a str>,
    pub(super) publication_plan: Option<&'a str>,
    pub(super) execution_plan: Option<&'a str>,
    pub(super) runs: &'a [String],
}

struct Stored {
    directory: PathBuf,
    path: PathBuf,
    grant: Grant,
}

pub(super) enum Reservation {
    Execute { receipt: PathBuf, seconds: u64 },
    Replayed(Report),
}

fn invalid(message: &str) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidInput, message)
}

fn unix_seconds() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .expect("supported clock")
        .as_secs()
}

fn hex_id(value: &str, length: usize) -> bool {
    value.len() == length
        && value
            .bytes()
            .all(|byte| byte.is_ascii_digit() || matches!(byte, b'a'..=b'f'))
}

fn invocation_id(value: &str) -> bool {
    (1..=96).contains(&value.len())
        && value
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_'))
}

pub(super) fn approval(tool: &Tool, args: &Value) -> String {
    let mut canonical = json!([tool.name, args]);
    canonical.sort_all_objects();
    sha(&serde_json::to_vec(&canonical).expect("JSON serialization"))
}

fn store(path: &Path, value: &impl Serialize) -> io::Result<()> {
    let bytes = serde_json::to_vec(value)?;
    if bytes.len() > STATE_LIMIT {
        return Err(invalid("Agent state exceeds its size limit"));
    }
    let directory = path.parent().expect("project agent state");
    let mut temporary = tempfile::NamedTempFile::new_in(directory)?;
    temporary.write_all(&bytes)?;
    temporary.as_file().sync_all()?;
    temporary.persist(path).map_err(|error| error.error)?;
    crate::adapters::sync_directory(directory)
}

fn read_grant(workspace: &Workspace, id: &str) -> io::Result<Stored> {
    if !hex_id(id, 32) {
        return Err(invalid("Invalid local agent grant"));
    }
    let directory = workspace
        .agent_directory(false)?
        .ok_or_else(|| invalid("Unknown local agent grant"))?;
    let path = directory.join(format!("{id}.json"));
    let raw = read(&path, STATE_LIMIT)?.ok_or_else(|| invalid("Unknown local agent grant"))?;
    let grant: Grant = serde_json::from_slice(&raw)?;
    if grant.version != API_VERSION || grant.project != workspace.project_id() {
        return Err(invalid(
            "The grant belongs to another API version or project",
        ));
    }
    Ok(Stored {
        directory,
        path,
        grant,
    })
}

fn failure(code: &str, message: impl Into<String>) -> Report {
    Report::error(
        "agent_authorization",
        code,
        message,
        "Review the local tool authorization.",
    )
}

impl Grant {
    pub(super) fn allows_task(&self, id: &Value) -> bool {
        self.task.as_ref().is_none_or(|task| id == task)
    }

    pub(super) fn contains_source(&self, label: &Value) -> bool {
        self.sources.iter().any(|source| label == source)
    }
    pub(super) fn permits(&self, tool: &Tool) -> bool {
        self.live() && self.tools.iter().any(|name| name == tool.name)
    }

    pub(super) fn live(&self) -> bool {
        !self.revoked && self.expires > unix_seconds()
    }

    fn validate(&self, tool: &Tool, args: &Value) -> Result<(), Report> {
        if !self.live() {
            return Err(failure(
                "AGENT_GRANT_EXPIRED",
                "The local grant expired or was revoked.",
            ));
        }
        if !self.permits(tool) {
            return Err(failure(
                "AGENT_SCOPE_DENIED",
                "The tool is outside the granted scope.",
            ));
        }
        if let Some(target) = args.get("id").or_else(|| args.get("task"))
            && !self.allows_task(target)
        {
            return Err(failure(
                "AGENT_SCOPE_DENIED",
                "The task is outside the granted scope.",
            ));
        }
        if tool.action == "catalog"
            && !self
                .libraries
                .iter()
                .any(|library| args["library"] == *library)
        {
            return Err(failure(
                "AGENT_SCOPE_DENIED",
                "The Python library is outside the granted scope.",
            ));
        }
        if tool.action == "start_evidence"
            && !args["sources"].as_array().is_some_and(|sources| {
                !sources.is_empty()
                    && sources
                        .iter()
                        .all(|source| self.sources.iter().any(|name| source == name))
            })
        {
            return Err(failure(
                "AGENT_SCOPE_DENIED",
                "Select sources from the granted knowledge scope.",
            ));
        }
        if tool.action == "confirm_delivery"
            && args["plan"].as_str() != self.delivery_plan.as_deref()
        {
            return Err(failure(
                "AGENT_SCOPE_DENIED",
                "Delivery requires the exact approved plan.",
            ));
        }
        if tool.access == Access::Publication
            && args["confirmation"].as_str() != self.publication_plan.as_deref()
        {
            return Err(failure(
                "AGENT_SCOPE_DENIED",
                "Publication requires the exact approved NewEra plan.",
            ));
        }
        if tool.access == Access::Training {
            let in_scope = |run: &Value| self.runs.iter().any(|allowed| run == allowed);
            let scoped = match tool.action {
                "training.start" => in_scope(&args["settings"]["request_id"]),
                "training.compare" => in_scope(&args["left"]) && in_scope(&args["right"]),
                _ => in_scope(&args["run"]),
            };
            if !scoped {
                return Err(failure(
                    "AGENT_SCOPE_DENIED",
                    "The run is outside the granted scope.",
                ));
            }
        }
        if tool.requires_execution_plan() {
            let valid = match tool.action {
                "training.start" => self.execution_plan.as_deref() == args["revision"].as_str(),
                _ => self.execution_plan.as_deref() == Some(&approval(tool, args)),
            };
            if !valid {
                return Err(failure(
                    "AGENT_SCOPE_DENIED",
                    "Training execution requires the exact approved plan.",
                ));
            }
        }
        Ok(())
    }

    pub(super) fn describe(&self) -> Value {
        json!({"active": self.live(),"expires_at":self.expires,"remaining_checks":self.remaining_checks,
            "task":self.task,"sources":self.sources,"libraries":self.libraries,"runs":self.runs})
    }
}

pub(super) fn inspect(workspace: &Workspace, id: &str) -> io::Result<Grant> {
    read_grant(workspace, id).map(|record| record.grant)
}

pub(super) fn authorize(workspace: &Workspace, request: Authority<'_>) -> io::Result<Value> {
    let tools = request
        .allow
        .iter()
        .map(|name| {
            TOOLS
                .iter()
                .find(|tool| tool.name == name && tool.access != Access::Read)
                .ok_or_else(|| invalid("Choose an available grantable tool from agent describe"))
        })
        .collect::<io::Result<Vec<_>>>()?;
    if tools.iter().any(|tool| tool.spends_check()) && request.checks == 0 {
        return Err(invalid("Execution tools require a nonzero check budget"));
    }
    if tools.iter().any(|tool| tool.access == Access::Delivery)
        && !request.delivery_plan.is_some_and(|plan| hex_id(plan, 64))
    {
        return Err(invalid("Delivery tools require the preview plan SHA-256"));
    }
    if tools.iter().any(|tool| tool.access == Access::Publication)
        && !(request.task.is_some()
            && request
                .publication_plan
                .is_some_and(|plan| hex_id(plan, 64)))
    {
        return Err(invalid(
            "Publication requires the exact preview SHA-256 and its task ID.",
        ));
    }
    if tools.iter().any(|tool| tool.access == Access::Training)
        && (request.runs.is_empty() || request.runs.iter().any(|run| !invocation_id(run)))
    {
        return Err(invalid("Training tools require explicit allowed run IDs."));
    }
    if tools.iter().any(|tool| tool.requires_execution_plan())
        && !request.execution_plan.is_some_and(|plan| hex_id(plan, 64))
    {
        return Err(invalid(
            "Training execution tools require the preview plan SHA-256.",
        ));
    }
    if tools.iter().any(|tool| tool.action == "catalog") && request.libraries.is_empty() {
        return Err(invalid("Catalog tools require an explicit allowed library"));
    }
    if tools.iter().any(|tool| tool.access == Access::Knowledge) && request.sources.is_empty() {
        return Err(invalid(
            "NewEra tools require explicit allowed source labels",
        ));
    }
    if request.task.is_some_and(|id| !hex_id(id, 32)) {
        return Err(invalid("Expected an existing modeling task ID"));
    }
    if let Some(id) = request.task {
        let report = workspace.request(Request::TaskStatus { id: id.into() });
        if !report.success() {
            return Err(invalid("The task is unavailable in this project"));
        }
    }
    let directory = workspace
        .agent_directory(true)?
        .expect("created agent directory");
    let _guard = lock(&directory)?;
    let mut entropy = [0u8; 16];
    getrandom::fill(&mut entropy)
        .map_err(|_| io::Error::other("Cannot create a local agent grant"))?;
    let id = entropy
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect::<String>();
    let grant = Grant {
        version: API_VERSION,
        project: workspace.project_id(),
        tools: request.allow.to_vec(),
        expires: unix_seconds() + u64::from(request.seconds),
        remaining_checks: request.checks,
        task: request.task.map(str::to_owned),
        sources: request.sources.to_vec(),
        libraries: request.libraries.to_vec(),
        delivery_plan: request.delivery_plan.map(str::to_owned),
        publication_plan: request.publication_plan.map(str::to_owned),
        execution_plan: request.execution_plan.map(str::to_owned),
        runs: request.runs.to_vec(),
        revoked: false,
        invocations: BTreeMap::new(),
    };
    store(&directory.join(format!("{id}.json")), &grant)?;
    Ok(json!({"grant":id,"project_id":grant.project,"tools":grant.tools,"scope":grant.describe()}))
}

pub(super) fn revoke(workspace: &Workspace, id: &str) -> io::Result<Value> {
    let record = read_grant(workspace, id)?;
    let _guard = lock(&record.directory)?;
    let mut latest = read_grant(workspace, id)?;
    latest.grant.revoked = true;
    store(&latest.path, &latest.grant)?;
    Ok(json!({"grant":id,"revoked":true}))
}

pub(super) fn reserve(
    workspace: &Workspace,
    token: &str,
    tool: &Tool,
    invocation: &str,
    args: &Value,
) -> Result<Reservation, Report> {
    fn unavailable(error: io::Error) -> Report {
        failure("AGENT_GRANT_UNAVAILABLE", error.to_string())
    }
    if !invocation_id(invocation) {
        return Err(invalid_request(
            "Use a unique invocation_id of up to 96 letters, digits, hyphens or underscores.",
        ));
    }
    let record = read_grant(workspace, token).map_err(unavailable)?;
    let _guard = lock(&record.directory).map_err(unavailable)?;
    let mut record = read_grant(workspace, token).map_err(unavailable)?;
    record.grant.validate(tool, args)?;
    let fingerprint = approval(tool, args);
    let receipt_path = |id| record.directory.join(format!("{token}-{id}.receipt.json"));
    let receipt = receipt_path(invocation);
    if let Some(previous) = record.grant.invocations.get(invocation) {
        if previous != &fingerprint {
            return Err(failure(
                "AGENT_INVOCATION_CONFLICT",
                "This invocation ID was used with different arguments.",
            ));
        }
        return match read(&receipt, STATE_LIMIT).map_err(unavailable)? {
            Some(raw) => serde_json::from_slice(&raw)
                .map(Reservation::Replayed)
                .map_err(|error| failure("AGENT_RECEIPT_UNAVAILABLE", error.to_string())),
            None => Err(failure(
                "AGENT_INVOCATION_PENDING",
                "This invocation already started. Inspect task or project state before retrying.",
            )),
        };
    }
    if (matches!(tool.access, Access::Delivery | Access::Publication)
        || tool.requires_execution_plan())
        && let Some((previous, _)) = record
            .grant
            .invocations
            .iter()
            .find(|(_, id)| *id == &fingerprint)
    {
        return Err(failure(
            "AGENT_INVOCATION_CONFLICT",
            format!(
                "This approved action was already submitted as {previous}. Read that invocation receipt."
            ),
        ));
    }
    if record.grant.invocations.len() >= MAX_INVOCATIONS {
        return Err(failure(
            "AGENT_INVOCATION_LIMIT",
            "The grant has reached its invocation limit.",
        ));
    }
    if tool.spends_check() {
        if record.grant.remaining_checks == 0 {
            return Err(failure(
                "AGENT_BUDGET_EXHAUSTED",
                "The grant has no execution budget remaining.",
            ));
        }
        record.grant.remaining_checks -= 1;
    }
    record
        .grant
        .invocations
        .insert(invocation.into(), fingerprint);
    store(&record.path, &record.grant).map_err(unavailable)?;
    Ok(Reservation::Execute {
        receipt,
        seconds: record.grant.expires.saturating_sub(unix_seconds()).max(1),
    })
}

pub(super) fn complete(path: &Path, report: &Report) -> io::Result<()> {
    store(path, report)
}

pub(super) fn bind_started_run(
    workspace: &Workspace,
    token: &str,
    tool: &Tool,
    report: &Report,
) -> io::Result<()> {
    if !matches!(tool.action, "training.start" | "training.resume") || !report.success() {
        return Ok(());
    }
    let Some(run) = report.data["run_id"]
        .as_str()
        .filter(|run| invocation_id(run))
    else {
        return Ok(());
    };
    let stored = read_grant(workspace, token)?;
    let _guard = lock(&stored.directory)?;
    let mut updated = read_grant(workspace, token)?;
    if !updated.grant.runs.iter().any(|id| id == run) {
        updated.grant.runs.push(run.into());
        store(&updated.path, &updated.grant)?;
    }
    Ok(())
}

pub(super) fn invocation_status(workspace: &Workspace, token: &str, id: &str) -> Report {
    let result = (|| -> io::Result<Value> {
        if !invocation_id(id) {
            return Err(invalid("Invalid invocation identity"));
        }
        let stored = read_grant(workspace, token)?;
        if !stored.grant.live() {
            return Err(invalid("The grant expired or was revoked"));
        }
        if !stored.grant.invocations.contains_key(id) {
            return Ok(json!({"invocation_id":id,"status":"unknown"}));
        }
        let receipt = stored.directory.join(format!("{token}-{id}.receipt.json"));
        let report = read(&receipt, STATE_LIMIT)?
            .map(|raw| serde_json::from_slice::<Report>(&raw))
            .transpose()?;
        Ok(
            json!({"invocation_id":id,"status":if report.is_some() {"finished"} else {"pending"}, "receipt":report}),
        )
    })();
    result.map_or_else(
        |error| failure("AGENT_GRANT_UNAVAILABLE", error.to_string()),
        |value| Report::ok("agent_invocation_status", value),
    )
}

pub(super) fn check(
    workspace: &Workspace,
    id: &str,
    tool: &Tool,
    args: &Value,
) -> Result<(), Report> {
    inspect(workspace, id)
        .map_err(|error| failure("AGENT_GRANT_UNAVAILABLE", error.to_string()))?
        .validate(tool, args)
}
