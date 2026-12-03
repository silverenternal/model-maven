//! Versioned graph workspace shared by local clients. Formal delivery stays
//! with the existing project transaction.
use crate::{cli::Cli, domain::Report};
use fs2::FileExt;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::{
    fs::{self, File, OpenOptions},
    io::{self, Read, Write},
    path::{Path, PathBuf},
    process::{Command, Stdio},
};

mod intelligence;
mod external;
mod runtime;
mod training;
mod variants;
mod library;
mod history;
mod import_model;
mod toolbox;

pub(crate) const GRAPH_FILE: &str = "model-graph.json";
const GRAPH_LIMIT: usize = 128 * 1024;
const STATE_LIMIT: usize = 6 * 1024 * 1024;
const HISTORY_LIMIT: usize = 16;
const RECEIPT_LIMIT: usize = 96;
const CONFLICT_LIMIT: usize = 8;
const SCHEMA: u8 = 1;

#[derive(Clone)]
pub(crate) struct Workspace {
    root: PathBuf,
    executable: PathBuf,
    python: Option<String>,
    seed: Option<u64>,
    timeout: Option<u64>,
}

#[derive(Deserialize)]
#[serde(tag = "action", rename_all = "snake_case", deny_unknown_fields)]
pub(crate) enum Request {
    Snapshot,
    CodexConnection,
    Conflict {
        request_id: String,
    },
    Edit {
        base: String,
        request_id: String,
        operations: Vec<Value>,
    },
    ReplaceDraft {
        base: String,
        request_id: String,
        graph: Value,
    },
    Undo {
        base: String,
        request_id: String,
    },
    Redo {
        base: String,
        request_id: String,
    },
    Generate {
        base: String,
    },
    PreviewEdit {
        base: String,
        operations: Vec<Value>,
    },
    InspectNode {
        base: String,
        node: String,
    },
    Catalog {
        library: String,
        category: runtime::CatalogCategory,
    },
    Environment,
    SelectPython {
        python: Option<String>,
        base: String,
    },
    RuntimeCheck {
        library: String,
        rollout: Option<Value>,
    },
    OpenSource {
        file: String,
    },
    SaveSource {
        file: String,
        base: String,
        source: String,
    },
    CsvColumns {
        file: String,
    },
    CsvTemplate {
        confirmation: Option<String>,
    },
    ImageIndex {
        directory: String,
    },
    PreviewData {
        base: String,
        binding: Option<Value>,
    },
    CaptureBatch {
        base: String,
    },
    LatestCapture,
    VerifyBatch {
        base: String,
        capture: String,
        trial: bool,
    },
    VerifyCandidate {
        base: String,
        capture: String,
        operations: Vec<Value>,
        trial: bool,
    },
    CheckTaskCandidate {
        id: String,
        base: String,
        capture: String,
        operations: Vec<Value>,
        trial: bool,
    },
    TaskCandidateChecks {
        id: String,
        base: String,
        capture: String,
    },
    MeasureExperiment {
        base: String,
        capture: String,
        #[serde(default)]
        operations: Vec<Value>,
        check: runtime::Experiment,
        plan: Option<Value>,
    },
    ExperimentHistory,
    ModelHistory { operation: history::Operation },
    ImportDefaults,
    PreviewImport { base: String, inputs: import_model::Inputs },
    ImportModel { base: String, plan: String, request_id: String },
    CompareImport { base: String, node: String, capture: String },
    Variants {
        operation: variants::Operation,
    },
    SubgraphLibrary {
        operation: library::Operation,
    },
    CompareExperiments {
        baseline: String,
        candidate: String,
        metric: String,
        direction: runtime::Direction,
        minimum_gain: f64,
    },
    ReviewDelivery {
        base: String,
        source: String,
    },
    ConfirmDelivery {
        base: String,
        source: String,
        plan: String,
        capture: Option<String>,
    },
    DeliveryStatus,
    UndoDelivery {
        confirmation: Option<String>,
    },
    Runs,
    Training {
        operation: training::Operation,
    },
    AiSettings,
    AiTasks,
    SaveModelingTask {
        base: String,
        intent: String,
        node: Option<String>,
    },
    StartTask {
        options: intelligence::StartTask,
    },
    TaskStatus {
        id: String,
    },
    AuthorizeExternalTask {
        id: String,
        seconds: u32,
        checks: u32,
        #[serde(default)]
        sources: Vec<String>,
    },
    RevokeExternalGrant {
        grant: String,
    },
    StageExternalCandidate {
        id: String,
        base: String,
        label: String,
        reason: String,
        operations: Vec<Value>,
        #[serde(default)]
        decisions: Vec<external::DecisionRef>,
        #[serde(default)]
        comparisons: Vec<runtime::ComparisonGate>,
    },
    AcceptExternalCandidate {
        id: String,
        base: String,
        candidate: String,
        request_id: String,
        capture: Option<String>,
        operations: Vec<Value>,
    },
    ApplyTask {
        id: String,
        base: String,
        request_id: String,
        capture: Option<String>,
        operations: Vec<Value>,
    },
    CancelTask {
        id: String,
    },
    CheckKnowledge,
    Knowledge {
        operation: intelligence::KnowledgeOperation,
        parameters: Value,
    },
    KnowledgeImpact {
        records: Vec<String>,
    },
    Decisions {
        id: String,
        base: String,
        operation: intelligence::DecisionOperation,
    },
    Experiences {
        base: String,
        operation: intelligence::ExperienceOperation,
    },

