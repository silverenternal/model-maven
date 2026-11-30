//! Persist and execute the temporary checks that the editor approves for an AI task.
use fs2::FileExt;
use serde::{Deserialize, Serialize, de::DeserializeOwned};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::{
    collections::BTreeMap,
    fs::{self, File, OpenOptions},
    io::{self, Read, Write},
    path::{Path, PathBuf},
    process::{Command, Stdio},
    thread,
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};

#[path = "execution_repair.rs"]
mod repair;

const MAX_STATE: u64 = 2 * 1024 * 1024;
const MAX_REPORT: u64 = 4 * 1024 * 1024;
const MAX_CHECKS: u8 = 12;

#[derive(Clone, Copy, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub(super) enum Check {
    Capture,
    Forward,
    OneUpdate,
    Heldout,
    Plan,
    DeliveryPreview,
    RuntimeProfile,
    ReinforcementRollout,
    ComponentCatalog,
    Mechanism,
    Invariance,
    SourceCapture,
    SourcePreview,
    SourceLayers,
    SourceRepairScope,
    SourceRepair,
    RunHistory,
    RunReview,
}

impl Check {
    fn needs_input(self) -> bool {
        matches!(
            self,
            Self::Forward | Self::OneUpdate | Self::Heldout | Self::Mechanism | Self::Invariance
        )
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ComponentQuery<'a> {
    module: &'a str,
    kind: CatalogKind,
    symbol: Option<&'a str>,
}

#[derive(Clone, Copy, Deserialize)]
#[serde(rename_all = "snake_case")]
enum CatalogKind {
    Operator,
    Loss,
    Optimizer,
    Scheduler,
}

impl CatalogKind {
    fn flags(self) -> (&'static str, &'static str, &'static str) {
        match self {
            Self::Operator => ("--operator-catalog", "operator_catalog", "operators"),
            Self::Loss => ("--operator-catalog", "operator_catalog", "operators"),
            Self::Optimizer => ("--optimizer-catalog", "optimizer_catalog", "optimizers"),
            Self::Scheduler => ("--scheduler-catalog", "scheduler_catalog", "schedulers"),
        }
    }
}

fn python_name(value: &str) -> bool {
    !value.is_empty()
        && value.len() <= 128
        && value.split('.').all(|part| {
            let mut chars = part.chars();
            chars
                .next()
                .is_some_and(|ch| ch == '_' || unicode_ident::is_xid_start(ch))
                && chars.all(unicode_ident::is_xid_continue)
        })
}

fn component_query(value: Option<&Value>) -> Option<ComponentQuery<'_>> {
    let [query] = value?.as_array()?.as_slice() else {
        return None;
    };
    let query: ComponentQuery = ComponentQuery::deserialize(query).ok()?;
    (python_name(query.module)
        && query.symbol.is_none_or(python_name)
        && (!matches!(query.kind, CatalogKind::Loss) || query.symbol.is_some()))
    .then_some(query)
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Approval {
    project: PathBuf,
    python: PathBuf,
    graph: Value,
    editor_graph: String,
    seed: String,
    checks: u8,
    seconds: u16,
    #[serde(default)]
    heldout_split: Option<String>,
    #[serde(default)]
    mechanism: Option<MechanismBudget>,
    #[serde(default)]
    invariance: Option<Invariance>,
    #[serde(default)]
    rollout: Option<Value>,
    #[serde(default)]
    source_preview: bool,
    #[serde(default)]
    source_outputs: BTreeMap<String, SourceOutput>,
    #[serde(default)]
    imports: Vec<String>,
    #[serde(default)]
    source_files: Vec<String>,
    #[serde(default)]
    source_edit_files: Vec<String>,
}

#[derive(Deserialize, Serialize)]
#[serde(rename_all = "snake_case", tag = "kind", deny_unknown_fields)]
enum Invariance {
    MaskedPadding {
        padding: BTreeMap<String, String>,
        outputs: Vec<String>,
        fill: f64,
        atol: f64,
    },
}

impl Invariance {
    fn valid(&self) -> bool {
        let Self::MaskedPadding { padding, outputs, fill, atol } = self;
        (1..=8).contains(&padding.len())
            && padding.iter().all(|(key, mask)| python_name(key) && python_name(mask) && key != mask)
            && (1..=8).contains(&outputs.len())
            && outputs.iter().all(|name| python_name(name))
            && outputs.iter().collect::<std::collections::BTreeSet<_>>().len() == outputs.len()
            && fill.is_finite()
            && atol.is_finite()
            && *atol >= 0.0
    }
}

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct SourceOutput {
    shape: Vec<Option<u64>>,
    dtype: Option<String>,
}

impl SourceOutput {
    fn valid(&self) -> bool {
        self.shape.len() <= 12 && self.dtype.as_deref().is_none_or(python_name)
    }

