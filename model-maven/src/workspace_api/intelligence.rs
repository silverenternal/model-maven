use super::*;
use std::ffi::OsStr;

#[derive(Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub(crate) enum DecisionOperation {
    Read,
    Refresh,
    Save {
        specification: Value,
    },
    Run {
        decision: String,
        version: u64,
    },
    Collect {
        decision: String,
        version: u64,
        job: String,
    },
}

#[derive(Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub(crate) enum ExperienceOperation {
    Resolve {
        record: String,
        document: String,
    },
    Search {
        intent: String,
        anchor: Option<String>,
        subgraph: bool,
    },
    Inspect {
        evidence: Value,
        citation: String,
    },
    Adapt {
        evidence: Value,
        citation: String,
        prefix: String,
        mapping: Value,
        factories: Value,
    },
    List,
    Withdraw {
        record: String,
    },
    Share {
        task: String,
        check: String,
        title: String,
        anchor: Option<String>,
        nodes: Vec<String>,
        confirmation: Option<String>,
    },
}

#[derive(Deserialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum KnowledgeOperation {
    Capabilities,
    Scope,
    Sources,
    Discover,
    Coverage,
    Preview,
    Commit,
    Status,
    Delta,
    Stage,
    Check,
    Preflight,
    Publish,
    Activate,
    Register,
    Rename,
    Withdraw,
    Track,
}

impl KnowledgeOperation {
    fn label(&self) -> &'static str {
        match self {
            Self::Capabilities => "capabilities",
            Self::Scope => "scope",
            Self::Sources => "sources",
            Self::Discover => "discover",
            Self::Coverage => "coverage",
            Self::Preview => "preview",
            Self::Commit => "commit",
            Self::Status => "status",
            Self::Delta => "delta",
            Self::Stage => "stage",
            Self::Check => "check",
            Self::Preflight => "preflight",
            Self::Publish => "publish",
            Self::Activate => "activate",
            Self::Track => "track",
            Self::Register => "register",
            Self::Rename => "rename",
            Self::Withdraw => "withdraw",
        }
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct StartTask {
    base: String,
    intent: String,
    guidance: Option<String>,
    node: Option<String>,
    id: Option<String>,
    provider: Provider,
    seconds: u16,
    retrieval: Retrieval,
    observation: Option<String>,
    #[serde(default)]
    checks: u8,
    #[serde(default)]
    stage: TaskStage,
    #[serde(default)]
    sources: Vec<String>,
    #[serde(default = "enabled")]
    implementation: bool,
    #[serde(default = "enabled")]
    history: bool,
    #[serde(default)]
    transfer: bool,
}

pub(super) fn enabled() -> bool {
    true
}

#[derive(Clone, Copy, Default, PartialEq, Deserialize)]
#[serde(rename_all = "snake_case")]
enum TaskStage {
    #[default]
    Design,
    Compare,
    Contracts,
    Diagnose,
}

impl TaskStage {
    fn label(self) -> &'static str {
        match self {
            Self::Design => "design",
            Self::Compare => "compare",
            Self::Contracts => "contracts",
            Self::Diagnose => "diagnose",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Deserialize)]
#[serde(rename_all = "snake_case")]
enum Retrieval {
    Off,
    Quotes,
    Linked,
}

impl Retrieval {
    fn label(self) -> &'static str {
        match self {
            Self::Off => "off",
            Self::Quotes => "quotes",
            Self::Linked => "linked",
        }
    }
}

#[derive(Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
enum Provider {
    Codex { model: Option<String> },
    Ollama { model: String, endpoint: String },
}

fn evidence_question(question: &str, observation: Option<&Value>) -> String {
    let mut terms = Vec::new();
    if let Some(proof) = observation {
        for field in [&proof["check"]["kind"], &proof["code"], &proof["node"], &proof["split"], &proof["torch"]] {
            if let Some(term) = field.as_str() {
                terms.push(term);
            }
        }
        terms.extend(proof["check"]["definitions"].as_array().into_iter().flatten().take(3).filter_map(Value::as_str));
        for signal in proof["signals"].as_array().into_iter().flatten().take(3) {
            for key in ["definition", "finding"] {
                if let Some(term) = signal[key].as_str() {
                    terms.push(term);
                }
            }
        }
    }
    let prefix: String = terms.join(" ").chars().take(140).collect();
    let combined = format!("{prefix} {question}");
    let query = combined.trim();
    let mut end = query.len().min(420);
    while !query.is_char_boundary(end) {
        end -= 1;
    }
    query[..end].to_owned()
}

fn id_valid(id: &str) -> bool {
    id.len() == 32
        && id
            .bytes()
            .all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte))
}

fn task_id() -> io::Result<String> {
    let mut bytes = [0u8; 16];
    getrandom::fill(&mut bytes).map_err(|error| io::Error::other(error.to_string()))?;
    Ok(bytes.iter().map(|byte| format!("{byte:02x}")).collect())
}

fn text_path(value: &Path) -> io::Result<&str> {
    value.to_str().ok_or_else(|| invalid("Unsupported path"))
}

fn command_path(filename: &OsStr) -> Option<PathBuf> {
    let explicit = Path::new(filename);
    if explicit.is_absolute() {
        return explicit.is_file().then(|| explicit.to_owned());
    }
    std::env::var_os("PATH")
        .into_iter()
        .flat_map(|path| std::env::split_paths(&path).collect::<Vec<_>>())
        .map(|directory| directory.join(explicit))
        .find_map(|path| if path.is_file() { Some(path) } else { None })
}

fn codex() -> Option<PathBuf> {
    let configured = std::env::var_os("MODEL_MAVEN_CODEX");
    let implied = if cfg!(windows) { "codex.exe" } else { "codex" };
    command_path(configured.as_deref().unwrap_or_else(|| OsStr::new(implied)))
}

fn result(operation: &str, payload: Value, accepted: &[&str]) -> Report {
    let status = payload["status"].as_str().unwrap_or("unavailable");
    if accepted.contains(&status) {
        return Report::ok(operation, payload);
    }
    let mut report = Report::error(
        operation,
        match status {
            "conflict" => "WORKSPACE_TASK_CONFLICT",
            "missing_turn" => "WORKSPACE_AI_TASK_MISSING",
            "invalid_turn" => "WORKSPACE_AI_REQUEST_INVALID",
            _ => "WORKSPACE_AI_UNAVAILABLE",
        },
        format!("Modeling task: {status}"),
        "",
    );
    report.data = payload;
    report
}

impl Workspace {
    fn review_draft(&self, base: &str) -> io::Result<Draft> {
        let storage = self.storage(false)?;
        let draft = self.load(storage.as_deref(), self.saved()?)?;
        if Self::revision(&draft) != base {
            return Err(invalid("Review the current draft first"));
        }
        Ok(draft)
    }