    StartEvidence {
        base: String,
        id: String,
        node: Option<String>,
        question: String,
        quotes_only: bool,
        sources: Vec<String>,
        #[serde(default = "intelligence::enabled")]
        implementation: bool,
        #[serde(default = "intelligence::enabled")]
        history: bool,
        observation: Option<String>,
        #[serde(default)]
        candidate: Vec<Value>,
    },
    TaskEvidence {
        id: String,
        job: Option<String>,
    },
    ControlEvidence {
        id: String,
        job: String,
        cancel: bool,
    },
    CiteContract {
        id: String,
        job: String,
        evidence: String,
        declaration: Value,
    },
    CliToolbox {
        operation: toolbox::Operation,
    },
    SetupPlayground {
        #[serde(default)]
        load_starter_graph: bool,
        base: Option<String>,
    },
}

#[derive(Deserialize, Serialize)]
struct Draft {
    schema: u8,
    sequence: u64,
    graph: Value,
    saved_base: String,
    undo: Vec<Value>,
    redo: Vec<Value>,
    receipts: Vec<EditReceipt>,
    #[serde(default)]
    conflicts: Vec<DraftConflict>,
}

#[derive(Deserialize, Serialize)]
struct DraftConflict {
    request_id: String,
    base: String,
    latest: String,
    kind: String,
    candidate: Value,
}

#[derive(Deserialize, Serialize)]
struct EditReceipt {
    sequence: u64,
    request_id: String,
    request_digest: String,
    kind: String,
}

enum Edit {
    Operations(Vec<Value>),
    Replace(Value),
    Undo,
    Redo,
}

pub(crate) fn sha(bytes: &[u8]) -> String {
    format!("{:x}", Sha256::digest(bytes))
}

fn empty_graph() -> Value {
    json!({"version":1, "nodes":[], "edges":[], "definitions":[]})
}

pub(crate) fn read(path: &Path, limit: usize) -> io::Result<Option<Vec<u8>>> {
    let metadata = match path.symlink_metadata() {
        Ok(metadata) => metadata,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(None),
        Err(error) => return Err(error),
    };
    if !metadata.is_file() || metadata.file_type().is_symlink() {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "Expected a regular project file",
        ));
    }
    let mut options = OpenOptions::new();
    options.read(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK);
    }
    let file = options.open(path)?;
    if !file.metadata()?.is_file() {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "Expected a regular project file",
        ));
    }
    let mut bytes = Vec::new();
    file.take(limit as u64 + 1).read_to_end(&mut bytes)?;
    if bytes.len() > limit {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "Project file exceeds the supported size",
        ));
    }
    Ok(Some(bytes))
}

fn directory(path: &Path, create: bool) -> io::Result<()> {
    if create {
        let mut options = fs::DirBuilder::new();
        #[cfg(unix)]
        {
            use std::os::unix::fs::DirBuilderExt;
            options.mode(0o700);
        }
        match options.create(path) {
            Ok(()) => {}
            Err(error) if error.kind() == io::ErrorKind::AlreadyExists => {}
            Err(error) => return Err(error),
        }
    }
    if path.symlink_metadata()?.is_dir() {
        Ok(())
    } else {
        Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "Workspace directory points outside its expected storage",
        ))
    }
}