    fn accepts(&self, observed: &Value) -> bool {
        observed["shape"].as_array().is_some_and(|actual| {
            actual.len() == self.shape.len()
                && actual.iter().zip(&self.shape).all(|(axis, expected)| {
                    axis.as_u64()
                        .is_some_and(|axis| expected.is_none_or(|value| value == axis))
                })
        }) && self
            .dtype
            .as_ref()
            .is_none_or(|dtype| observed["dtype"] == *dtype)
    }
}

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct MechanismBudget {
    updates: u32,
    definitions: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    checkpoint: Option<DiagnosticCheckpoint>,
}

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct DiagnosticCheckpoint {
    run: String,
    sha256: String,
}

impl DiagnosticCheckpoint {
    fn valid(&self) -> bool {
        self.run.starts_with("run-") && self.run.len() < 96
            && self.run.bytes().all(|byte| byte.is_ascii_alphanumeric() || byte == b'-')
            && valid_id(&self.sha256,64)
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ReceiptRequest {
    editor_graph: String,
    check: Check,
    operations: Option<Value>,
}

#[derive(Debug, Clone, Deserialize, Serialize, PartialEq, Eq)]
enum FileState {
    Absent,
    Content(String),
    Interpreter { size: u64, modified: u128 },
}

#[derive(Deserialize, Serialize)]
struct Grant {
    ticket: String,
    project: PathBuf,
    python: PathBuf,
    editor_graph: String,
    seed: u64,
    expires_ms: u64,
    maximum_seconds: u16,
    checks_remaining: u8,
    heldout_split: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    mechanism: Option<MechanismBudget>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    invariance: Option<Invariance>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    rollout: Option<Value>,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    source_preview: bool,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    source_outputs: BTreeMap<String, SourceOutput>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    imports: Vec<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    source_files: Vec<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    source_edit_files: Vec<String>,
    config: String,
    files: BTreeMap<PathBuf, FileState>,
    revoked: bool,
    input: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    source_input: Option<String>,
    jobs: BTreeMap<String, Job>,
}

#[derive(Deserialize, Serialize)]
struct Job {
    check: Check,
    request_sha256: String,
    operations: Option<Value>,
    state: JobState,
    stopped: bool,
    report: Option<Value>,
}

#[derive(Clone, Copy, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
enum JobState {
    Queued,
    Running,
    Complete,
    Cancelled,
    Stale,
    TimedOut,
    Unavailable,
}

fn issue(status: &str) -> Value {
    let hint = match status {
        "stale_authorization" => "Refresh the current project state and request approval for it.",
        "authorization_expired" => "Request a new temporary approval to continue.",
        "budget_exhausted" => "Review the existing checks or request approval for a larger budget.",
        "check_in_progress" => {
            "Read the active check and wait for its receipt before starting another."
        }
        "idempotency_conflict" => {
            "Use the original operation with this job ID, or choose a new ID."
        }
        "precondition_missing" => {
            "Read the grant to confirm this check is available and its input is captured."
        }
        _ => return json!({"status":status}),
    };
    json!({"status":status,"hint":hint})
}

fn digest(bytes: &[u8]) -> String {
    format!("{:x}", Sha256::digest(bytes))
}

fn valid_id(id: &str, length: usize) -> bool {
    id.len() == length
        && id
            .bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
}

fn invalid() -> io::Error {
    io::ErrorKind::InvalidInput.into()
}

pub(super) fn random_id() -> io::Result<String> {
    let mut bytes = [0u8; 16];
    getrandom::fill(&mut bytes).map_err(|error| io::Error::other(error.to_string()))?;
    Ok(bytes.iter().map(|byte| format!("{byte:02x}")).collect())
}

fn now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis() as u64
}

fn read<T: DeserializeOwned>(path: &Path, limit: u64) -> io::Result<T> {
    if !fs::symlink_metadata(path)?.is_file() {
        return Err(invalid());
    }
    let mut contents = Vec::new();
    File::open(path)?
        .take(limit + 1)
        .read_to_end(&mut contents)?;
    if contents.len() as u64 > limit {
        return Err(invalid());
    }
    serde_json::from_slice(&contents).map_err(io::Error::other)
}

fn write<T: Serialize>(path: &Path, value: &T) -> io::Result<String> {
    let bytes = serde_json::to_vec(value).map_err(io::Error::other)?;
    if bytes.len() as u64 > MAX_STATE {
        return Err(invalid());
    }
    let parent = path.parent().ok_or_else(invalid)?;
    let mut temporary = tempfile::NamedTempFile::new_in(parent)?;
    temporary.write_all(&bytes)?;
    temporary.as_file().sync_all()?;
    temporary.persist(path).map_err(|error| error.error)?;
    crate::adapters::sync_directory(parent)?;
    Ok(digest(&bytes))
}

fn lock(path: &Path) -> io::Result<File> {
    let mut options = OpenOptions::new();
    options.create(true).truncate(false).read(true).write(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600).custom_flags(libc::O_NOFOLLOW);
    }
    options.open(path)
}

fn data_guard(path: &Path) -> io::Result<FileState> {
    let mut file = match File::open(path) {
        Ok(value) => value,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(FileState::Absent),
        Err(error) => return Err(error),
    };
    let stat = file.metadata()?;
    if !stat.is_file() {
        return Err(invalid());
    }
    let mut hash = Sha256::new();
    if stat.len() <= 8 * 1024 * 1024 {
        io::copy(&mut file, &mut hash)?;
        return Ok(FileState::Content(format!("{:x}", hash.finalize())));
    }
    let modified = stat
        .modified()?
        .duration_since(UNIX_EPOCH)
        .map_err(io::Error::other)?
        .as_nanos();
    Ok(FileState::Interpreter {
        size: stat.len(),
        modified,
    })
}

fn config_revision(path: &Path) -> io::Result<String> {
    match read::<Value>(path, MAX_STATE) {
        Ok(conf) => crate::domain::input::content_revision(&conf).map_err(io::Error::other),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok("absent".into()),
        Err(error) => Err(error),
    }
}

fn target_files(
    project: &Path,
    python: &Path,
    graph: &Value,
    source_preview: bool,
    imports: &[String],
) -> io::Result<BTreeMap<PathBuf, FileState>> {
    let mut files = vec![
        python.to_path_buf(),
        project.join("model-graph.json"),
        project.join(".model-maven/project.json"),
    ];
    let config_path = project.join(".model-maven/project.json");
    let config: Value = if source_preview {
        read(&config_path, MAX_STATE)?
    } else {
        Value::Null
    };
    let factory_files = graph["definitions"]
        .as_array()
        .into_iter()
        .flatten()
        .map(|definition| &definition["factory"])
        .chain(
            graph["objectives"]
                .as_array()
                .into_iter()
                .flatten()
                .map(|objective| &objective["loss"]),
        )
        .chain([
            &graph["data"]["factory"],
            &graph["training"]["optimizer"]["factory"],
            &graph["training"]["scheduler"]["factory"],
            &config["model"],
            &config["batch"],
        ]);
    let modules = factory_files
        .filter_map(Value::as_str)
        .filter_map(|reference| reference.split_once(':').map(|(module, _)| module))
        .chain(imports.iter().map(String::as_str));
    for module in modules {
        if module.split('.').all(|part| {
            !part.is_empty() && part.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_')
        }) {
            let local = project.join(module.replace('.', "/"));
            files.extend([local.with_extension("py"), local.join("__init__.py")]);
        }
    }
    if let Some(path) = graph["data"]["params"]["path"]
        .as_str()
        .filter(|name| !name.contains("://"))
    {
        files.push(project.join(path));
    }
    files
        .into_iter()
        .map(|file| Ok((file.clone(), data_guard(&file)?)))
        .collect()
}

struct Store {
    task: PathBuf,
}

impl Store {
    fn open(directory: &Path, id: &str, create: bool) -> io::Result<Self> {
        if !directory.is_absolute()
            || !fs::symlink_metadata(directory)?.is_dir()
            || !valid_id(id, 32)
        {
            return Err(invalid());
        }
        let task = directory.join(format!("execution-{id}"));
        if create {
            let mut builder = fs::DirBuilder::new();
            #[cfg(unix)]
            {
                use std::os::unix::fs::DirBuilderExt;
                builder.mode(0o700);
            }
            match builder.create(&task) {
                Ok(_) => (),
                Err(error) if error.kind() == io::ErrorKind::AlreadyExists => (),
                Err(error) => return Err(error),
            }
        }
        if !fs::symlink_metadata(&task)?.is_dir() {
            return Err(invalid());
        }
        Ok(Self { task })
    }

    fn guard(&self) -> io::Result<File> {
        let file = lock(&self.task.join("grant.lock"))?;
        file.lock_exclusive()?;
        Ok(file)
    }

    fn grant(&self) -> io::Result<Grant> {
        read(&self.task.join("grant.json"), MAX_STATE)
    }

    fn save(&self, grant: &Grant) -> io::Result<()> {
        write(&self.task.join("grant.json"), grant).map(drop)
    }

    fn graph(&self) -> PathBuf {
        self.task.join("graph.json")
    }
    fn snapshot(&self) -> PathBuf {
        self.task.join("input.json")
    }
    fn source_snapshot(&self) -> PathBuf {
        self.task.join("source-input.json")
    }
    fn job_lock(&self, id: &str) -> io::Result<File> {
        lock(&self.task.join(format!("job-{id}.lock")))
    }