    pub(super) fn decisions(
        &self,
        id: &str,
        base: &str,
        operation: DecisionOperation,
    ) -> io::Result<Report> {
        if !id_valid(id) {
            return Err(invalid("Select a saved modeling task"));
        }
        let draft = self.review_draft(base)?;
        let graph = Self::graph_identity(&draft.graph);
        let directory = self
            .ai_path(false)?
            .ok_or_else(|| invalid("Save the modeling task first"))?;
        let path = text_path(&directory)?;
        if matches!(operation, DecisionOperation::Read) {
            return Ok(result(
                "workspace_decisions",
                self.native(&["ai-task-decisions", "read", path, id, &graph], None)?,
                &["ready"],
            ));
        }
        let journal = crate::ai::task_journal(&directory, false);
        let mut input = json!({"revision":journal["journal"]["revision"],"graph":graph,"facts":{"graph":draft.graph},"newera_config":self.knowledge_path()});
        let label = match operation {
            DecisionOperation::Refresh => "refresh-evidence",
            DecisionOperation::Save { specification } => {
                input["specification"] = specification;
                "save"
            }
            DecisionOperation::Run { decision, version } => {
                input["decision"] = json!(decision);
                input["version"] = json!(version);
                "run"
            }
            DecisionOperation::Collect {
                decision,
                version,
                job,
            } => {
                input["decision"] = json!(decision);
                input["version"] = json!(version);
                input["job"] = json!(job);
                "collect"
            }
            DecisionOperation::Read => unreachable!(),
        };
        let received = self.native(&["ai-task-decisions", label, path, id], Some(&input))?;
        Ok(result(
            "workspace_decisions",
            received,
            &["ready", "queued", "running", "complete"],
        ))
    }

    pub(super) fn experiences(
        &self,
        base: &str,
        operation: ExperienceOperation,
    ) -> io::Result<Report> {
        let config = self
            .knowledge_path()
            .ok_or_else(|| invalid("Configure scoped NewEra knowledge"))?;
        let draft = self.review_draft(base)?;
        let (label, body) = match operation {
            ExperienceOperation::Resolve { record, document } => (
                "resolve", json!({"record":record,"document":document}),
            ),
            ExperienceOperation::Search {
                intent,
                anchor,
                subgraph,
            } => {
                let scope = crate::ai::newera_scope(&config);
                let runtime = self.experience_runtime(&draft.graph)?;
                let torch = runtime["pytorch_version"]
                    .as_str()
                    .ok_or_else(|| invalid("Select a working PyTorch environment"))?;
                let mut context = crate::ai::workspace_experience_context(
                    &config,
                    &draft.graph,
                    anchor.as_deref(),
                    &intent,
                    torch,
                    &scope["snapshot_id"],
                );
                if context.is_null() {
                    return Err(invalid("Review a supported destination graph"));
                }
                if subgraph {
                    context["transfer"] = json!("editable_subgraph");
                }
                ("search", json!({"project_experience":context}))
            }
            ExperienceOperation::Inspect { evidence, citation } => (
                "adapt-subgraph",
                json!({"evidence":evidence,"citation":citation,"inspect_only":true}),
            ),
            ExperienceOperation::Adapt {
                evidence,
                citation,
                prefix,
                mapping,
                mut factories,
            } => {
                let runtime = self.experience_runtime(&draft.graph)?;
                if let Some(rows) = factories.as_object_mut() {
                    for entry in rows.values_mut() {
                        if let Some(fields) = entry.as_object_mut() {
                            fields.insert(
                                "runtime_version".into(),
                                runtime["pytorch_version"].clone(),
                            );
                        }
                    }
                }
                (
                    "adapt-subgraph",
                    json!({"evidence":evidence,"citation":citation,"graph":draft.graph,
                    "prefix":prefix,"mapping":mapping,"factories":factories,"runtime":runtime}),
                )
            }
            ExperienceOperation::List => ("list", json!({})),
            ExperienceOperation::Withdraw { record } => ("withdraw", json!({"id":record})),
            ExperienceOperation::Share {
                task,
                check,
                title,
                anchor,
                nodes,
                confirmation,
            } => {
                return self.share_subgraph(
                    &config,
                    base,
                    &draft.graph,
                    &task,
                    &check,
                    &title,
                    anchor.as_deref(),
                    nodes,
                    confirmation.as_deref(),
                );
            }
        };
        let (temp, _) = scratch(&body)?;
        let response = crate::ai::newera_experience(&config, label, temp.path());
        Ok(result(
            "workspace_experience",
            response,
            &[
                "ready",
                "found",
                "no_matches",
                "withdrawn",
                "already_withdrawn",
            ],
        ))
    }

    pub(super) fn experience_runtime(&self, graph: &Value) -> io::Result<Value> {
        let observed = self.observed_report(graph)?;
        if observed["data"]["runtime"]["pytorch_version"].is_string() {
            return Ok(observed["data"]["runtime"].clone());
        }
        let report = self.execute("env", &["probe", "--library", "torch"])?;
        let probe = &report.data["probes"][0];
        if !report.success()
            || probe["status"] != "imported"
            || !probe["import_version"].is_string()
        {
            return Err(invalid(
                "Select a Python environment with PyTorch for this transfer",
            ));
        }
        Ok(json!({"pytorch_version":probe["import_version"]}))
    }