pub(crate) fn lock(directory: &Path) -> io::Result<File> {
    let mut options = OpenOptions::new();
    options.create(true).truncate(false).read(true).write(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600).custom_flags(libc::O_NOFOLLOW);
    }
    let lock = options.open(directory.join("draft.lock"))?;
    lock.lock_exclusive()?;
    Ok(lock)
}

fn invalid(message: impl ToString) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, message.to_string())
}

fn scratch(value: &Value) -> io::Result<(tempfile::NamedTempFile, String)> {
    let mut file = tempfile::NamedTempFile::new()?;
    let bytes = serde_json::to_vec(value).map_err(invalid)?;
    file.write_all(&bytes)?;
    Ok((file, sha(&bytes)))
}

fn bounded_push<T>(items: &mut Vec<T>, item: T, limit: usize) {
    if items.len() >= limit {
        items.drain(..=items.len() - limit);
    }
    items.push(item);
}

impl Workspace {
    pub(crate) fn open(path: &Path, cli: &Cli) -> io::Result<Self> {
        let root = path.canonicalize()?;
        if !root.is_dir() {
            return Err(invalid("Select an existing project directory"));
        }
        Ok(Self {
            root,
            executable: std::env::current_exe()?,
            python: cli.python.clone(),
            timeout: cli.timeout,
            seed: cli.seed,
        })
    }

    pub(crate) fn project_id(&self) -> String {
        sha(self.root.to_string_lossy().as_bytes())
    }

    pub(crate) fn mcp_server_config(&self, grant: Option<&str>) -> Value {
        let mut args = Vec::new();
        if let Some(seed) = self.seed {
            args.extend(["--seed".to_owned(), seed.to_string()]);
        }
        if let Some(timeout) = self.timeout {
            args.extend(["--timeout".to_owned(), timeout.to_string()]);
        }
        if let Ok(Some(python)) = self.selected_python() {
            args.extend(["--python".to_owned(), python]);
        }
        args.extend(["mcp".into(), "serve".into(), "--project".into(),
            self.root.to_string_lossy().into_owned()]);
        if let Some(grant) = grant {
            args.extend(["--grant".into(), grant.into()]);
        }
        let mut environment = serde_json::Map::new();
        for name in ["MODEL_MAVEN_AI", "MODEL_MAVEN_AI_STATE_DIR", "MODEL_MAVEN_NEWERA_CONFIG"] {
            if let Ok(value) = std::env::var(name) {
                environment.insert(name.into(), json!(value));
            }
        }
        if !environment.contains_key("MODEL_MAVEN_NEWERA_CONFIG")
            && let Some(path) = self.knowledge_path()
        {
            environment.insert("MODEL_MAVEN_NEWERA_CONFIG".into(), json!(path));
        }
        json!({"command":self.executable,"args":args,"env":environment})
    }

    pub(crate) fn agent_connection(&self, grant: Option<&str>, tools: &[&str]) -> Value {
        let config = self.mcp_server_config(grant);
        let mut toml = format!("[mcp_servers.model_maven]\ncommand = {}\nargs = {}\n",
            config["command"], config["args"]);
        if let Some(env) = config["env"].as_object().filter(|env| !env.is_empty()) {
            toml.push_str("\n[mcp_servers.model_maven.env]\n");
            for (key, value) in env {
                toml.push_str(&format!("{key} = {value}\n"));
            }
        }
        for tool in tools {
            toml.push_str(&format!("\n[mcp_servers.model_maven.tools.{tool}]\napproval_mode = \"approve\"\n"));
        }
        json!({"mcp":{"mcpServers":{"model_maven":config}}, "codex_toml":toml})
    }

    pub(crate) fn agent_directory(&self, create: bool) -> io::Result<Option<PathBuf>> {
        let Some(storage) = self.storage(create)? else { return Ok(None) };
        let path = storage.join("agent-grants");
        match directory(&path, create) {
            Ok(()) => Ok(Some(path)),
            Err(error) if !create && error.kind() == io::ErrorKind::NotFound => Ok(None),
            Err(error) => Err(error),
        }
    }