    fn approval(&self, request: Approval) -> io::Result<Value> {
        if !request.project.is_absolute()
            || !request.python.is_absolute()
            || !request.project.is_dir()
            || !request.python.is_file()
            || !request.graph.is_object()
            || !valid_id(&request.editor_graph, 64)
            || request.invariance.as_ref().is_some_and(|spec| !spec.valid())
            || request.rollout.as_ref().is_some_and(|spec| {
                !spec.is_object() || spec.to_string().len()>1024 || !request.imports.iter().any(|module| module=="gymnasium")
                    || spec.get("trainer").is_some_and(|trainer| trainer["factory"].as_str()
                        .and_then(|reference| reference.split_once(':')).is_none_or(|(module, symbol)| {
                            !python_name(symbol) || !request.imports.iter().any(|name| name == module)
                        }))
            })
            || !request.source_files.is_empty() && (!request.source_preview || request.source_outputs.is_empty())
            || request.source_edit_files.len() > 8
            || request.source_edit_files.iter().any(|file| {
                !request.source_files.contains(file) || !file.ends_with(".py")
            })
            || request.source_outputs.len() > 16
            || !request.source_outputs.is_empty() && !request.source_preview
            || request.source_outputs.iter().any(|(name, spec)| {
                name.trim().is_empty()
                    || name.len() > 128
                    || name.chars().any(char::is_control)
                    || !spec.valid()
            })
            || !(1..=MAX_CHECKS).contains(&request.checks)
            || !(5..=600).contains(&request.seconds)
            || request.imports.len() > 16
            || request.imports.iter().any(|module| !python_name(module))
            || request
                .heldout_split
                .as_deref()
                .is_some_and(|s| !matches!(s, "val" | "test"))
        {
            return Err(invalid());
        }
        if let Some(mechanism) = &request.mechanism {
            if !(2..=5).contains(&mechanism.updates)
                || !(1..=8).contains(&mechanism.definitions.len())
                || mechanism.checkpoint.as_ref().is_some_and(|checkpoint| !checkpoint.valid())
                || mechanism.definitions.iter().any(|definition| {
                    !request.graph["definitions"]
                        .as_array()
                        .into_iter()
                        .flatten()
                        .any(|item| item["id"] == *definition)
                })
            {
                return Err(invalid());
            }
        }
        let seed = request.seed.parse::<u64>().map_err(io::Error::other)?;
        let ticket = random_id()?;
        let _guard = self.guard()?;
        if let Ok(current) = self.grant() {
            if current
                .jobs
                .values()
                .any(|job| job.state == JobState::Running)
            {
                return Ok(issue("previous_check_running"));
            }
        }
        let project = request.project.canonicalize()?;
        let mut files = target_files(
            &project,
            &request.python,
            &request.graph,
            request.source_preview,
            &request.imports,
        )?;
        repair::prepare_files(&project, &request.source_files, &mut files)?;
        let config = config_revision(&project.join(".model-maven/project.json"))?;
        write(&self.graph(), &request.graph)?;
        for file in [self.snapshot(), self.source_snapshot()] {
            match fs::remove_file(file) {
                Ok(_) => (),
                Err(error) if error.kind() == io::ErrorKind::NotFound => (),
                Err(error) => return Err(error),
            }
        }
        self.save(&Grant {
            ticket: ticket.clone(),
            project,
            python: request.python,
            editor_graph: request.editor_graph,
            seed,
            expires_ms: now() + u64::from(request.seconds) * 1000,
            maximum_seconds: request.seconds,
            checks_remaining: request.checks,
            heldout_split: request.heldout_split,
            mechanism: request.mechanism,
            invariance: request.invariance,
            rollout: request.rollout,
            source_preview: request.source_preview,
            source_outputs: request.source_outputs,
            imports: request.imports,
            source_files: request.source_files,
            source_edit_files: request.source_edit_files,
            config,
            files,
            revoked: false,
            input: None,
            source_input: None,
            jobs: BTreeMap::new(),
        })?;
        Ok(json!({"status":"approved","ticket":ticket}))
    }
}

fn live(grant: &Grant) -> bool {
    !grant.revoked
        && grant
            .files
            .iter()
            .all(|(file, expected)| data_guard(file).is_ok_and(|actual| actual == *expected))
}

fn report_summary(report: &Value) -> Value {
    let value = &report["data"];
    let facts = [
        "possible_node_id",
        "objective_target",
        "cause_code",
        "location_scope",
        "parameter_count",
        "optimizer_updates",
        "mean_loss",
        "forward_execution",
        "draft_config_revision",
        "initialization_seed_decimal",
        "heldout_evaluation",
        "structural_review",
        "mechanism",
        "invariance",
        "observed_graph_nodes",
        "devices",
        "device_backend",
        "plan_revision",
        "source_manifest_sha256",
        "config_revision",
        "component_catalog",
        "source_contract_findings",
        "repair_scope",
        "repair_fixture_sha256",
        "repair_inputs",
        "diagnostic_origin",
        "reinforcement_rollout",
    ];
    let mut data = serde_json::Map::new();
    for key in facts {
        if let Some(v) = value.get(key) {
            if key == "structural_review" {
                data.insert(key.into(), json!({"status":v["status"]}));
            } else {
                data.insert(key.into(), v.clone());
            }
        }
    }
    if let Some(signals) = super::experiment::mechanism_signals(&value["mechanism"]) {
        data.insert("mechanism_signals".into(), signals);
    }
    if let Some(rules) = value["supervision"]["rules"].as_array() {
        data.insert("supervision".into(), json!({"coverage":value["supervision"]["coverage_status"],
            "rules":rules.iter().take(24).map(|rule| json!({"port":rule["port"],"mode":rule["mode"],
                "steps_observed":rule["steps_observed"],"violations":rule["violation_count"]})).collect::<Vec<_>>() }));
    }
    let outputs = value["preflight"]["outputs"]["items"]
        .as_object()
        .or_else(|| value["outputs"]["items"].as_object());
    if let Some(outputs) = outputs {
        data.insert(
            "outputs".into(),
            Value::Object(
                outputs
                    .iter()
                    .take(40)
                    .map(|(key, item)| {
                        (
                            key.clone(),
                            json!({"shape":item["shape"],"dtype":item["dtype"]}),
                        )
                    })
                    .collect(),
            ),
        );
    }
    if let Some(items) = value["contract_review"].as_array() {
        data.insert(
            "contract_review".into(),
            json!(
                items
                    .iter()
                    .take(48)
                    .map(
                        |item| json!({"id":item["id"],"mode":item["mode"],"status":item["status"],
                "node":item["node"],"port":item["port"]})
                    )
                    .collect::<Vec<_>>()
            ),
        );
    }
    if let Some(shapes) = value["graph_port_shapes"].as_object() {
        data.insert(
            "graph_port_shapes".into(),
            json!(shapes.iter().take(40).collect::<BTreeMap<_, _>>()),
        );
    }
    if let Some(modules) = value["modules"].as_array() {
        let modules: Vec<_> = modules
            .iter()
            .take(32)
            .map(|module| {
                json!({
                    "path":module["path"],"type":module["type"],"aliases":module["aliases"],
                    "source_editable_fields":module["source_editable_fields"],
                    "construction_site":module["construction_site"],"editable_params":module["editable_params"],
                })
            })
            .collect();
        data.insert("modules".into(), json!(modules));
    }
    let run_summary = |row: &Value| {
        json!({
            "id":row["id"],"status":row["status"],"operation":row["operation"],"training_mode":row["training_mode"],
            "requested_steps":row["requested_steps"],"parent_run_id":row["parent_run_id"],
            "checkpoint_available":row["checkpoint"].is_object()
        })
    };
    if let Some(rows) = value["runs"].as_array() {
        data.insert(
            "runs".into(),
            json!(rows.iter().take(16).map(run_summary).collect::<Vec<_>>()),
        );
    }
    if value["record"].is_object() {
        let mut run = run_summary(&value["record"]);
        run["checkpoint_available"] = json!(value["checkpoint"].is_object());
        let observations = &value["report"]["data"];
        run["completed_steps"] = observations["completed_steps"].clone();
        run["optimizer_updates"] = observations["optimizer_updates"].clone();
        run["mean_loss"] = observations["mean_loss"].clone();
        run["mean_metrics"] = observations["mean_metrics"].clone();
        run["evaluation"] = observations["evaluation"]["metrics"].clone();
        run["scheduler"] = observations["scheduler"]["events"].clone();
        run["observations"] = json!({
            "learning_rate":observations["learning_rate"],
            "scheduler_next_rates":observations["scheduler"]["next_rates"],
            "latest_rate_sample":observations["scheduler"]["samples"].as_array().and_then(|samples| samples.last()),
            "reported_batch_steps":observations["sample_identity"]["reported_steps"],
            "observed_sample_identity":observations["sample_identity"]["status"],
            "skipped_updates":observations["skipped_updates"].as_u64(),
            "mixed_precision":observations["mixed_precision"].as_bool(),
            "checkpoint_step":value["checkpoint"]["completed_steps"],
            "restored_batch":observations["resume_state"]["batch"],
            "restored_step":observations["resume_state"]["training_step"],
        });
        data.insert("run".into(), run);
    }
    if value["source_plan"].is_object() {
        data.insert("source_preview".into(),json!({
            "plan":value["source_plan"]["digest"],"manifest":value["source_manifest_evidence"]["digest"],
            "config":value["config_revision"],"forward":value["validation"]["forward"],
            "input":value["validation"]["batch_content"]["digest"],
            "input_status":value["validation"]["batch_snapshot"]["status"],
            "shape":value["validation"]["outputs"]["shape"],"committed":value["committed"]
        }));
    }
    data.insert(
        "input_sha256".into(),
        value["batch_content"]["digest"].clone(),
    );
    data.insert(
        "batch_content".into(),
        json!({"digest":value["batch_content"]["digest"]}),
    );
    if value["batch_snapshot"].is_object() {
        data.insert(
            "batch_snapshot".into(),
            json!({"status":value["batch_snapshot"]["status"]}),
        );
    }
    data.insert(
        "training_targets".into(),
        json!({"digest":value["training_targets"]["digest"]}),
    );
    data.insert(
        "runtime".into(),
        json!({"python_version":value["runtime"]["python_version"],
        "pytorch_version":value["runtime"]["pytorch_version"]}),
    );
    json!({"status":report["status"],"operation":report["operation"],"data":data,
        "diagnostics":report["diagnostics"].as_array().into_iter().flatten().take(8)
        .map(|item|json!({"code":item["code"]})).collect::<Vec<_>>()})
}

fn match_receipt(directory: &Path, task: &str, request: ReceiptRequest) -> io::Result<Value> {
    let store = Store::open(directory, task, false)?;
    let _guard = store.guard()?;
    let grant = store.grant()?;
    if grant.editor_graph != request.editor_graph || !live(&grant) {
        return Ok(issue("stale_authorization"));
    }
    for (id, job) in &grant.jobs {
        if job.check != request.check
            || job.operations != request.operations
            || job.state != JobState::Complete
        {
            continue;
        }
        if matches_approval(&grant, job) {
            return Ok(job_result(id, job, grant.checks_remaining));
        }
    }
    Ok(issue("needs_check"))
}

fn recheck(directory: &Path, task: &str, request: ReceiptRequest) -> io::Result<Value> {
    if !request.check.needs_input()
        || !request
            .operations
            .as_ref()
            .and_then(Value::as_array)
            .is_some_and(|rows| (1..=48).contains(&rows.len()))
    {
        return Err(invalid());
    }
    let store = Store::open(directory, task, false)?;
    let grant = store.grant()?;
    start(
        directory,
        task,
        &grant.ticket,
        &request.editor_graph,
        request.check,
        &random_id()?,
        request.operations,
    )
}

fn read_receipt_request() -> io::Result<ReceiptRequest> {
    let mut bytes = Vec::new();
    io::stdin().take(MAX_STATE + 1).read_to_end(&mut bytes)?;
    if bytes.len() as u64 > MAX_STATE {
        return Err(invalid());
    }
    serde_json::from_slice(&bytes).map_err(io::Error::other)
}

fn matches_approval(grant: &Grant, job: &Job) -> bool {
    !job.stopped
        && job.report.as_ref().is_some_and(|report| {
            report["status"] == "success"
                && (!job.check.needs_input()
                    || report["data"]["input_sha256"].as_str() == grant.input.as_deref())
                && !report["data"]["contract_review"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .any(|check| check["mode"] == "required" && check["status"] != "passed")
        })
}

pub(super) fn checked_operations(
    directory: &Path,
    task: &str,
    ticket: &str,
    graph: &str,
    id: &str,
) -> io::Result<Value> {
    if !valid_id(id, 32) {
        return Err(invalid());
    }
    let store = Store::open(directory, task, false)?;
    let _guard = store.guard()?;
    let grant = store.grant()?;
    if grant.ticket != ticket || grant.editor_graph != graph || !live(&grant) {
        return Ok(issue("stale_authorization"));
    }
    let Some(job) = grant.jobs.get(id).filter(|job| {
        job.check.needs_input() && job.state == JobState::Complete && matches_approval(&grant, job)
    }) else {
        return Ok(issue("verified_candidate_required"));
    };
    let Some(operations) = job
        .operations
        .as_ref()
        .filter(|value| value.as_array().is_some_and(|rows| !rows.is_empty()))
    else {
        return Ok(issue("verified_candidate_required"));
    };
    Ok(json!({"status":"ready","operations":operations,"check":job.check}))
}

pub(super) fn source_operations(
    directory: &Path,
    task: &str,
    ticket: &str,
    graph: &str,
    id: &str,
) -> io::Result<Option<Value>> {
    let store = Store::open(directory, task, false)?;
    let _guard = store.guard()?;
    let grant = store.grant()?;
    if grant.ticket != ticket || grant.editor_graph != graph || !live(&grant) {
        return Ok(None);
    }
    Ok(grant
        .jobs
        .get(id)
        .filter(|job| {
            matches!(job.check, Check::SourcePreview | Check::SourceRepair)
                && !job.stopped
                && job.state == JobState::Complete
                && job
                    .report
                    .as_ref()
                    .is_some_and(|report| report["status"] == "success")
        })
        .and_then(|job| job.operations.clone()))
}

pub(super) fn recipe_comparison(
    directory: &Path,
    task: &str,
    ticket: &str,
    graph: &str,
    request: &Value,
) -> io::Result<Value> {
    let store = Store::open(directory, task, false)?;
    let _guard = store.guard()?;
    let grant = store.grant()?;
    if grant.ticket != ticket || grant.editor_graph != graph || !live(&grant) {
        return Ok(issue("stale_authorization"));
    }
    let pairs = request["pairs"]
        .as_array()
        .filter(|rows| (1..=8).contains(&rows.len()))
        .ok_or_else(invalid)?;
    let report = |id: &Value| -> Option<&Value> {
        let job = grant.jobs.get(id.as_str()?)?;
        (job.check == Check::Heldout && job.state == JobState::Complete && !job.stopped)
            .then_some(job.report.as_ref())
            .flatten()
    };
    let tuning = |ids: &Value, finalist: &Value| -> Option<Vec<Value>> {
        let ids = ids.as_array()?;
        let unique: std::collections::HashSet<_> = ids.iter().collect();
        if ids.len() != unique.len() || !ids.contains(finalist) {
            return None;
        }
        // An eligible held-out job runs its updates on the same approved captured batch.
        ids.iter()
            .map(|id| {
                let attempt = report(id)?;
                let updates = attempt["data"]["optimizer_updates"].as_u64()?;
                Some(json!({"updates":updates,"exposure":updates}))
            })
            .collect()
    };
    let mut observed = Vec::with_capacity(pairs.len());
    for pair in pairs {
        let baseline = &pair["baseline"];
        let candidate = &pair["candidate"];
        let overlap = pair["baseline_tuning"]
            .as_array()
            .zip(pair["candidate_tuning"].as_array())
            .is_some_and(|(left, right)| left.iter().any(|id| right.contains(id)));
        if baseline == candidate || overlap {
            return Ok(issue("distinct_recipe_checks_required"));
        }
        observed.push(json!({"pair":pair["pair"],"group":pair["group"],
            "baseline":report(baseline),"candidate":report(candidate),
            "baseline_tuning":tuning(&pair["baseline_tuning"],baseline),
            "candidate_tuning":tuning(&pair["candidate_tuning"],candidate)}));
    }
    Ok(super::experiment::evaluate(
        &json!({"comparison":request["comparison"],"pairs":observed}),
    ))
}

fn job_result(id: &str, job: &Job, remaining: u8) -> Value {
    json!({"status":job.state,"job":id,"check":job.check,"result":job.report,"checks_remaining":remaining})
}

fn spawn(directory: &Path, task: &str, job: &str, ticket: &str) -> io::Result<()> {
    let mut child = running_cli()?;
    child
        .args(["ai-task-execution", "worker"])
        .arg(directory)
        .args([task, job, ticket])
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    #[cfg(unix)]
    {
        use std::os::unix::process::CommandExt;
        child.process_group(0);
    }
    let mut running = child.spawn()?;
    // Reap when the invoking process survives until completion. The worker owns its state.
    thread::spawn(move || {
        let _ = running.wait();
    });
    Ok(())
}

pub(super) fn running_cli() -> io::Result<Command> {
    #[cfg(target_os = "linux")]
    if Path::new("/proc/self/exe").exists() {
        // An installed binary may be replaced while an approved job is running.
        return Ok(Command::new("/proc/self/exe"));
    }
    std::env::current_exe().map(Command::new)
}

pub(super) fn start(
    directory: &Path,
    task: &str,
    ticket: &str,
    editor_graph: &str,
    check: Check,
    id: &str,
    operations: Option<Value>,
) -> io::Result<Value> {
    start_scoped(directory, task, ticket, editor_graph, check, id, operations, None)
}

fn check_identity(check: Check, operations: &Option<Value>, authority: Option<&str>) -> io::Result<String> {
    let material = if let Some(authority) = authority {
        serde_json::to_vec(&(check, operations, authority))
    } else {
        serde_json::to_vec(&(check, operations))
    };
    Ok(digest(&material.map_err(io::Error::other)?))
}

pub(super) fn start_scoped(
    directory: &Path,
    task: &str,
    ticket: &str,
    editor_graph: &str,
    check: Check,
    id: &str,
    operations: Option<Value>,
    authority: Option<&str>,
) -> io::Result<Value> {
    if !valid_id(id, 32) || operations.as_ref().is_some_and(|value| !value.is_array()) {
        return Err(invalid());
    }
    let store = Store::open(directory, task, false)?;
    let guard = store.guard()?;
    let mut grant = store.grant()?;
    if grant.ticket != ticket || grant.editor_graph != editor_graph || !live(&grant) {
        return Ok(issue("stale_authorization"));
    }
    if check == Check::ComponentCatalog {
        let Some(query) = component_query(operations.as_ref()) else {
            return Ok(
                json!({"status":"invalid_catalog_query","hint":"Choose a module, catalog kind and optional symbol."}),
            );
        };
        if !grant.imports.iter().any(|name| name == query.module) {
            return Ok(json!({"status":"import_approval_required","module":query.module}));
        }
    }
    let identity = check_identity(check, &operations, authority)?;
    if let Some(job) = grant.jobs.get(id) {
        if job.request_sha256 != identity {
            return Ok(issue("idempotency_conflict"));
        }
        let result = job_result(id, job, grant.checks_remaining);
        if job.state == JobState::Queued {
            drop(guard);
            spawn(directory, task, id, ticket)?;
        }
        return Ok(result);
    }
    if let Some((prior_id, job)) = grant.jobs.iter().find(|(_, job)| {
        job.request_sha256 == identity
            && matches!(
                job.state,
                JobState::Queued | JobState::Running | JobState::Complete
            )
    }) {
        let prior_id = prior_id.clone();
        let result = job_result(&prior_id, job, grant.checks_remaining);
        if job.state == JobState::Queued {
            drop(guard);
            spawn(directory, task, &prior_id, ticket)?;
        }
        return Ok(result);
    }
    if now() >= grant.expires_ms {
        return Ok(issue("authorization_expired"));
    }
    if grant.checks_remaining == 0 {
        return Ok(issue("budget_exhausted"));
    }
    if grant
        .jobs
        .values()
        .any(|job| matches!(job.state, JobState::Queued | JobState::Running))
    {
        return Ok(issue("check_in_progress"));
    }
    if (check.needs_input() && grant.input.is_none())
        || (check == Check::Heldout && grant.heldout_split.is_none())
        || (check == Check::Mechanism && grant.mechanism.is_none())
        || (check == Check::Invariance && grant.invariance.is_none())
        || (check == Check::SourcePreview && (!grant.source_preview || operations.is_none()))
        || (check == Check::SourceLayers && (!grant.source_preview || operations.is_some()))
        || (check == Check::SourceRepairScope && (grant.source_files.is_empty() || operations.is_some()))
        || (check == Check::SourceRepair
            && !operations.as_ref().is_some_and(|edits| repair::valid_operations(&grant, edits)))
        || (check == Check::SourceCapture
            && (!grant.source_preview || operations.is_some() || grant.source_input.is_some()))
        || (check == Check::RunHistory && operations.is_some())
        || (check == Check::RunReview && operations.is_none())
        || (check == Check::Capture && (operations.is_some() || grant.input.is_some()))
        || (check == Check::RuntimeProfile && operations.is_some())
        || (check == Check::ReinforcementRollout && (operations.is_some() || grant.rollout.is_none()))
        || (check == Check::Plan && operations.is_none())
    {
        return Ok(issue("precondition_missing"));
    }
    grant.checks_remaining -= 1;
    let job = Job {
        check,
        request_sha256: identity,
        operations,
        state: JobState::Queued,
        stopped: false,
        report: None,
    };
    let result = job_result(id, &job, grant.checks_remaining);
    grant.jobs.insert(id.into(), job);
    store.save(&grant)?;
    drop(guard);
    spawn(directory, task, id, ticket)?;
    Ok(result)
}

pub(super) fn scoped_receipt(
    directory: &Path, task: &str, editor_graph: &str, check: Check,
    operations: &Option<Value>, authority: &str, id: &str,
) -> io::Result<Option<Value>> {
    let store = Store::open(directory, task, false)?;
    let _guard = store.guard()?;
    let grant = store.grant()?;
    if grant.editor_graph != editor_graph || !live(&grant) {
        return Ok(None);
    }
    let identity = check_identity(check, operations, Some(authority))?;
    Ok(grant.jobs.get(id).filter(|job| job.request_sha256 == identity && !job.stopped)
        .map(|job| job_result(id, job, grant.checks_remaining)))
}

pub(super) fn status(
    directory: &Path,
    task: &str,
    ticket: Option<&str>,
    editor_graph: Option<&str>,
    id: Option<&str>,
) -> io::Result<Value> {
    let store = Store::open(directory, task, false)?;
    let _guard = store.guard()?;
    let mut grant = store.grant()?;
    if ticket.is_some_and(|t| t != grant.ticket)
        || editor_graph.is_some_and(|g| g != grant.editor_graph)
    {
        return Ok(issue("stale_authorization"));
    }
    let mut altered = false;
    for (id, job) in &mut grant.jobs {
        if job.state == JobState::Running && store.job_lock(id)?.try_lock_exclusive().is_ok() {
            job.state = JobState::Unavailable;
            altered = true;
        }
    }
    if altered {
        store.save(&grant)?;
    }
    if ticket.is_some() && !live(&grant) {
        return Ok(issue("stale_authorization"));
    }
    if let Some(id) = id {
        if !valid_id(id, 32) {
            return Err(invalid());
        }
        return Ok(grant.jobs.get(id).map_or_else(
            || issue("missing_job"),
            |job| job_result(id, job, grant.checks_remaining),
        ));
    }
    let graph: Value = read(&store.graph(), MAX_STATE)?;
    let mut result = json!({"status":"ready","checks_remaining":grant.checks_remaining,"expires_ms":grant.expires_ms,"revoked":grant.revoked,
        "has_input":grant.input.is_some(),"has_source_input":grant.source_input.is_some(),"heldout_split":grant.heldout_split,
        "has_declared_data":graph["data"].is_object(),
        "has_objectives":graph["objectives"].as_array().is_some_and(|rows| !rows.is_empty()),
        "mechanism":grant.mechanism,
        "invariance":grant.invariance,
        "source_preview":grant.source_preview,
        "source_outputs":grant.source_outputs,
        "source_files":grant.source_files,
        "rollout":grant.rollout,
        "source_edit_files":grant.source_edit_files,
        "approved_imports":grant.imports,
        "jobs":grant.jobs.iter().map(|(id,job)|job_result(id,job,grant.checks_remaining)).collect::<Vec<_>>()});
    if ticket.is_none() {
        result["editor_graph"] = json!(grant.editor_graph);
        result["ticket"] = json!(grant.ticket);
    }
    Ok(result)
}

fn source_arguments(store: &Store, grant: &Grant, changes: &Value) -> io::Result<Vec<String>> {
    let changes = changes.as_array().ok_or_else(invalid)?;
    let mut args = ["layer", "apply", "--target", "source", "--require-forward"]
        .into_iter()
        .map(str::to_owned)
        .collect::<Vec<_>>();
    for operation in changes {
        args.extend(["--operation".into(), operation.to_string()]);
    }
    if let Some(input) = &grant.source_input {
        args.extend([
            "--replay-input-from".into(),
            store.source_snapshot().to_string_lossy().into_owned(),
            "--if-input-content".into(),
            input.clone(),
        ]);
    }
    Ok(args)
}

fn source_review(directory: &Path, task: &str, id: &str, apply: Option<&str>) -> io::Result<Value> {
    if !valid_id(id, 32) || apply.is_some_and(|digest| !valid_id(digest, 64)) {
        return Err(invalid());
    }
    let store = Store::open(directory, task, false)?;
    let _guard = store.guard()?;
    let grant = store.grant()?;
    if !live(&grant) {
        return Ok(issue("stale_authorization"));
    }
    let Some(job) = grant.jobs.get(id).filter(|job| {
        matches!(job.check, Check::SourcePreview | Check::SourceRepair)
            && job.state == JobState::Complete
            && !job.stopped
            && job
                .report
                .as_ref()
                .is_some_and(|report| report["status"] == "success")
    }) else {
        return Ok(issue("source_preview_required"));
    };
    let preview: Value = read(
        &store.task.join(format!("source-preview-{id}.json")),
        MAX_REPORT,
    )?;
    let data = &preview["data"];
    let Some(digest) = data["source_plan"]["digest"]
        .as_str()
        .filter(|digest| valid_id(digest, 64))
    else {
        return Err(invalid());
    };
    let Some(expected) = apply else {
        return Ok(
            json!({"status":"review","plan":digest,"patches":data["source_patches"],
            "validation":data["validation"]}),
        );
    };
    if now() >= grant.expires_ms {
        return Ok(issue("authorization_expired"));
    }
    if expected != digest {
        return Ok(issue("source_plan_conflict"));
    }
    if job.check == Check::SourceRepair {
        return repair::apply(&grant, data);
    }
    let manifest = data["source_manifest_evidence"]["digest"]
        .as_str()
        .filter(|value| valid_id(value, 64))
        .ok_or_else(invalid)?;
    let config = data["config_revision"]
        .as_str()
        .filter(|value| valid_id(value, 64) || *value == "absent")
        .ok_or_else(invalid)?;
    let args = source_arguments(&store, &grant, job.operations.as_ref().ok_or_else(invalid)?)?;
    let output = tempfile::NamedTempFile::new_in(&store.task)?;
    let status = running_cli()?
        .current_dir(&grant.project)
        .args(["--json", "--no-interactive", "--python"])
        .arg(&grant.python)
        .args([
            "--seed",
            &grant.seed.to_string(),
            "--timeout",
            &grant.maximum_seconds.to_string(),
            "--if-source-plan",
            digest,
            "--if-source-manifest",
            manifest,
            "--if-source-config",
            config,
        ])
        .args(args)
        .stdin(Stdio::null())
        .stdout(output.reopen()?)
        .stderr(Stdio::null())
        .status()?;
    let result: Value = read(output.path(), MAX_REPORT)?;
    Ok(
        json!({"status":if status.success() && result["status"]=="success" {"applied"} else {"rejected"},
        "result":report_summary(&result)}),
    )
}

fn runtime_check(
    store: &Store,
    grant: &Grant,
    id: &str,
    job: &Job,
) -> io::Result<(JobState, Option<Value>)> {
    let started = Instant::now();
    let deadline = Duration::from_millis(grant.expires_ms.saturating_sub(now()))
        .min(Duration::from_secs(grant.maximum_seconds.into()));
    let sandbox = tempfile::tempdir_in(&store.task)?;
    let full_report = sandbox.path().join("report.json");
    let mut graph = store.graph();
    let mut graph_sha = digest(&fs::read(&graph)?);
    let run_in = |directory: &Path, args: Vec<String>| -> io::Result<(JobState, Option<Value>)> {
        let seconds = deadline.saturating_sub(started.elapsed()).as_secs().max(1);
        let output = File::create(&full_report)?;
        let mut child = running_cli()?
            .current_dir(directory)
            .args(["--json", "--no-interactive", "--python"])
            .arg(&grant.python)
            .args([
                "--seed",
                &grant.seed.to_string(),
                "--timeout",
                &seconds.to_string(),
            ])
            .args(args)
            .stdin(Stdio::null())
            .stdout(Stdio::from(output))
            .stderr(Stdio::null())
            .spawn()?;
        loop {
            if child.try_wait()?.is_some() {
                return Ok((JobState::Complete, Some(read(&full_report, MAX_REPORT)?)));
            }
            let current = store.grant()?;
            let cancelled = current.revoked
                || current.ticket != grant.ticket
                || current.jobs.get(id).is_none_or(|entry| entry.stopped);
            if cancelled || started.elapsed() >= deadline {
                #[cfg(unix)]
                {
                    unsafe {
                        libc::kill(child.id() as i32, libc::SIGINT);
                    }
                    for _ in 0..8 {
                        if child.try_wait()?.is_some() {
                            break;
                        }
                        thread::sleep(Duration::from_millis(40));
                    }
                }
                if child.try_wait()?.is_none() {
                    let _ = child.kill();
                }
                let _ = child.wait();
                return Ok((
                    if cancelled {
                        JobState::Cancelled
                    } else {
                        JobState::TimedOut
                    },
                    None,
                ));
            }
            thread::sleep(Duration::from_millis(100));
        }
    };
    let command = |args| run_in(&grant.project, args);
    if job.check == Check::SourceRepairScope {
        return Ok((JobState::Complete, Some(repair::scopes(grant)?)));
    }
    if job.check == Check::SourceRepair {
        let edits = job.operations.as_ref().ok_or_else(invalid)?;
        let stage = sandbox.path().join("project");
        fs::create_dir(&stage)?;
        return repair::run(grant, edits, &stage, |args| run_in(&stage, args));
    }
    if job.check == Check::RuntimeProfile {
        return command(vec!["env".into(), "devices".into()]);
    }
    if job.check == Check::ReinforcementRollout {
        let spec = grant.rollout.as_ref().ok_or_else(invalid)?;
        let (state,report) = command(vec!["env".into(),"probe".into(),"--library".into(),"gymnasium".into(),
            "--check-runtime".into(),"--rollout".into(),spec.to_string()])?;
        return Ok((state,report.map(|mut report| {
            let probe = &report["data"]["probes"][0];
            report["data"] = json!({"reinforcement_rollout":{"import":probe["status"],
                "observed":probe["runtime_check"],"automatic_binding":false}});
            report
        })));
    }
    if job.check == Check::ComponentCatalog {
        let query = component_query(job.operations.as_ref()).ok_or_else(invalid)?;
        let (flag, catalog, entries) = query.kind.flags();
        let (state, report) = command(vec![
            "env".into(),
            "probe".into(),
            "--library".into(),
            query.module.into(),
            flag.into(),
        ])?;
        let report = report.map(|mut report| {
            let probe = report["data"]["probes"]
                .as_array()
                .and_then(|items| items.first());
            let found = probe.map(|library| &library[catalog]);
            let items: Vec<_> = found
                .and_then(|section| section[entries].as_array())
                .into_iter()
                .flatten()
                .filter(|item| {
                    query.symbol.is_none_or(|symbol| {
                        item["name"] == symbol
                            || item["reference"] == symbol
                            || item["factory"] == symbol
                    })
                })
                .take(20)
                .cloned()
                .collect();
            report["data"] = json!({"component_catalog":{
                "module":query.module, "status":found.map(|section| &section["status"]),
                "kind":if matches!(query.kind,CatalogKind::Loss) {"losses"} else {entries},
                "import_status":probe.map(|library| &library["import_status"]),
                "symbol":query.symbol, "components":items
            }});
            report
        });
        return Ok((state, report));
    }
    if job.check == Check::SourceLayers {
        return command(vec!["layer".into(), "list".into()]);
    }
    if job.check == Check::SourceCapture {
        return command(vec![
            "model".into(),
            "probe".into(),
            "--capture-input-to".into(),
            store.source_snapshot().to_string_lossy().into_owned(),
        ]);
    }
    if job.check == Check::RunHistory {
        return command(vec!["runs".into(), "list".into()]);
    }
    if job.check == Check::RunReview {
        let run = job
            .operations
            .as_ref()
            .and_then(|rows| rows[0]["run"].as_str())
            .ok_or_else(invalid)?;
        return command(vec!["runs".into(), "show".into(), run.to_owned()]);
    }
    if job.check == Check::SourcePreview {
        let changes = job.operations.as_ref().ok_or_else(invalid)?;
        let mut args = source_arguments(store, grant, changes)?;
        args.push("--dry-run".into());
        let (state, report) = command(args)?;
        let report = report.map(|mut report| {
            if report["status"] != "success" || grant.source_outputs.is_empty() {
                return report;
            }
            let actual = &report["data"]["validation"]["outputs"];
            let findings: Vec<_> = grant.source_outputs.iter().map(|(port, spec)| {
                let observed = if port == "$" { actual } else { &actual["items"][port] };
                json!({"output":port,"expected":spec,"observed":{"shape":observed["shape"],"dtype":observed["dtype"]},
                    "status":if spec.accepts(observed) {"passed"} else {"mismatch"}})
            }).collect();
            if findings.iter().any(|finding| finding["status"] == "mismatch") {
                report["status"] = json!("error");
                report["diagnostics"] = json!([{"code":"SOURCE_OUTPUT_CONTRACT_MISMATCH"}]);
            }
            report["data"]["source_contract_findings"] = json!(findings);
            report
        });
        return Ok((state, report));
    }
    if let Some(operations) = &job.operations {
        let file = sandbox.path().join("operations.json");
        let sha = write(&file, operations)?;
        let result = command(vec![
            "graph-edit-plan".into(),
            "--graph".into(),
            graph.to_string_lossy().into_owned(),
            "--if-graph".into(),
            graph_sha,
            "--operations".into(),
            file.to_string_lossy().into_owned(),
            "--if-operations".into(),
            sha,
        ])?;
        if job.check == Check::Plan || result.1.as_ref().is_none_or(|v| v["status"] != "success") {
            return Ok(result);
        }
        let Some(planned) = result
            .1
            .as_ref()
            .and_then(|r| r["data"]["graph"].as_object())
        else {
            return Err(invalid());
        };
        graph = sandbox.path().join("candidate.json");
        graph_sha = write(&graph, planned)?;
    }
    let path = graph.to_string_lossy().into_owned();
    if job.check == Check::DeliveryPreview {
        let output = grant.project.join("model-graph.json");
        let base = match fs::read(&output) {
            Ok(v) => digest(&v),
            Err(e) if e.kind() == io::ErrorKind::NotFound => "absent".into(),
            Err(e) => return Err(e),
        };
        return command(vec![
            "graph-delivery-plan".into(),
            "--draft".into(),
            path,
            "--if-draft".into(),
            graph_sha,
            "--output".into(),
            "model-graph.json".into(),
            "--if-base".into(),
            base,
            "--source".into(),
            "model_graph.py".into(),
        ]);
    }
    let mut args = vec![
        "graph-draft-probe".into(),
        "--graph".into(),
        path,
        "--if-graph".into(),
        graph_sha,
        "--if-config".into(),
        grant.config.clone(),
    ];
    if job.check == Check::Capture {
        args.extend([
            "--capture-input-to".into(),
            store.snapshot().to_string_lossy().into_owned(),
        ]);
    } else if job.check.needs_input() {
        args.extend([
            "--snapshot".into(),
            store.snapshot().to_string_lossy().into_owned(),
            "--input-sha256".into(),
            grant.input.clone().ok_or_else(invalid)?,
        ]);
    }
    if matches!(job.check, Check::OneUpdate | Check::Heldout) {
        args.push("--trial-one".into());
    }
    if job.check == Check::Mechanism {
        let experiment = grant.mechanism.as_ref().ok_or_else(invalid)?;
        args.extend([
            "--diagnostic-updates".into(),
            experiment.updates.to_string(),
        ]);
        for definition in &experiment.definitions {
            args.extend(["--observe-definition".into(), definition.clone()]);
        }
        if let Some(origin) = &experiment.checkpoint {
            args.extend(["--diagnostic-checkpoint".into(), origin.run.clone(),
                "--diagnostic-checkpoint-sha256".into(), origin.sha256.clone()]);
        }
    }
    if job.check == Check::Invariance {
        let spec = sandbox.path().join("invariance.json");
        write(&spec, grant.invariance.as_ref().ok_or_else(invalid)?)?;
        args.extend(["--invariance-check".into(), spec.to_string_lossy().into_owned()]);
    }
    if job.check == Check::Heldout {
        args.extend([
            "--eval-split".into(),
            grant.heldout_split.clone().ok_or_else(invalid)?,
        ]);
    }
    command(args)
}

fn worker(directory: &Path, task: &str, id: &str, ticket: &str) -> io::Result<Value> {
    if !valid_id(id, 32) {
        return Err(invalid());
    }
    let store = Store::open(directory, task, false)?;
    let own = store.job_lock(id)?;
    if own.try_lock_exclusive().is_err() {
        return Ok(issue("already_running"));
    }
    let guard = store.guard()?;
    let mut grant = store.grant()?;
    if grant.ticket != ticket {
        return Ok(issue("stale_authorization"));
    }
    let eligible = live(&grant);
    let Some(job) = grant
        .jobs
        .get_mut(id)
        .filter(|job| job.state == JobState::Queued)
    else {
        return Ok(issue("already_claimed"));
    };
    job.state = if job.stopped {
        JobState::Cancelled
    } else if !eligible {
        JobState::Stale
    } else if now() >= grant.expires_ms {
        JobState::TimedOut
    } else {
        JobState::Running
    };
    let ready = job.state == JobState::Running;
    store.save(&grant)?;
    drop(guard);
    if !ready {
        return Ok(issue("stopped"));
    }
    let (state, result) =
        runtime_check(&store, &grant, id, &grant.jobs[id]).unwrap_or((JobState::Unavailable, None));
    let _guard = store.guard()?;
    let mut current = store.grant()?;
    if current.ticket != ticket {
        return Ok(issue("stale_authorization"));
    }
    let valid = live(&current);
    let Some(job) = current.jobs.get_mut(id) else {
        return Ok(issue("missing_job"));
    };
    job.state = if job.stopped {
        JobState::Cancelled
    } else if !valid {
        JobState::Stale
    } else {
        state
    };
    if job.state == JobState::Complete {
        if matches!(job.check, Check::Capture | Check::SourceCapture) {
            let input = result
                .as_ref()
                .and_then(|r| {
                    (r["data"]["batch_snapshot"]["status"] == "captured")
                        .then(|| r["data"]["batch_content"]["digest"].as_str())
                        .flatten()
                })
                .filter(|hash| valid_id(hash, 64))
                .map(str::to_owned);
            if job.check == Check::Capture {
                current.input = input;
            } else {
                current.source_input = input;
            }
        }
        if matches!(job.check, Check::SourcePreview | Check::SourceRepair)
            && let Some(preview) = result
                .as_ref()
                .filter(|report| report["status"] == "success")
        {
            write(
                &store.task.join(format!("source-preview-{id}.json")),
                preview,
            )?;
        }
        job.report = result.as_ref().map(report_summary);
    }
    if job.check == Check::Capture && current.input.is_none() && store.snapshot().exists() {
        fs::remove_file(store.snapshot())?;
    }
    if job.check == Check::SourceCapture
        && current.source_input.is_none()
        && store.source_snapshot().exists()
    {
        fs::remove_file(store.source_snapshot())?;
    }
    store.save(&current)?;
    super::task::trace::tool_result(directory, task, &job_result(id, &current.jobs[id], current.checks_remaining));
    Ok(issue("ready"))
}

fn stop(directory: &Path, task: &str, id: Option<&str>) -> io::Result<Value> {
    let store = Store::open(directory, task, false)?;
    let _guard = store.guard()?;
    let mut grant = store.grant()?;
    if let Some(id) = id {
        if let Some(job) = grant.jobs.get_mut(id) {
            job.stopped = true;
        } else {
            return Ok(issue("missing_job"));
        }
    } else {
        grant.revoked = true;
        for job in grant.jobs.values_mut() {
            job.stopped = true;
        }
    }
    store.save(&grant)?;
    Ok(issue("ready"))
}

pub(super) fn cli(action: &str, directory: &Path, task: &str, extra: &[String]) -> Value {
    let result = match (action, extra) {
        ("approve", []) => (|| {
            let mut input = Vec::new();
            io::stdin().take(MAX_STATE + 1).read_to_end(&mut input)?;
            if input.len() as u64 > MAX_STATE {
                return Err(invalid());
            }
            let approval = serde_json::from_slice(&input).map_err(io::Error::other)?;
            Store::open(directory, task, true)?.approval(approval)
        })(),
        ("status", []) => status(directory, task, None, None, None),
        ("status", [job]) => status(directory, task, None, None, Some(job)),
        ("capture", [editor_graph]) => (|| {
            let grant = Store::open(directory, task, false)?.grant()?;
            start(
                directory,
                task,
                &grant.ticket,
                editor_graph,
                Check::Capture,
                &random_id()?,
                None,
            )
        })(),
        ("rollout", [editor_graph]) => (|| {
            let grant = Store::open(directory, task, false)?.grant()?;
            start(directory,task,&grant.ticket,editor_graph,Check::ReinforcementRollout,&random_id()?,None)
        })(),
        ("source-review", [job]) => source_review(directory, task, job, None),
        ("source-apply", [job, plan]) => source_review(directory, task, job, Some(plan)),

        ("match", []) => {
            read_receipt_request().and_then(|request| match_receipt(directory, task, request))
        }
        ("recheck", []) => {
            read_receipt_request().and_then(|request| recheck(directory, task, request))
        }
        ("worker", [job, ticket]) => worker(directory, task, job, ticket),
        ("stop", []) => stop(directory, task, None),
        ("stop", [job]) => stop(directory, task, Some(job)),
        _ => Err(invalid()),
    };
    result.unwrap_or_else(|error| {
        issue(match error.kind() {
            io::ErrorKind::NotFound => "approval_required",
            io::ErrorKind::InvalidInput => "invalid_request",
            _ => "unavailable",
        })
    })
}