    fn share_subgraph(
        &self,
        config: &Path,
        base: &str,
        graph: &Value,
        task: &str,
        check: &str,
        title: &str,
        anchor: Option<&str>,
        nodes: Vec<String>,
        confirmation: Option<&str>,
    ) -> io::Result<Report> {
        if !id_valid(task)
            || check.len() != 64
            || !check.bytes().all(|byte| byte.is_ascii_hexdigit())
            || nodes.is_empty()
        {
            return Err(invalid(
                "Choose a verified candidate and the blocks to share",
            ));
        }
        let storage = self
            .storage(false)?
            .ok_or_else(|| invalid("Run a verified candidate check first"))?;
        let rows = self.candidate_records(&storage.join("candidate-checks").join(task))?;
        let runtime = self.runtime_key()?;
        let receipt = rows
            .iter()
            .find(|row| {
                row["key"] == check
                    && row["base"] == base
                    && row["runtime"] == runtime
                    && row["report"]["status"] == "success"
                    && self.observed_factories_current(&row["report"]["data"]["observed_factories"])
            })
            .ok_or_else(|| invalid("The selected candidate check needs to be rerun"))?;
        let operations = receipt["operations"]
            .as_array()
            .ok_or_else(|| invalid("Candidate operations are missing"))?;
        let candidate = self.candidate(graph, operations)?;
        if !candidate.success() {
            return Ok(candidate);
        }
        let body = json!({"base":graph,"candidate":candidate.data["graph"],"receipt":receipt["report"]["data"],
            "anchor":anchor,"title":title,"selected_nodes":nodes,
            "share":{"subgraph":true,"observations":false,"research_note":false,"changes":false}});
        let (temp, plan) = scratch(&body)?;
        if confirmation.is_some_and(|value| value != plan) {
            return Err(invalid("The publish review has changed"));
        }
        let operation = if confirmation.is_some() {
            "publish"
        } else {
            "prepare"
        };
        let mut response = crate::ai::newera_experience(config, operation, temp.path());
        if response["status"] == "ready" {
            response["confirmation"] = json!(plan);
        }
        Ok(result(
            "workspace_experience",
            response,
            &["ready", "published", "already_published"],
        ))
    }
    fn ai_path(&self, create: bool) -> io::Result<Option<PathBuf>> {
        let explicit = std::env::var_os("MODEL_MAVEN_AI_STATE_DIR").map(PathBuf::from);
        let base = if let Some(explicit) = explicit.filter(|path| path.is_absolute()) {
            explicit
        } else {
            let state = std::env::var_os("XDG_STATE_HOME")
                .map(PathBuf::from)
                .filter(|path| path.is_absolute())
                .or_else(|| {
                    if cfg!(windows) {
                        std::env::var_os("LOCALAPPDATA").map(PathBuf::from)
                    } else {
                        std::env::var_os("HOME")
                            .map(|home| PathBuf::from(home).join(".local/state"))
                    }
                })
                .ok_or_else(|| invalid("Configure a local AI state directory"))?;
            state
                .join(if cfg!(windows) { "nvim-data" } else { "nvim" })
                .join("model-maven/ai")
        };
        let root_id = sha(self.root.to_string_lossy().as_bytes());
        let path = base.join(root_id);
        if create && !base.is_dir() {
            let mut folders = fs::DirBuilder::new();
            folders.recursive(true);
            #[cfg(unix)]
            {
                use std::os::unix::fs::DirBuilderExt;
                folders.mode(0o700);
            }
            folders.create(&base)?;
        }
        match directory(&path, create) {
            Ok(()) => Ok(Some(path)),
            Err(error) if !create && error.kind() == io::ErrorKind::NotFound => Ok(None),
            Err(error) => Err(error),
        }
    }

    pub(crate) fn ensure_local_knowledge(&self, in_process: bool) -> Option<PathBuf> {
        if let Some(raw) = std::env::var_os("MODEL_MAVEN_NEWERA_CONFIG") {
            let text = raw.to_string_lossy();
            if matches!(text.trim(), "0" | "false" | "off") {
                return None;
            }
            let path = PathBuf::from(raw);
            return path.is_absolute().then_some(path);
        }
        if std::env::var_os("MODEL_MAVEN_AI").as_deref() == Some(OsStr::new("0")) {
            return None;
        }
        let state_dir = self.ai_path(true).ok().flatten()?;
        let py = self.selected_python().ok().flatten();
        crate::ai::local_newera::ensure_for_workspace(
            &state_dir,
            &self.root,
            py.as_deref(),
            in_process,
        )
        .ok()
    }

    pub(crate) fn sync_local_knowledge(&self) -> io::Result<Value> {
        if std::env::var_os("MODEL_MAVEN_NEWERA_CONFIG").is_some() {
            return Ok(json!({"mode":"external_passthrough"}));
        }
        let state_dir = self
            .ai_path(true)?
            .ok_or_else(|| invalid("Configure a local AI state directory"))?;
        let py = self.selected_python().ok().flatten();
        crate::ai::local_newera::sync_workspace_corpus(&state_dir, &self.root, py.as_deref())
    }

    pub(super) fn knowledge_path(&self) -> Option<PathBuf> {
        self.ensure_local_knowledge(false)
    }

    fn native(&self, args: &[&str], input: Option<&Value>) -> io::Result<Value> {
        let mut command = Command::new(&self.executable);
        command
            .current_dir(&self.root)
            .args(args)
            .stdout(Stdio::piped())
            .stderr(Stdio::null());
        command.stdin(if input.is_some() {
            Stdio::piped()
        } else {
            Stdio::null()
        });
        let mut child = command.spawn()?;
        if let Some(input) = input {
            let mut writer = child.stdin.take().expect("child stdin piped");
            if let Err(error) = serde_json::to_writer(&mut writer, input) {
                drop(writer);
                let _ = child.kill();
                let _ = child.wait();
                return Err(invalid(error));
            }
        }
        let result = child.wait_with_output()?;
        serde_json::from_slice(&result.stdout)
            .map_err(|_| invalid("The AI runtime did not return a structured result"))
    }

    pub(super) fn ai_settings(&self) -> io::Result<Report> {
        let disabled = std::env::var_os("MODEL_MAVEN_AI").as_deref() == Some(OsStr::new("0"));
        let newera = self
            .knowledge_path()
            .map(|path| crate::ai::newera_scope(&path));
        Ok(Report::ok(
            "workspace_ai",
            json!({
                "enabled":!disabled, "providers":[
                    {"id":"codex","available":!disabled && codex().is_some(),"model_required":false},
                    {"id":"ollama","available":!disabled,"model_required":true,"endpoint_required":true}
                ],
                "knowledge":newera,
            }),
        ))
    }

    pub(super) fn tasks(&self) -> io::Result<Report> {
        let reply = match self.ai_path(false)? {
            Some(path) => crate::ai::task_journal(&path, false),
            None => json!({"status":"ready","journal":{"schema":1,"revision":0,"tasks":[]}}),
        };
        Ok(result("workspace_ai", reply, &["ready"]))
    }