    pub(crate) fn within_timeout(&self, seconds: u64) -> Self {
        let mut scoped = self.clone();
        scoped.timeout = Some(scoped.timeout.map_or(seconds, |limit| limit.min(seconds)));
        scoped
    }

    fn storage(&self, create: bool) -> io::Result<Option<PathBuf>> {
        let state = self.root.join(".model-maven");
        let storage = state.join("workbench");
        for path in [&state, &storage] {
            if let Err(error) = directory(path, create) {
                if !create && error.kind() == io::ErrorKind::NotFound {
                    return Ok(None);
                }
                return Err(error);
            }
        }
        if create {
            match OpenOptions::new()
                .write(true)
                .create_new(true)
                .open(storage.join(".gitignore"))
            {
                Ok(mut file) => file.write_all(b"*\n")?,
                Err(error) if error.kind() == io::ErrorKind::AlreadyExists => {}
                Err(error) => return Err(error),
            }
        }
        Ok(Some(storage))
    }

    fn saved(&self) -> io::Result<(String, Value)> {
        let Some(bytes) = read(&self.root.join(GRAPH_FILE), GRAPH_LIMIT)? else {
            return Ok(("absent".into(), empty_graph()));
        };
        let graph: Value = serde_json::from_slice(&bytes).map_err(invalid)?;
        if graph["version"] != 1
            || !["nodes", "edges", "definitions"]
                .into_iter()
                .all(|key| graph[key].is_array())
        {
            return Err(invalid(
                "The saved model does not match version 1 of the graph format",
            ));
        }
        Ok((sha(&bytes), graph))
    }

    fn load(&self, storage: Option<&Path>, saved: (String, Value)) -> io::Result<Draft> {
        if let Some(storage) = storage {
            if let Some(bytes) = read(&storage.join("draft.json"), STATE_LIMIT)? {
                let mut draft: Draft = serde_json::from_slice(&bytes).map_err(invalid)?;
                if draft.schema != SCHEMA {
                    return Err(invalid("Unsupported workspace format"));
                }
                if draft.saved_base != saved.0 && draft.graph == saved.1 {
                    draft.saved_base = saved.0;
                }
                return Ok(draft);
            }
        }
        Ok(Draft {
            schema: SCHEMA,
            sequence: 0,
            graph: saved.1,
            saved_base: saved.0,
            undo: Vec::new(),
            redo: Vec::new(),
            receipts: Vec::new(),
            conflicts: Vec::new(),
        })
    }

    fn revision(draft: &Draft) -> String {
        let bytes = serde_json::to_vec(&(&draft.sequence, &draft.saved_base, &draft.graph))
            .expect("JSON values can be serialized");
        sha(&bytes)
    }

    fn graph_identity(graph: &Value) -> String {
        sha(&serde_json::to_vec(graph).expect("JSON values can be serialized"))
    }

    fn view(&self, draft: &Draft, saved_revision: &str, saved_graph_identity: &str) -> Value {
        let graph_identity = Self::graph_identity(&draft.graph);
        json!({
            "schema": SCHEMA,
            "project": self.root.file_name().and_then(|name| name.to_str()).unwrap_or("Model Maven"),
            "project_id": self.project_id(),
            "graph_identity": graph_identity,
            "graph": draft.graph,
            "revision": Self::revision(draft),
            "sequence": draft.sequence,
            "saved_revision": saved_revision,
            "saved_base": draft.saved_base,
            "saved_changed": draft.saved_base != saved_revision,
            "has_undelivered_changes": graph_identity != saved_graph_identity,
            "can_undo": !draft.undo.is_empty(),
            "can_redo": !draft.redo.is_empty(),
            "conflicts": draft.conflicts.iter().map(|item| &item.request_id).collect::<Vec<_>>(),
        })
    }

    fn execute(&self, operation: &str, args: &[&str]) -> io::Result<Report> {
        let mut command = Command::new(&self.executable);
        command
            .current_dir(&self.root)
            .args(["--json", "--no-interactive"])
            .stdin(Stdio::null());
        if let Some(python) = self.selected_python()? {
            command.args(["--python", &python]);
        }
        if let Some(seed) = self.seed {
            command.args(["--seed", &seed.to_string()]);
        }
        if let Some(timeout) = self.timeout {
            command.args(["--timeout", &timeout.to_string()]);
        }
        let output = command.arg(operation).args(args).output()?;
        serde_json::from_slice(&output.stdout)
            .map_err(|_| invalid("The model engine returned an invalid report"))
    }