    pub(super) fn save_modeling_task(
        &self,
        base: &str,
        intent: &str,
        node: Option<&str>,
    ) -> io::Result<Report> {
        let intent = intent.split_whitespace().collect::<Vec<_>>().join(" ");
        if intent.is_empty() || intent.len() > 2048 {
            return Err(invalid("Describe the modeling task in up to 2048 bytes"));
        }
        let storage = self.storage(true)?.expect("workspace storage initialized");
        let _guard = lock(&storage)?;
        let draft = self.load(Some(&storage), self.saved()?)?;
        if Self::revision(&draft) != base {
            return Err(invalid("Reopen the current draft first"));
        }
        if node.is_some_and(|id| {
            !draft.graph["nodes"]
                .as_array()
                .is_some_and(|nodes| nodes.iter().any(|node| node["id"] == id))
        }) {
            return Err(invalid("Select a block in the current draft"));
        }
        let path = self.ai_path(true)?.expect("AI state directory created");
        let stored = crate::ai::task_journal(&path, false);
        if stored["status"] != "ready" {
            return Ok(result("workspace_ai", stored, &["ready"]));
        }
        let mut journal = stored["journal"].clone();
        let tasks = journal["tasks"]
            .as_array_mut()
            .ok_or_else(|| invalid("Task journal is missing"))?;
        if tasks.len() >= 20 {
            return Err(invalid("The task journal is full"));
        }
        let id = task_id()?;
        tasks.insert(
            0,
            json!({"id":id,"intent":intent,"graph":Self::graph_identity(&draft.graph),
            "stage":"design","state":"ready","steps":[],"anchor":node}),
        );
        journal["active"] = json!(id);
        let mut reply = self.native(
            &["ai-task-journal", "write", text_path(&path)?],
            Some(&journal),
        )?;
        reply["task"] = json!(id);
        Ok(result("workspace_ai", reply, &["ready"]))
    }

    fn provider(&self, provider: Provider) -> io::Result<Value> {
        if std::env::var_os("MODEL_MAVEN_AI").as_deref() == Some(OsStr::new("0")) {
            return Err(invalid("AI is disabled for this workspace"));
        }
        match provider {
            Provider::Codex { model } => {
                let executable =
                    codex().ok_or_else(|| invalid("Select an installed Codex runtime"))?;
                Ok(json!({"kind":"codex","executable":executable,"model":model}))
            }
            Provider::Ollama { model, endpoint } => {
                Ok(json!({"kind":"ollama","model":model,"endpoint":endpoint}))
            }
        }
    }

    pub(super) fn start_task(&self, options: StartTask) -> io::Result<Report> {
        let intent = options
            .intent
            .split_whitespace()
            .collect::<Vec<_>>()
            .join(" ");
        if intent.is_empty() || intent.len() > 2048 {
            return Err(invalid("Describe a task in up to 2048 bytes"));
        }
        let guidance = options
            .guidance
            .as_deref()
            .map(str::trim)
            .filter(|value| !value.is_empty());
        if guidance.is_some_and(|value| value.len() > 1024 || value.chars().any(char::is_control)) {
            return Err(invalid("Use up to 1024 bytes of stage guidance"));
        }
        if !(30..=600).contains(&options.seconds) || options.checks > 12 {
            return Err(invalid(
                "Choose 30 to 600 seconds and up to 12 temporary checks",
            ));
        }
        if options.transfer && options.retrieval != Retrieval::Linked {
            return Err(invalid("Select linked evidence to search for reusable subgraphs"));
        }
        let provider = self.provider(options.provider)?;
        let saved = self.saved()?;
        let storage = self.storage(false)?;
        let draft = self.load(storage.as_deref(), saved)?;
        if Self::revision(&draft) != options.base {
            return Ok(Report::error(
                "workspace_ai",
                "WORKSPACE_REVISION_CONFLICT",
                "The graph changed while preparing the task.",
                "",
            ));
        }
        let observation = options.observation.as_deref()
            .map(|id| self.decision_observation(&options.base, id)).transpose()?;
        let graph_identity = Self::graph_identity(&draft.graph);
        let node = options.node.as_ref().and_then(|id| {
            draft.graph["nodes"]
                .as_array()?
                .iter()
                .find(|node| node["id"] == *id)
        });
        let selection = node.map_or_else(
            || json!({"kind":"graph"}),
            |node| {
                let definition = draft.graph["definitions"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .find(|item| item["id"] == node["definition"]);
                json!({"kind":node["kind"],"id":node["id"],
                "factory":definition.map(|item| &item["factory"]),
                "parameters":definition.map(|item| &item["params"])})
            },
        );
        let directory = self.ai_path(true)?.expect("AI state directory created");
        let directory_arg = text_path(&directory)?;
        let stored = crate::ai::task_journal(&directory, false);
        if stored["status"] != "ready" {
            return Ok(result("workspace_ai", stored, &["ready"]));
        }
        let id = match options.id {
            Some(id) if id_valid(&id) => id,
            Some(_) => return Err(invalid("Unknown task identity")),
            None => task_id()?,
        };
        let mut journal = stored["journal"].clone();
        let tasks = journal["tasks"]
            .as_array_mut()
            .ok_or_else(|| invalid("Task journal is missing"))?;
        let mut update_journal = false;
        if let Some(old) = tasks.iter_mut().find(|task| task["id"] == id) {
            if old["graph"] != graph_identity || old["intent"] != intent {
                return Err(invalid("The saved task belongs to another draft or intent"));
            }
            if old["stage"] != options.stage.label() {
                let prior = self.native(&["ai-task-turn", "status", directory_arg, &id], None)?;
                if matches!(prior["status"].as_str(), Some("queued" | "running")) {
                    return Err(invalid("Stop the active stage before continuing this task"));
                }
                old["stage"] = json!(options.stage.label());
                old["pending_review"] = Value::Null;
                old["state"] = json!("ready");
                update_journal = true;
            }
        } else {
            if tasks.len() >= 20 {
                return Err(invalid("The task journal is full"));
            }
            let mut record = json!({"id":id,"intent":intent,"graph":graph_identity,"stage":options.stage.label(),
                "state":"ready","steps":[]});
            if let Some(node) = node {
                record["anchor"] = node["id"].clone();
            }
            tasks.insert(0, record);
            update_journal = true;
        }
        if update_journal {
            journal["active"] = json!(id);
            let reply =
                self.native(&["ai-task-journal", "write", directory_arg], Some(&journal))?;
            if reply["status"] != "ready" {
                return Ok(result("workspace_ai", reply, &["ready"]));
            }
        }
        let knowledge = if options.retrieval != Retrieval::Off {
            Some(
                self.knowledge_path()
                    .ok_or_else(|| invalid("Configure a scoped NewEra source first"))?,
            )
        } else {
            None
        };
        let definitions: Vec<Value> = draft.graph["definitions"]
            .as_array()
            .into_iter()
            .flatten()
            .map(|definition| {
                json!({"id":definition["id"],"factory":definition["factory"],
                "parameters":definition["params"],"children":definition["children"]})
            })
            .collect();
        let mut context = json!({
            "revision":draft.sequence, "selection":selection,
            "topology":{"nodes":draft.graph["nodes"],"edges":draft.graph["edges"],"definitions":definitions,
                "training":draft.graph["training"],"truncated":false},
            "task":{"id":id,"canvas_graph":graph_identity,"stage":options.stage.label(),"available":[options.stage.label()],
                "retrieval":options.retrieval.label()},
        });
        if let Some(proof) = &observation {
            context["observation"] = proof.clone();
        }
        self.attach_observations(&mut context, &draft.graph)?;
        if options.retrieval != Retrieval::Off {
            if options.implementation
                && let Some(id) = node.and_then(|node| node["id"].as_str())
            {
                context["impact"] = self.selected_impact(&draft.graph, id)?;
            }
        }
        if options.stage == TaskStage::Contracts {
            context["contract_markings"] = context["project_workflow"]["marked_outputs"].clone();
            context["contract_targets"] = draft.graph["objectives"].clone();
        }
        if let Some(config) = &knowledge {
            let scope = crate::ai::newera_scope(config);
            if scope["status"] != "configured" {
                return Ok(result("workspace_knowledge", scope, &["configured"]));
            }
            if (options.sources.is_empty()
                && scope["sources"]
                    .as_array()
                    .is_some_and(|items| !items.is_empty()))
                || options.sources.len() > 4
                || options.sources.iter().any(|wanted| {
                    !scope["sources"]
                        .as_array()
                        .is_some_and(|allowed| allowed.iter().any(|source| source == wanted))
                })
            {
                return Err(invalid(
                    "Select only sources from the current knowledge scope",
                ));
            }
            let query = observation.as_ref().map_or_else(|| intent.clone(), |proof| evidence_question(&intent, Some(proof)));
            context["project_evidence"] = json!({"mode":options.retrieval.label(),"intent":query,
                "sources":options.sources,"snapshot_id":scope["snapshot_id"],"skip_implementation":!options.implementation});
            if options.transfer {
                let runtime = self.experience_runtime(&draft.graph)?;
                let version = runtime["pytorch_version"].as_str()
                    .ok_or_else(|| invalid("Select a working PyTorch environment"))?;
                let mut experience = crate::ai::workspace_experience_context(
                    config, &draft.graph, options.node.as_deref(), &intent, version, &scope["snapshot_id"],
                );
                if !experience.is_object() {
                    return Err(invalid("Review the destination graph before searching for a subgraph"));
                }
                experience["transfer"] = json!("editable_subgraph");
                context["project_experience"] = experience;
            } else if options.history && options.retrieval == Retrieval::Linked {
                context["project_experience"] = self.experience_context(
                    config,
                    &draft.graph,
                    options.node.as_deref(),
                    &intent,
                    &scope["snapshot_id"],
                )?;
            }
        }
        if options.stage == TaskStage::Compare {
            context["compare"] = json!(true);
        }
        let authority = self.approve_checks(
            directory_arg,
            &id,
            &graph_identity,
            &draft.graph,
            options.checks,
            options.seconds,
        )?;
        context["task"]["prior_checks"] = self.check_summary(directory_arg, &id)?;
        let effective_intent = guidance.map_or_else(|| intent.clone(), |detail| {
            format!("Task context: {intent}\nFor this stage, follow the user's current instruction: {detail}")
        });
        let request = json!({
            "provider":provider, "intent":effective_intent, "execution":authority,
            "deadline_seconds":options.seconds, "context":context,
            "newera_config":knowledge, "evidence_jobs":knowledge.is_some(),
            "tool_profile":json!({"task":true,"batch":true,
                "execution":authority.is_some(),"dispatch":authority.is_some(),
                "compare":options.stage == TaskStage::Compare,
                "newera":knowledge.is_some(),"staged":knowledge.is_some(),
                "newera_design":knowledge.is_some(),"newera_project":knowledge.is_some(),
                "newera_experience":context["project_experience"].is_object(),"task_evidence":knowledge.is_some(),
                "contract_review":options.stage == TaskStage::Contracts}).to_string(),
        });
        let mut turn = self.native(
            &["ai-task-turn", "retry", directory_arg, &id],
            Some(&request),
        )?;
        turn["task"] = json!(id);
        Ok(result(
            "workspace_ai",
            turn,
            &["queued", "running", "review"],
        ))
    }

    fn approve_checks(
        &self,
        directory: &str,
        id: &str,
        identity: &str,
        graph: &Value,
        checks: u8,
        seconds: u16,
    ) -> io::Result<Option<Value>> {
        if checks == 0 {
            return Ok(None);
        }
        let storage = self.storage(true)?.expect("workspace storage initialized");
        let _guard = lock(&storage)?;
        let old = self.native(&["ai-task-execution", "status", directory, id], None)?;
        if old["status"] == "ready" {
            let now = std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map_or(0, |value| value.as_millis());
            let live = old["editor_graph"] == identity
                && old["revoked"] != true
                && old["expires_ms"]
                    .as_u64()
                    .is_some_and(|value| u128::from(value) > now);
            return Ok(live.then(|| json!({"ticket":old["ticket"],"graph":identity})));
        }
        let report = self.execute("--describe-interface", &[])?;
        let python = report.data["python_selection_hint"]["python"]
            .as_str()
            .map(Path::new)
            .filter(|path| path.is_absolute() && path.is_file())
            .ok_or_else(|| {
                invalid("Select a local Python environment before authorizing checks")
            })?;
        let seed = match self.seed {
            Some(seed) => seed,
            None => {
                let mut entropy = [0; 8];
                getrandom::fill(&mut entropy)
                    .map_err(|error| io::Error::other(error.to_string()))?;
                u64::from_le_bytes(entropy)
            }
        };
        let index = self.catalog_index()?;
        let imports: std::collections::BTreeSet<_> = ["operators", "optimizers", "schedulers"]
            .into_iter()
            .flat_map(|category| {
                index[category]
                    .as_object()
                    .into_iter()
                    .flatten()
                    .map(|(key, _)| key)
            })
            .take(16)
            .collect();
        let requested = json!({"project":self.root,"python":python,"graph":graph,"editor_graph":identity,
            "seed":seed.to_string(),"checks":checks,"seconds":seconds,"imports":imports});
        let approved = self.native(
            &["ai-task-execution", "approve", directory, id],
            Some(&requested),
        )?;
        if approved["status"] != "approved" || !approved["ticket"].is_string() {
            return Err(invalid(format!(
                "Temporary checks could not be approved ({})",
                approved["status"]
            )));
        }
        Ok(Some(json!({"ticket":approved["ticket"],"graph":identity})))
    }

    fn check_summary(&self, directory: &str, id: &str) -> io::Result<Value> {
        let evidence = self.native(&["ai-task-execution", "status", directory, id], None)?;
        if evidence["status"] != "ready" {
            return Ok(Value::Null);
        }
        let jobs: Vec<_> = evidence["jobs"]
            .as_array()
            .into_iter()
            .flatten()
            .map(|job| {
                let result = &job["result"];
                json!({"id":job["job"],"status":job["status"],"check":job["check"],
                "report_status":result["status"],"updates":result["data"]["optimizer_updates"],
                "input_digest":job["input_sha256"]})
            })
            .collect();
        Ok(json!({"remaining":evidence["checks_remaining"],"jobs":jobs}))
    }

    fn attach_observations(&self, context: &mut Value, graph: &Value) -> io::Result<()> {
        let index = self.catalog_index()?;
        let mut operators = Vec::new();
        let mut losses = serde_json::Map::new();
        let rows = |key: &str| {
            index[key]
                .as_object()
                .into_iter()
                .flatten()
                .flat_map(|(_, rows)| rows.as_array().into_iter().flatten())
        };
        let parameters = |item: &Value, skip| {
            let fields: serde_json::Map<String, Value> = item["signature"]["parameters"]
                .as_array()
                .into_iter()
                .flatten()
                .skip(skip)
                .filter_map(|param| {
                    let name = param["name"].as_str()?;
                    match param["kind"].as_str()? {
                        "POSITIONAL_OR_KEYWORD" | "KEYWORD_ONLY" => {
                            Some((name.to_owned(), json!(param["required"] == true)))
                        }
                        _ => None,
                    }
                })
                .collect();
            fields
        };
        for row in rows("operators").take(256) {
            if row["kind"] == "function" {
                if let Some(name) = row["reference"].as_str() {
                    losses.insert(name.to_owned(), json!(parameters(row, 2)));
                }
            }
            operators.push(json!({"id":row["name"],"reference":row["reference"],"parameters":parameters(row,0)}));
        }
        context["operators"] = json!(operators);
        let data = self.observed_fields(&graph["data"])?;
        if !data.is_object() {
            return Ok(());
        }
        let optimizers: Vec<Value> = rows("optimizers")
            .take(128)
            .map(|row| json!({"factory":row["reference"],"parameters":parameters(row,1)}))
            .collect();
        let marked: serde_json::Map<String, Value> = graph["nodes"]
            .as_array()
            .into_iter()
            .flatten()
            .filter(|node| node["kind"] == "output")
            .filter_map(|node| {
                let id = node["id"].as_str()?;
                let ports: Vec<_> = node["semantics"]
                    .as_object()
                    .into_iter()
                    .flatten()
                    .map(|(port, _)| port)
                    .collect();
                Some((id.to_owned(), json!(ports)))
            })
            .collect();
        let loss_names: Vec<_> = ["cross_entropy", "mse"]
            .into_iter()
            .chain(losses.keys().map(String::as_str))
            .collect();
        context["project_workflow"] = json!({"bound":true, "observed_targets":data["targets"],
            "losses":loss_names,"loss_signatures":losses,"optimizers":optimizers,
            "metrics":["accuracy","mse","mae","f1"],"marked_outputs":marked});
        Ok(())
    }

    pub(super) fn task_status(&self, id: &str, cancel: bool) -> io::Result<Report> {
        if !id_valid(id) {
            return Err(invalid("Unknown task identity"));
        }
        let path = self
            .ai_path(false)?
            .ok_or_else(|| invalid("No modeling task was started"))?;
        let directory = text_path(&path)?;
        let mut turn = self.native(
            &[
                "ai-task-turn",
                if cancel { "cancel" } else { "status" },
                directory,
                id,
            ],
            None,
        )?;
        if !cancel && turn["status"] == "missing_turn" {
            let journal = crate::ai::task_journal(&path, false);
            if journal["journal"]["tasks"]
                .as_array()
                .is_some_and(|rows| rows.iter().any(|row| row["id"] == id))
            {
                turn = json!({"status":"ready","task":id});
            }
        }
        if !cancel && !matches!(turn["status"].as_str(), Some("queued" | "running")) {
            turn["approved_checks"] = self.check_summary(directory, id)?;
        }
        if !cancel && turn["status"] == "review" {
            if turn["evidence"]["status"] == "found" {
                let authorization = self.knowledge_path().map_or_else(
                    || json!({"status":"scope_unavailable"}),
                    |path| crate::ai::revalidate_workspace_evidence(&path, &turn["evidence"]),
                );
                if authorization["status"] != "ready" {
                    turn["status"] = json!("evidence_stale");
                    turn["evidence"] = authorization;
                    if let Some(fields) = turn.as_object_mut() {
                        fields.remove("proposal");
                        fields.remove("pending_review");
                        fields.remove("message");
                    }
                    return Ok(Report::ok("workspace_ai", turn));
                }
            }
            let mut journal = crate::ai::task_journal(&path, false)["journal"].clone();
            if let Some(task) = journal["tasks"]
                .as_array_mut()
                .into_iter()
                .flatten()
                .find(|task| task["id"] == id)
            {
                if task["pending_review"].is_null()
                    && task["graph"] == turn["canvas_graph"]
                    && turn["proposal"]["change"]["action"].is_string()
                {
                    let body = json!({"graph":task["graph"],"stage":task["stage"],
                        "change":turn["proposal"]["change"],"evidence":turn["evidence"],
                        "replay":{"prompt":task["intent"],"selection":task["anchor"],
                            "compare":turn["proposal"]["change"]["action"]=="compare",
                            "contract_task":turn["proposal"]["change"]["action"]=="contracts"}});
                    let pending =
                        self.native(&["ai-task-review", "save", directory, id], Some(&body))?;
                    if pending["status"] == "ready" {
                        task["pending_review"] = pending["reference"].clone();
                        task["state"] = json!("review");
                        let stored =
                            self.native(&["ai-task-journal", "write", directory], Some(&journal))?;
                        if stored["status"] == "ready" {
                            turn["pending_review"] = pending["reference"].clone();
                        }
                    }
                } else if !task["pending_review"].is_null() {
                    turn["pending_review"] = task["pending_review"].clone();
                }
            }
        }
        if !cancel && let Some(external) = self.external_candidate(id)? {
            turn["external_review"] = external;
        }
        Ok(Report::ok("workspace_ai", turn))
    }

    fn candidate_records(&self, path: &Path) -> io::Result<Vec<Value>> {
        match read(path, STATE_LIMIT)? {
            Some(bytes) => serde_json::from_slice(&bytes).map_err(invalid),
            None => Ok(Vec::new()),
        }
    }

    pub(super) fn task_candidate_checks(
        &self,
        id: &str,
        base: &str,
        capture: &str,
    ) -> io::Result<Report> {
        let turn = self.task_status(id, false)?;
        let Some(review) = super::external::review_identity(&turn.data) else {
            return Ok(Report::ok("workspace_candidate", json!({"checks":[]})));
        };
        let Some(storage) = self.storage(false)? else {
            return Ok(Report::ok("workspace_candidate", json!({"checks":[]})));
        };
        let runtime = self.runtime_key()?;
        let rows: Vec<_> = self
            .candidate_records(&storage.join("candidate-checks").join(id))?
            .into_iter()
            .filter(|row| {
                row["base"] == base
                    && row["capture"] == capture
                    && row["runtime"] == runtime
                    && row["turn"] == *review
                    && self.observed_factories_current(&row["report"]["data"]["observed_factories"])
            })
            .collect();
        Ok(Report::ok("workspace_candidate", json!({"checks":rows})))
    }

    pub(super) fn check_task_candidate(
        &self,
        id: &str,
        base: &str,
        capture: &str,
        operations: Vec<Value>,
        trial: bool,
    ) -> io::Result<Report> {
        let turn = self.task_status(id, false)?;
        let Some(review) = super::external::review_identity(&turn.data) else {
            return Ok(Report::error(
                "workspace_candidate",
                "WORKSPACE_REVIEW_STALE",
                "Refresh the approved evidence before checking this candidate.",
                "",
            ));
        };
        let storage = self.storage(true)?.expect("workspace storage initialized");
        let checks = storage.join("candidate-checks");
        directory(&checks, true)?;
        let _guard = lock(&checks)?;
        let path = checks.join(id);
        let mut rows = self.candidate_records(&path)?;
        let runtime = self.runtime_key()?;
        let key = sha(&serde_json::to_vec(&json!([
            review,
            base,
            capture,
            runtime,
            operations,
            trial
        ]))
        .map_err(invalid)?);
        if let Some(row) = rows.iter().find(|row| {
            row["key"] == key
                && row["report"]["status"] == "success"
                && self.observed_factories_current(&row["report"]["data"]["observed_factories"])
        }) {
            let mut report: Report =
                serde_json::from_value(row["report"].clone()).map_err(invalid)?;
            report.data["reused"] = json!(true);
            return Ok(report);
        }
        let mut result = self.probe(base, Some(capture), trial, Some(&operations), None)?;
        result.data["receipt_id"] = json!(key);
        rows.retain(|row| row["key"] != key);
        if rows.len() >= 12 {
            rows.remove(0);
        }
        rows.push(
            json!({"key":key,"base":base,"capture":capture,"runtime":runtime,"turn":review,
            "operations":operations,"report":result}),
        );
        super::runtime::write_state(&path, &json!(rows))?;
        Ok(result)
    }

    pub(super) fn apply_task(
        &self,
        id: &str,
        base: &str,
        request_id: String,
        capture: Option<&str>,
        operations: Vec<Value>,
    ) -> io::Result<Report> {
        let turn = self.task_status(id, false)?;
        let storage = self.storage(false)?;
        let draft = self.load(storage.as_deref(), self.saved()?)?;
        if turn.data["status"] != "review"
            || turn.data["pending_review"]["sha256"].is_null()
            || turn.data["canvas_graph"] != Self::graph_identity(&draft.graph)
        {
            return Ok(Report::error(
                "workspace_ai",
                "WORKSPACE_REVIEW_STALE",
                "Reopen the proposal with the current authorized knowledge before applying it.",
                "",
            ));
        }
        let checked = match capture {
            Some(capture) => self.task_candidate_checks(id, base, capture)?.data["checks"]
                .as_array()
                .and_then(|rows| {
                    rows.iter()
                        .rev()
                        .find(|row| row["operations"] == json!(operations))
                        .map(|row| row["report"]["status"].clone())
                }),
            None => None,
        };
        let protected = draft.graph["contracts"]
            .as_array()
            .is_some_and(|rows| rows.iter().any(|row| row["mode"] == "required"));
        if checked.as_ref().is_some_and(|status| status != "success")
            || (protected && checked.is_none())
        {
            return Ok(Report::error(
                "workspace_candidate",
                "WORKSPACE_CANDIDATE_CHECK_REQUIRED",
                "Verify this candidate on the captured input before applying it.",
                "",
            ));
        }
        self.edit(base, request_id, Edit::Operations(operations))
    }

    pub(super) fn knowledge(
        &self,
        operation: KnowledgeOperation,
        parameters: &Value,
    ) -> io::Result<Report> {
        if !parameters.is_object() {
            return Err(invalid("Invalid NewEra operation parameters"));
        }
        let config = self
            .knowledge_path()
            .ok_or_else(|| invalid("Configure a scoped NewEra source first"))?;
        let reply = self.native(
            &[
                "ai-newera-knowledge",
                operation.label(),
                "--config",
                text_path(&config)?,
            ],
            Some(parameters),
        )?;
        Ok(result(
            "workspace_knowledge",
            reply,
            &["ready", "activated"],
        ))
    }

    pub(super) fn knowledge_impact(&self, records: &[String]) -> io::Result<Report> {
        let directory = self
            .ai_path(false)?
            .ok_or_else(|| invalid("No modeling tasks were saved"))?;
        let result_value = self.native(
            &["ai-task-source-impact", text_path(&directory)?],
            Some(&json!(records)),
        )?;
        Ok(result("workspace_knowledge", result_value, &["ready"]))
    }

    pub(super) fn check_knowledge(&self) -> io::Result<Report> {
        let config = self
            .knowledge_path()
            .ok_or_else(|| invalid("Configure a scoped NewEra source first"))?;
        let value = crate::ai::check_newera(&config);
        Ok(result("workspace_knowledge", value, &["ready"]))
    }

    fn experience_context(
        &self,
        config: &Path,
        graph: &Value,
        anchor: Option<&str>,
        intent: &str,
        snapshot: &Value,
    ) -> io::Result<Value> {
        let observed = self.observed_report(graph)?;
        Ok(observed["data"]["runtime"]["pytorch_version"]
            .as_str()
            .map_or(Value::Null, |torch| {
                crate::ai::workspace_experience_context(
                    config, graph, anchor, intent, torch, snapshot,
                )
            }))
    }

    pub(super) fn start_evidence(
        &self,
        base: &str,
        id: &str,
        selected: Option<&str>,
        raw: &str,
        quotes_only: bool,
        sources: &[String],
        implementation: bool,
        history: bool,
        observation: Option<&str>,
        candidate: &[Value],
    ) -> io::Result<Report> {
        let config = self
            .knowledge_path()
            .ok_or_else(|| invalid("Configure a scoped NewEra source first"))?;
        let directory = self
            .ai_path(false)?
            .ok_or_else(|| invalid("Start a modeling task first"))?;
        if !id_valid(id) {
            return Err(invalid("Unknown task identity"));
        }
        let journal = crate::ai::task_journal(&directory, false);
        let task = journal["journal"]["tasks"]
            .as_array()
            .into_iter()
            .flatten()
            .find(|task| task["id"] == id)
            .ok_or_else(|| invalid("Unknown task"))?;
        let saved = self.saved()?;
        let storage = self.storage(false)?;
        let draft = self.load(storage.as_deref(), saved)?;
        let identity = Self::graph_identity(&draft.graph);
        if Self::revision(&draft) != base || task["graph"] != identity {
            return Ok(Report::error(
                "workspace_knowledge",
                "WORKSPACE_REVISION_CONFLICT",
                "Reopen the task against the current graph before searching evidence.",
                "",
            ));
        }
        let question = raw.split_whitespace().collect::<Vec<_>>().join(" ");
        if question.is_empty() || question.len() > 420 {
            return Err(invalid("Use a focused question up to 420 bytes"));
        }
        let scope = crate::ai::newera_scope(&config);
        if scope["status"] != "configured"
            || (sources.is_empty()
                && scope["sources"]
                    .as_array()
                    .is_some_and(|items| !items.is_empty()))
            || sources.len() > 4
            || sources.iter().any(|wanted| {
                !scope["sources"]
                    .as_array()
                    .is_some_and(|labels| labels.iter().any(|label| label == wanted))
            })
        {
            return Err(invalid(
                "Select permitted sources for this project evidence request",
            ));
        }
        let node = selected.and_then(|selected| {
            draft.graph["nodes"]
                .as_array()
                .into_iter()
                .flatten()
                .find(|node| node["id"] == selected)
        });
        let definition = node.and_then(|node| {
            draft.graph["definitions"]
                .as_array()
                .into_iter()
                .flatten()
                .find(|entry| entry["id"] == node["definition"])
        });
        let selection = match node {
            Some(node) => {
                json!({"kind":node["kind"],"id":node["id"],"factory":definition.map(|item| &item["factory"])})
            }
            None => json!({"kind":"graph"}),
        };
        let impact = match selected {
            Some(selected) if node.is_some() && !quotes_only && implementation => {
                self.selected_impact(&draft.graph, selected)?
            }
            _ => Value::Null,
        };
        let mode = if quotes_only { "quotes" } else { "linked" };
        let candidate_graph = if candidate.is_empty() {
            None
        } else {
            let preview = self.candidate(&draft.graph, candidate)?;
            if !preview.success() {
                return Ok(preview);
            }
            Some(Self::graph_identity(&preview.data["graph"]))
        };
        let observed = observation.map(|id| self.decision_observation(base, id)).transpose()?;
        let query = evidence_question(&question, observed.as_ref());
        let mut context = json!({
            "revision":draft.sequence,"turn_token":task_id()?,"selection":selection,"impact":impact,
            "topology":draft.graph,"task":{"id":id,"stage":task["stage"],"retrieval":mode,"canvas_graph":identity},
            "project_evidence":{"mode":mode,"intent":query,"sources":sources,"snapshot_id":scope["snapshot_id"],"skip_implementation":!implementation},
            "observation":observed,
            "decision_candidate":{"graph":candidate_graph,"base":identity},
        });
        if !quotes_only && history {
            context["project_experience"] = self.experience_context(
                &config,
                &draft.graph,
                selected,
                &question,
                &scope["snapshot_id"],
            )?;
        }
        let decision_id = sha(&serde_json::to_vec(&(
            &identity,
            selected,
            &question,
            mode,
            sources,
            implementation,
            history,
            observation,
            candidate_graph,
        ))
        .map_err(invalid)?);
        let mut target = json!({"decision":format!("lookup-{}", &decision_id[..12]),"question":question,
            "implementation":!quotes_only && implementation,"history":!quotes_only && history});
        if let Some(node) = node {
            target["node"] = node["id"].clone();
        }
        let reply = crate::ai::start_workspace_evidence(&directory, &config, &context, &target);
        Ok(result("workspace_knowledge", reply, &["accepted"]))
    }

    pub(super) fn task_evidence(&self, id: &str, job: Option<&str>) -> io::Result<Report> {
        if !id_valid(id) || job.is_some_and(|id| !id_valid(id)) {
            return Err(invalid("Unknown evidence job identity"));
        }
        let config = self
            .knowledge_path()
            .ok_or_else(|| invalid("Configure a scoped NewEra source first"))?;
        let directory = self
            .ai_path(false)?
            .ok_or_else(|| invalid("No modeling task was started"))?;
        let mut value = crate::ai::task_evidence_jobs(&directory, &config, id, job);
        // The backend verifies the authorized excerpts and source receipts.
        // Display only the persisted evidence response, never the client configuration.
        if let Some(object) = value.as_object_mut() {
            object.remove("config");
        }
        let next = match value["status"].as_str() {
            Some("snapshot_mismatch" | "authorization_expired_or_denied" | "stale") => Some("review_sources"),
            Some("failed" | "unavailable" | "timeout" | "busy") => Some("retry_or_check_manually"),
            Some("cancelled") => Some("check_manually"),
            _ if value["result"]["decision_assessment"]["status"] == "contract_conflict" => {
                Some("review_conflicting_requirements")
            }
            _ => None,
        };
        if let Some(next) = next {
            value["next"] = json!(next);
        }
        Ok(Report::ok("workspace_knowledge", value))
    }

    pub(super) fn control_evidence(&self, id: &str, job: &str, cancel: bool) -> io::Result<Report> {
        let config = self
            .knowledge_path()
            .ok_or_else(|| invalid("Configure a scoped NewEra source first"))?;
        let directory = self
            .ai_path(false)?
            .ok_or_else(|| invalid("No modeling task was started"))?;
        let response = crate::ai::control_evidence_job(&directory, &config, id, job, cancel);
        Ok(result("workspace_knowledge", response,
            &["cancelled", "queued", "running", "quotes", "implementation", "history", "complete", "failed", "stale"]))
    }

    pub(super) fn cite_contract(
        &self,
        id: &str,
        job: &str,
        evidence: &str,
        mut declaration: Value,
    ) -> io::Result<Report> {
        let config = self
            .knowledge_path()
            .ok_or_else(|| invalid("Configure a scoped NewEra source first"))?;
        let result = self.task_evidence(id, Some(job))?;
        let receipt = &result.data["result"];
        let proof = crate::ai::workspace_citation(&config, receipt, evidence).ok_or_else(|| {
            invalid("The citation is no longer within the current knowledge scope")
        })?;
        declaration
            .as_object_mut()
            .ok_or_else(|| invalid("Choose a contract declaration"))?
            .insert("evidence".into(), proof);
        if !crate::app::validate_canvas_contract(declaration.clone()) {
            return Err(invalid("Use {id,mode,rule:{kind:'masked_padding',padding:{value_input:'mask_input'},outputs:[output_name],fill,atol}} with declared port IDs"));
        }
        Ok(Report::ok(
            "workspace_candidate",
            json!({"declaration":declaration}),
        ))
    }
}