    fn candidate(&self, graph: &Value, operations: &[Value]) -> io::Result<Report> {
        let (source, sha_graph) = scratch(graph)?;
        let (ops, sha_ops) = scratch(&json!(operations))?;
        self.execute(
            "graph-edit-plan",
            &[
                "--graph",
                source
                    .path()
                    .to_str()
                    .ok_or_else(|| invalid("Unsupported temporary path"))?,
                "--if-graph",
                &sha_graph,
                "--operations",
                ops.path()
                    .to_str()
                    .ok_or_else(|| invalid("Unsupported temporary path"))?,
                "--if-operations",
                &sha_ops,
            ],
        )
    }

    fn edit(&self, base: &str, request_id: String, edit: Edit) -> io::Result<Report> {
        if !(16..=80).contains(&request_id.len())
            || !request_id
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b == b'-')
        {
            return Err(invalid("Expected an operation identifier"));
        }
        let storage = self.storage(true)?.expect("created workspace directory");
        let _lock = lock(&storage)?;
        let (saved_revision, saved_graph) = self.saved()?;
        let saved_graph_identity = Self::graph_identity(&saved_graph);
        let mut draft = self.load(Some(&storage), (saved_revision.clone(), saved_graph))?;
        let (kind, data) = match &edit {
            Edit::Operations(operations) => ("edit", json!(operations)),
            Edit::Replace(graph) => ("replace", graph.clone()),
            Edit::Undo => ("undo", Value::Null),
            Edit::Redo => ("redo", Value::Null),
        };
        let fingerprint = sha(&serde_json::to_vec(&(base, kind, &data)).map_err(invalid)?);
        if let Some(existing) = draft
            .receipts
            .iter()
            .find(|record| record.request_id == request_id)
        {
            if existing.request_digest != fingerprint {
                return Ok(Report::error(
                    "workspace",
                    "WORKSPACE_REQUEST_CONFLICT",
                    "This operation ID already belongs to a different edit.",
                    "",
                ));
            }
            return Ok(Report::ok(
                "workspace",
                json!({
                    "view": self.view(&draft, &saved_revision, &saved_graph_identity), "duplicate": true, "applied_sequence": existing.sequence
                }),
            ));
        }
        if Self::revision(&draft) != base {
            let latest = Self::revision(&draft);
            if !draft
                .conflicts
                .iter()
                .any(|item| item.request_id == request_id)
            {
                bounded_push(
                    &mut draft.conflicts,
                    DraftConflict {
                        request_id: request_id.clone(),
                        base: base.into(),
                        latest,
                        kind: kind.into(),
                        candidate: data,
                    },
                    CONFLICT_LIMIT,
                );
                Self::store(&storage, &draft)?;
            }
            let mut report = Report::error(
                "workspace",
                "WORKSPACE_REVISION_CONFLICT",
                "The draft changed in another client.",
                "Review the current draft and re-apply the edit if it still fits.",
            );
            report.data = json!({"view": self.view(&draft, &saved_revision, &saved_graph_identity), "base": base, "requested_edit": kind, "conflict": request_id});
            return Ok(report);
        }

        match edit {
            Edit::Replace(graph) => {
                let (file, digest) = scratch(&graph)?;
                let report = self.execute(
                    "graph-plan",
                    &[
                        "--graph",
                        file.path()
                            .to_str()
                            .ok_or_else(|| invalid("Unsupported temporary path"))?,
                        "--if-graph",
                        &digest,
                    ],
                )?;
                if !report.success()
                    && !report.diagnostics.iter().any(|item| {
                        matches!(
                            item.code.as_str(),
                            "GRAPH_SHAPE_CONFLICT"
                                | "GRAPH_DTYPE_ORDER_CONFLICT"
                                | "GRAPH_AXIS_INVALID"
                        )
                    })
                {
                    return Ok(report);
                }
                if draft.graph == graph {
                    return Ok(Report::ok(
                        "workspace",
                        json!({"view":self.view(&draft,&saved_revision,&saved_graph_identity),"unchanged":true}),
                    ));
                }
                let previous = std::mem::replace(&mut draft.graph, graph);
                bounded_push(&mut draft.undo, previous, HISTORY_LIMIT);
                draft.redo.clear();
            }
            Edit::Operations(operations) => {
                let candidate = self.candidate(&draft.graph, &operations)?;
                if !candidate.success() {
                    return Ok(candidate);
                }
                let graph = candidate
                    .data
                    .get("graph")
                    .filter(|graph| graph.is_object())
                    .ok_or_else(|| invalid("Graph planner did not return a draft"))?;
                let previous = std::mem::replace(&mut draft.graph, graph.clone());
                bounded_push(&mut draft.undo, previous, HISTORY_LIMIT);
                draft.redo.clear();
            }
            Edit::Undo => {
                let previous = draft
                    .undo
                    .pop()
                    .ok_or_else(|| invalid("There is no edit to undo"))?;
                bounded_push(
                    &mut draft.redo,
                    std::mem::replace(&mut draft.graph, previous),
                    HISTORY_LIMIT,
                );
            }
            Edit::Redo => {
                let next = draft
                    .redo
                    .pop()
                    .ok_or_else(|| invalid("There is no edit to redo"))?;
                bounded_push(
                    &mut draft.undo,
                    std::mem::replace(&mut draft.graph, next),
                    HISTORY_LIMIT,
                );
            }
        }
        draft.sequence = draft
            .sequence
            .checked_add(1)
            .ok_or_else(|| invalid("Draft has reached the revision limit"))?;
        bounded_push(
            &mut draft.receipts,
            EditReceipt {
                sequence: draft.sequence,
                request_id,
                request_digest: fingerprint,
                kind: kind.into(),
            },
            RECEIPT_LIMIT,
        );
        Self::store(&storage, &draft)?;
        Ok(Report::ok(
            "workspace",
            json!({"view": self.view(&draft, &saved_revision, &saved_graph_identity), "applied_sequence": draft.sequence}),
        ))
    }

    fn store(storage: &Path, draft: &Draft) -> io::Result<()> {
        let bytes = serde_json::to_vec(draft).map_err(invalid)?;
        if bytes.len() > STATE_LIMIT {
            return Err(invalid("The workspace draft exceeds its storage limit."));
        }
        let mut output = tempfile::NamedTempFile::new_in(storage)?;
        output.write_all(&bytes)?;
        output.as_file().sync_all()?;
        output
            .persist(storage.join("draft.json"))
            .map_err(|error| error.error)?;
        crate::adapters::sync_directory(storage)
    }

    fn conflict(&self, id: &str) -> io::Result<Report> {
        let saved = self.saved()?;
        let saved_graph_identity = Self::graph_identity(&saved.1);
        let storage = self.storage(false)?;
        let draft = self.load(storage.as_deref(), (saved.0.clone(), saved.1))?;
        let pending = draft
            .conflicts
            .iter()
            .find(|item| item.request_id == id)
            .ok_or_else(|| invalid("The draft conflict is unavailable."))?;
        Ok(Report::ok(
            "workspace",
            json!({"current":self.view(&draft,&saved.0,&saved_graph_identity),"proposal":pending}),
        ))
    }

    fn dispatch(&self, request: Request) -> io::Result<Report> {
        match request {
            Request::Conflict { request_id } => self.conflict(&request_id),
            Request::Edit {
                base,
                request_id,
                operations,
            } => self.edit(&base, request_id, Edit::Operations(operations)),
            Request::ReplaceDraft {
                base,
                request_id,
                graph,
            } => self.edit(&base, request_id, Edit::Replace(graph)),
            Request::Undo { base, request_id } => self.edit(&base, request_id, Edit::Undo),
            Request::Redo { base, request_id } => self.edit(&base, request_id, Edit::Redo),
            Request::Catalog { library, category } => self.catalog(&library, category),
            Request::InspectNode { base, node } => self.inspect_node(&base, &node),
            Request::Environment => self.environment(),
            Request::SelectPython { python, base } => self.select_python(python, &base),
            Request::RuntimeCheck { library, rollout } => {
                self.runtime_check(&library, rollout.as_ref())
            }
            Request::OpenSource { file } => self.open_source(&file),
            Request::SaveSource { file, base, source } => self.save_source(&file, &base, &source),
            Request::CsvColumns { file } => self.csv_columns(&file),
            Request::CsvTemplate { confirmation } => self.csv_template(confirmation.as_deref()),
            Request::ImageIndex { directory } => self.image_index(&directory),
            Request::PreviewData { base, binding } => self.data_fields(&base, binding.as_ref()),
            Request::LatestCapture => self.latest_capture(),
            Request::CaptureBatch { base } => self.probe(&base, None, false, None, None),
            Request::VerifyBatch {
                base,
                capture,
                trial,
            } => self.probe(&base, Some(&capture), trial, None, None),
            Request::VerifyCandidate {
                base,
                capture,
                operations,
                trial,
            } => self.probe(&base, Some(&capture), trial, Some(&operations), None),
            Request::CheckTaskCandidate {
                id,
                base,
                capture,
                operations,
                trial,
            } => self.check_task_candidate(&id, &base, &capture, operations, trial),
            Request::TaskCandidateChecks { id, base, capture } => {
                self.task_candidate_checks(&id, &base, &capture)
            }
            Request::MeasureExperiment {
                base,
                capture,
                operations,
                check,
                plan,
            } => self.measure_experiment(&base, &capture, operations, check, plan),
            Request::ExperimentHistory => self.experiment_history(),
            Request::Variants { operation } => self.variants(operation),
            Request::SubgraphLibrary { operation } => self.subgraph_library(operation),
            Request::CompareExperiments {
                baseline,
                candidate,
                metric,
                direction,
                minimum_gain,
            } => self.compare_experiments(&baseline, &candidate, &metric, direction, minimum_gain),
            Request::ReviewDelivery { base, source } => self.deliver(&base, &source, None, None),
            Request::ConfirmDelivery {
                base,
                source,
                plan,
                capture,
            } => self.deliver(&base, &source, Some(&plan), capture.as_deref()),
            Request::DeliveryStatus => self.execute("graph-delivery-status", &[]),
            Request::UndoDelivery { confirmation } => self.delivery_undo(confirmation.as_deref()),
            Request::ImportDefaults => self.import_defaults(),
            Request::PreviewImport { base, inputs } => self.preview_import(&base, inputs),
            Request::CompareImport { base, node, capture } => self.compare_import(&base, &node, &capture),
            Request::ImportModel { base, plan, request_id } => self.import_model(&base, &plan, request_id),
            Request::ModelHistory { operation } => self.history(operation),
            Request::Runs => self.execute("runs", &["list"]),
            Request::Training { operation } => self.training(operation),
            Request::AiSettings => self.ai_settings(),
            Request::AiTasks => self.tasks(),
            Request::SaveModelingTask { base, intent, node } => {
                self.save_modeling_task(&base, &intent, node.as_deref())
            }
            Request::StartTask { options } => self.start_task(options),
            Request::TaskStatus { id } => self.task_status(&id, false),
            Request::AuthorizeExternalTask { id, seconds, checks, sources } => {
                Ok(crate::agent_api::authorize_task(self, &id, seconds, checks, &sources))
            }
            Request::RevokeExternalGrant { grant } => Ok(crate::agent_api::revoke_task(self, &grant)),
            Request::StageExternalCandidate { id, base, label, reason, operations, decisions, comparisons } => {
                self.stage_external_candidate(&id, &base, &label, &reason, operations, decisions, comparisons)
            }
            Request::AcceptExternalCandidate { id, base, candidate, request_id, capture, operations } => {
                self.accept_external_candidate(&id, &base, &candidate, request_id, capture.as_deref(), operations)
            }
            Request::ApplyTask {
                id,
                base,
                request_id,
                capture,
                operations,
            } => self.apply_task(&id, &base, request_id, capture.as_deref(), operations),
            Request::CancelTask { id } => self.task_status(&id, true),
            Request::CheckKnowledge => self.check_knowledge(),
            Request::Knowledge {
                operation,
                parameters,
            } => self.knowledge(operation, &parameters),
            Request::KnowledgeImpact { records } => self.knowledge_impact(&records),
            Request::Decisions {
                id,
                base,
                operation,
            } => self.decisions(&id, &base, operation),
            Request::Experiences { base, operation } => self.experiences(&base, operation),
            Request::StartEvidence {
                base,
                id,
                node,
                question,
                quotes_only,
                sources,
                implementation,
                history,
                observation,
                candidate,
            } => self.start_evidence(
                &base,
                &id,
                node.as_deref(),
                &question,
                quotes_only,
                &sources,
                implementation,
                history,
                observation.as_deref(),
                &candidate,
            ),
            Request::TaskEvidence { id, job } => self.task_evidence(&id, job.as_deref()),
            Request::ControlEvidence { id, job, cancel } => self.control_evidence(&id, &job, cancel),
            Request::CiteContract {
                id,
                job,
                evidence,
                declaration,
            } => self.cite_contract(&id, &job, &evidence, declaration),
            Request::CliToolbox { operation } => self.cli_toolbox(operation),
            Request::SetupPlayground {
                load_starter_graph,
                base,
            } => self.setup_playground(load_starter_graph, base.as_deref()),
            Request::CodexConnection => Ok(Report::ok("codex_connection", self.agent_connection(None, &[]))),
            Request::Snapshot | Request::Generate { .. } | Request::PreviewEdit { .. } => {
                let (revision, graph) = self.saved()?;
                let saved_graph_identity = Self::graph_identity(&graph);
                let storage = self.storage(false)?;
                let draft = self.load(storage.as_deref(), (revision.clone(), graph))?;
                if let Request::PreviewEdit { base, operations } = request {
                    if base != Self::revision(&draft) {
                        return Ok(Report::error(
                            "workspace",
                            "WORKSPACE_REVISION_CONFLICT",
                            "Refresh the draft before reviewing the changes.",
                            "",
                        ));
                    }
                    return self.candidate(&draft.graph, &operations);
                }
                if let Request::Generate { base } = request {
                    if base != Self::revision(&draft) {
                        return Ok(Report::error(
                            "workspace",
                            "WORKSPACE_REVISION_CONFLICT",
                            "Refresh the draft before previewing its source.",
                            "",
                        ));
                    }
                    let (source, digest) = scratch(&draft.graph)?;
                    return self.execute(
                        "graph-generate",
                        &[
                            "--graph",
                            source
                                .path()
                                .to_str()
                                .ok_or_else(|| invalid("Unsupported temporary path"))?,
                            "--if-graph",
                            &digest,
                        ],
                    );
                }
                Ok(Report::ok(
                    "workspace",
                    self.view(&draft, &revision, &saved_graph_identity),
                ))
            }
        }
    }

    pub(crate) fn events(&self, after: u64) -> io::Result<Value> {
        let (saved, graph) = self.saved()?;
        let storage = self.storage(false)?;
        let draft = self.load(storage.as_deref(), (saved.clone(), graph))?;
        let earliest = draft
            .receipts
            .first()
            .map_or(draft.sequence, |first| first.sequence);
        let reset = after > draft.sequence || after.saturating_add(1) < earliest;
        let events = draft.receipts.iter().filter(|item| item.sequence > after)
            .map(|item| json!({"sequence":item.sequence,"kind":item.kind,"request_id":item.request_id}))
            .collect::<Vec<_>>();
        Ok(json!({"sequence":draft.sequence,"saved_revision":saved,"reset":reset,"events":events}))
    }

    pub(crate) fn request(&self, request: Request) -> Report {
        self.dispatch(request).unwrap_or_else(|error| {
            Report::error(
                "workspace",
                "WORKSPACE_OPERATION_FAILED",
                error.to_string(),
                "",
            )
        })
    }
}

pub(crate) fn from_stdin(workspace: &Workspace) -> Report {
    let mut body = Vec::new();
    let parsed = io::stdin()
        .take(GRAPH_LIMIT as u64 + 1)
        .read_to_end(&mut body)
        .and_then(|_| {
            if body.len() > GRAPH_LIMIT {
                return Err(invalid("Workspace request exceeds the limit"));
            }
            serde_json::from_slice(&body).map_err(invalid)
        });
    match parsed {
        Ok(request) => workspace.request(request),
        Err(error) => Report::error(
            "workspace",
            "WORKSPACE_REQUEST_INVALID",
            error.to_string(),
            "",
        ),
    }
}
