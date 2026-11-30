use super::*;
use crate::{adapters::project_config::FileProjectConfigStore, ports::ProjectConfigStore};
use std::{ffi::OsStr, path::Component};

const SOURCE_LIMIT: usize = 96 * 1024;

#[derive(Clone, Copy, Deserialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum CatalogCategory {
    Operator,
    Optimizer,
    Scheduler,
}

#[derive(Deserialize, Serialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub(crate) enum Experiment {
    Mechanism {
        updates: u32,
        definitions: Vec<String>,
    },
    Holdout {
        split: String,
    },
    PaddingContract {
        contract: String,
    },
}

#[derive(Clone, Copy, Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum Direction {
    Higher,
    Lower,
}

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct ComparisonGate {
    baseline: String,
    candidate: String,
    metric: String,
    direction: Direction,
    minimum_gain: f64,
}

#[derive(Deserialize, Serialize)]
pub(super) struct Capture {
    pub(super) input: String,
    pub(super) seed: Option<u64>,
}

fn module_name(library: &str) -> bool {
    !library.is_empty()
        && library.len() <= 180
        && library.split('.').all(|part| {
            let mut bytes = part.bytes();
            bytes
                .next()
                .is_some_and(|b| b.is_ascii_alphabetic() || b == b'_')
                && bytes.all(|b| b.is_ascii_alphanumeric() || b == b'_')
        })
}

fn safe_capture(id: &str) -> bool {
    id.len() == 32 && id.bytes().all(|byte| byte.is_ascii_hexdigit())
}

fn capture_id() -> io::Result<String> {
    let mut bytes = [0u8; 16];
    getrandom::fill(&mut bytes).map_err(|error| io::Error::other(error.to_string()))?;
    Ok(bytes.iter().map(|byte| format!("{byte:02x}")).collect())
}

fn internal_path(path: &Path) -> io::Result<&str> {
    path.to_str()
        .ok_or_else(|| invalid("Unsupported workspace path"))
}

fn stale(message: &str) -> Report {
    Report::error(
        "workspace",
        "WORKSPACE_REVISION_CONFLICT",
        message,
        "Reload the current draft.",
    )
}

pub(super) fn write_state(path: &Path, data: &Value) -> io::Result<()> {
    let dir = path
        .parent()
        .ok_or_else(|| invalid("Workspace storage is missing"))?;
    let mut output = tempfile::NamedTempFile::new_in(dir)?;
    serde_json::to_writer(output.as_file_mut(), data).map_err(invalid)?;
    output.as_file().sync_all()?;
    output.persist(path).map_err(|error| error.error)?;
    Ok(())
}

impl Workspace {
    pub(super) fn selected_python(&self) -> io::Result<Option<String>> {
        let Some(storage) = self.storage(false)? else {
            return Ok(self.python.clone());
        };
        let Some(bytes) = read(&storage.join("runtime.json"), 4096)? else {
            return Ok(self.python.clone());
        };
        let selection: Value = serde_json::from_slice(&bytes).map_err(invalid)?;
        Ok(selection["python"]
            .as_str()
            .map(str::to_owned)
            .or_else(|| self.python.clone()))
    }

    pub(super) fn runtime_key(&self) -> io::Result<String> {
        let selected = self.selected_python()?;
        let configured = FileProjectConfigStore.load(&self.root).map_err(invalid)?;
        let python = selected.as_deref().or_else(|| {
            configured
                .as_ref()
                .and_then(|value| value["runtime_python"].as_str())
        });
        let identity = python
            .and_then(|value| fs::metadata(self.root.join(value)).ok())
            .and_then(|item| item.modified().ok())
            .and_then(|time| time.duration_since(std::time::UNIX_EPOCH).ok())
            .map(|duration| duration.as_nanos().to_string());
        let environment = read(
            &self.root.join(".model-maven/environment.json"),
            GRAPH_LIMIT,
        )?
        .map(|bytes| sha(&bytes));
        Ok(sha(&serde_json::to_vec(&json!([
            python,
            identity,
            environment,
            configured.as_ref().map(|value| &value["runtime_paths"])
        ]))
        .map_err(invalid)?))
    }

    pub(super) fn environment(&self) -> io::Result<Report> {
        let received = self.execute("--describe-interface", &[])?;
        if !received.success() {
            return Ok(received);
        }
        Ok(Report::ok(
            "workspace_environment",
            json!({"revision":self.runtime_key()?,
            "selection":received.data["python_selection_hint"],"explicit":self.selected_python()?.is_some()}),
        ))
    }

    pub(super) fn select_python(&self, python: Option<String>, base: &str) -> io::Result<Report> {
        if let Some(value) = &python {
            let path = Path::new(value);
            if !path.is_absolute()
                || value.len() > 2048
                || value.chars().any(char::is_control)
                || !path.is_file()
            {
                return Err(invalid(
                    "Choose the absolute path of an existing Python interpreter",
                ));
            }
        }
        let storage = self.storage(true)?.expect("workspace storage initialized");
        let _guard = lock(&storage)?;
        if self.runtime_key()? != base {
            return Ok(stale("Review the currently selected Python environment."));
        }
        write_state(&storage.join("runtime.json"), &json!({"python":python}))?;
        self.environment()
    }

    pub(super) fn runtime_check(
        &self,
        library: &str,
        rollout: Option<&Value>,
    ) -> io::Result<Report> {
        if !module_name(library) {
            return Err(invalid("Enter a Python module name"));
        }
        let mut args = vec!["probe", "--library", library, "--check-runtime"];
        let encoded = rollout.map(Value::to_string);
        if let Some(encoded) = &encoded {
            if encoded.len() > 1024 || !rollout.is_some_and(Value::is_object) {
                return Err(invalid("Describe a bounded rollout in up to 1 KiB"));
            }
            args.extend(["--rollout", encoded]);
        }
        self.execute("env", &args)
    }

    pub(super) fn catalog(&self, library: &str, category: CatalogCategory) -> io::Result<Report> {
        if !module_name(library) {
            return Err(invalid("Enter a Python module name"));
        }
        let flag = match category {
            CatalogCategory::Operator => "--operator-catalog",
            CatalogCategory::Optimizer => "--optimizer-catalog",
            CatalogCategory::Scheduler => "--scheduler-catalog",
        };
        let environment = self.runtime_key()?;
        let mut report = self.execute("env", &["probe", "--library", library, flag])?;
        if report.success() {
            let probes = report.data["probes"].take();
            self.remember_catalog(library, category, &probes, &environment)?;
            report.data = json!({"library":library,"probes":probes,"environment":environment});
        }
        Ok(report)
    }

    fn remember_catalog(
        &self,
        library: &str,
        category: CatalogCategory,
        probes: &Value,
        environment: &str,
    ) -> io::Result<()> {
        let (scope, rows) = match category {
            CatalogCategory::Operator => ("operator_catalog", "operators"),
            CatalogCategory::Optimizer => ("optimizer_catalog", "optimizers"),
            CatalogCategory::Scheduler => ("scheduler_catalog", "schedulers"),
        };
        let observations = probes
            .as_array()
            .into_iter()
            .flatten()
            .flat_map(|probe| probe[scope][rows].as_array().into_iter().flatten())
            .filter(|item| item["reference"].is_string())
            .take(256)
            .cloned()
            .collect::<Vec<_>>();
        let storage = self.storage(true)?.expect("workspace storage initialized");
        let _lock = lock(&storage)?;
        if self.runtime_key()? != environment {
            return Ok(());
        }
        let path = storage.join("constructor-index.json");
        let mut catalog = self.catalog_index()?;
        catalog["environment"] = json!(environment);
        catalog[rows][library] = json!(observations);
        if serde_json::to_vec(&catalog).map_err(invalid)?.len() <= STATE_LIMIT {
            write_state(&path, &catalog)?;
        }
        Ok(())
    }

    pub(super) fn catalog_index(&self) -> io::Result<Value> {
        let Some(storage) = self.storage(false)? else {
            return Ok(json!({}));
        };
        let Some(bytes) = read(&storage.join("constructor-index.json"), STATE_LIMIT)? else {
            return Ok(json!({}));
        };
        let catalog: Value = serde_json::from_slice(&bytes).map_err(invalid)?;
        if catalog["environment"] != self.runtime_key()? {
            return Ok(json!({}));
        }
        Ok(catalog)
    }

    fn project_path(&self, name: &str, leaf_is_directory: bool) -> io::Result<PathBuf> {
        if name.is_empty() || name.len() > 240 || name.contains(['\\', ':']) {
            return Err(invalid("Choose a project-relative path"));
        }
        let relative = Path::new(name);
        let mut selected = self.root.clone();
        let mut parts = relative.components().peekable();
        while let Some(part) = parts.next() {
            let Component::Normal(part) = part else {
                return Err(invalid("Choose a project-relative path"));
            };
            if part.to_string_lossy().starts_with('.') {
                return Err(invalid("Choose a visible project path"));
            }
            selected.push(part);
            if leaf_is_directory || parts.peek().is_some() {
                directory(&selected, false)?;
            }
        }
        if selected.parent().is_none_or(|parent| {
            !parent
                .canonicalize()
                .is_ok_and(|path| path.starts_with(&self.root))
        }) {
            return Err(invalid("Choose a path inside the current project"));
        }
        Ok(selected)
    }

    fn source_path(&self, name: &str) -> io::Result<PathBuf> {
        let selected = self.project_path(name, false)?;
        if selected.extension() != Some(OsStr::new("py")) {
            return Err(invalid("Choose a Python source file"));
        }
        Ok(selected)
    }

    pub(super) fn csv_columns(&self, name: &str) -> io::Result<Report> {
        let path = self.project_path(name, false)?;
        if path.extension() != Some(OsStr::new("csv")) {
            return Err(invalid("Choose a CSV file"));
        }
        let mut options = OpenOptions::new();
        options.read(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            options.custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK);
        }
        if !path.symlink_metadata()?.is_file() {
            return Err(invalid("Choose a regular CSV file"));
        }
        let file = options.open(path)?;
        if !file.metadata()?.is_file() {
            return Err(invalid("Choose a regular CSV file"));
        }
        let mut parser = csv::Reader::from_reader(file.take(GRAPH_LIMIT as u64));
        let header = parser.headers().map_err(invalid)?;
        let unique: std::collections::BTreeSet<_> = header.iter().collect();
        if header.is_empty()
            || header.len() > 256
            || unique.len() != header.len()
            || header.iter().any(|name| {
                name.is_empty() || name.len() > 512 || name.chars().any(char::is_control)
            })
        {
            return Err(invalid(
                "Use a CSV header with unique, nonempty column names",
            ));
        }
        Ok(Report::ok(
            "workspace_csv",
            json!({"file":name,"columns":header.iter().collect::<Vec<_>>()}),
        ))
    }

    pub(super) fn csv_template(&self, confirmation: Option<&str>) -> io::Result<Report> {
        if self
            .source_path("model_csv.py")?
            .symlink_metadata()
            .is_ok_and(|file| file.is_file())
        {
            return Ok(Report::ok(
                "workspace_csv",
                json!({"existing":true,"factory":"model_csv:batch"}),
            ));
        }
        match confirmation {
            Some(plan) => self.execute("data", &["csv-template", "--apply", "--if-plan", plan]),
            None => self.execute("data", &["csv-template"]),
        }
    }

    pub(super) fn image_index(&self, folder: &str) -> io::Result<Report> {
        let path = self.project_path(folder, true)?;
        let mut result = self.execute("data", &["index", "--root", internal_path(&path)?])?;
        if result.success() {
            result.data.as_object_mut().map(|data| data.remove("files"));
        }
        Ok(result)
    }

    pub(super) fn open_source(&self, name: &str) -> io::Result<Report> {
        let path = self.source_path(name)?;
        let bytes =
            read(&path, SOURCE_LIMIT)?.ok_or_else(|| invalid("This Python file does not exist"))?;
        let revision = sha(&bytes);
        let source = String::from_utf8(bytes).map_err(invalid)?;
        Ok(Report::ok(
            "workspace_source",
            json!({"file":name,"source":source,"revision":revision}),
        ))
    }

    pub(super) fn save_source(&self, name: &str, base: &str, text: &str) -> io::Result<Report> {
        let storage = self.storage(true)?.expect("workspace storage initialized");
        let _lock = lock(&storage)?;
        let path = self.source_path(name)?;
        let bytes =
            read(&path, SOURCE_LIMIT)?.ok_or_else(|| invalid("Choose an existing project file"))?;
        if sha(&bytes) != base {
            return Ok(stale(
                "The Python source changed on disk. Reopen it and compare with your edit.",
            ));
        }
        if text.len() > SOURCE_LIMIT {
            return Err(invalid("The edited source exceeds the supported size"));
        }
        if text.as_bytes() != bytes {
            let parent = path.parent().expect("resolved project source");
            let mut output = tempfile::NamedTempFile::new_in(parent)?;
            output.write_all(text.as_bytes())?;
            output
                .as_file()
                .set_permissions(path.metadata()?.permissions())?;
            output.as_file().sync_all()?;
            if read(&path, SOURCE_LIMIT)?.as_deref() != Some(bytes.as_slice()) {
                return Ok(stale("The Python source changed while saving."));
            }
            output.persist(&path).map_err(|error| error.error)?;
        }
        Ok(Report::ok(
            "workspace_source",
            json!({"file":name,"revision":sha(text.as_bytes())}),
        ))
    }

    pub(super) fn config_revision(&self) -> io::Result<String> {
        let value = FileProjectConfigStore.load(&self.root).map_err(invalid)?;
        value.map_or_else(
            || Ok("absent".into()),
            |config| crate::domain::input::content_revision(&config).map_err(invalid),
        )
    }

    pub(super) fn capture(&self, id: &str) -> io::Result<(PathBuf, Capture)> {
        if !safe_capture(id) {
            return Err(invalid("Invalid capture reference"));
        }
        let directory = self
            .storage(false)?
            .ok_or_else(|| invalid("Capture a batch first"))?
            .join("captures");
        super::directory(&directory, false)?;
        let artifact = directory.join(id).with_extension("json");
        let meta_path = directory.join(format!("{id}.receipt.json"));
        let meta =
            read(&meta_path, 4096)?.ok_or_else(|| invalid("This captured batch is unavailable"))?;
        if !artifact
            .symlink_metadata()
            .is_ok_and(|metadata| metadata.is_file())
        {
            return Err(invalid("This captured batch is unavailable"));
        }
        Ok((artifact, serde_json::from_slice(&meta).map_err(invalid)?))
    }

    pub(super) fn latest_capture(&self) -> io::Result<Report> {
        let empty = || Report::ok("workspace_capture", json!({"capture":null}));
        let Some(storage) = self.storage(false)? else {
            return Ok(empty());
        };
        let draft = self.load(Some(&storage), self.saved()?)?;
        let Some(bytes) = read(&storage.join("latest-capture.json"), GRAPH_LIMIT)? else {
            return Ok(empty());
        };
        let current: Value = serde_json::from_slice(&bytes).map_err(invalid)?;
        if current["binding"] != draft.graph["data"]
            || current["environment"] != self.runtime_key()?
        {
            return Ok(empty());
        }
        let Some(id) = current["capture"].as_str() else {
            return Ok(empty());
        };
        let (_, receipt) = self.capture(id)?;
        let cached = self.observed_report(&draft.graph)?;
        let measured = &cached["data"];
        let observation = (measured["batch_content"]["digest"] == receipt.input).then(|| json!({
            "graph_identity":Self::graph_identity(&draft.graph),
            "input_digest":receipt.input,"graph_port_shapes":measured["graph_port_shapes"],
            "target_observations":measured["target_observations"],"graph_metrics":measured["graph_metrics"],
            "contract_review":measured["contract_review"],
        }));
        Ok(Report::ok(
            "workspace_capture",
            json!({"capture":id,"input_digest":receipt.input,"seed":current["seed"],
            "project_file":format!(".model-maven/workbench/captures/{id}.json"),"observation":observation}),
        ))
    }

    pub(super) fn probe(
        &self,
        base: &str,
        capture: Option<&str>,
        trial: bool,
        operations: Option<&[Value]>,
        experiment: Option<&Experiment>,
    ) -> io::Result<Report> {
        let saved = self.saved()?;
        let storage = self.storage(true)?.expect("workspace storage initialized");
        let draft = self.load(Some(&storage), saved)?;
        if Self::revision(&draft) != base {
            return Ok(stale("The graph changed before the check started."));
        }
        let candidate;
        let graph = if let Some(operations) = operations {
            candidate = self.candidate(&draft.graph, operations)?;
            if !candidate.success() {
                return Ok(candidate);
            }
            &candidate.data["graph"]
        } else {
            &draft.graph
        };
        let (temp, digest) = scratch(graph)?;
        let config = self.config_revision()?;
        let environment = self.runtime_key()?;
        let mut args = vec![
            "--graph",
            internal_path(temp.path())?,
            "--if-graph",
            &digest,
            "--if-config",
            &config,
        ];
        let mut staged_capture = None;
        let previous;
        let batch;
        if let Some(id) = capture {
            previous = self.capture(id)?;
            args.extend([
                "--snapshot",
                internal_path(&previous.0)?,
                "--input-sha256",
                &previous.1.input,
            ]);
        } else {
            let directory = storage.join("captures");
            super::directory(&directory, true)?;
            let id = capture_id()?;
            batch = directory.join(&id).with_extension("json");
            args.extend(["--capture-input-to", internal_path(&batch)?]);
            staged_capture = Some((id, directory));
        }
        let mut retained_rule = None;
        let update_string;
        match experiment {
            Some(Experiment::Mechanism {
                updates,
                definitions,
            }) => {
                if !(2..=5).contains(updates)
                    || definitions.is_empty()
                    || definitions.len() > 8
                    || definitions.iter().any(|id| {
                        !graph["definitions"]
                            .as_array()
                            .is_some_and(|items| items.iter().any(|row| row["id"] == *id))
                    })
                {
                    return Err(invalid(
                        "Choose one to eight definitions and two to five updates",
                    ));
                }
                update_string = updates.to_string();
                args.extend(["--diagnostic-updates", &update_string]);
                for definition in definitions {
                    args.extend(["--observe-definition", definition]);
                }
            }
            Some(Experiment::Holdout { split }) => {
                if !matches!(split.as_str(), "val" | "test") {
                    return Err(invalid("Select an independent split"));
                }
                args.extend(["--trial-one", "--eval-split", split]);
            }
            Some(Experiment::PaddingContract { contract }) => {
                let selected = graph["contracts"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .find(|item| {
                        item["id"] == *contract && item["rule"]["kind"] == "masked_padding"
                    })
                    .ok_or_else(|| invalid("Select a declared masked-padding contract"))?;
                let citation = &selected["evidence"]["citation"];
                if citation.is_object() {
                    let config = std::env::var_os("MODEL_MAVEN_NEWERA_CONFIG")
                        .map(PathBuf::from)
                        .ok_or_else(|| {
                            invalid("Verify the evidence scope before replaying this contract")
                        })?;
                    if let Err(reason) = crate::ai::verify_citation(&config, citation) {
                        return Ok(Report::error(
                            "workspace_experiment",
                            "WORKSPACE_CONTRACT_SOURCE_STALE",
                            format!("The contract citation is unavailable ({reason})."),
                            "Refresh its NewEra scope.",
                        ));
                    }
                }
                retained_rule = Some(scratch(&selected["rule"])?.0);
            }
            None if trial => args.push("--trial-one"),
            None => {}
        }
        if let Some(rule) = &retained_rule {
            args.extend(["--invariance-check", internal_path(rule.path())?]);
        }
        let mut report = self.execute("graph-draft-probe", &args)?;
        let input_digest = report.data["batch_content"]["digest"]
            .as_str()
            .map(str::to_owned);
        let capture = match staged_capture {
            Some((id, directory)) if report.success() && input_digest.is_some() => {
                write_state(
                    &directory.join(format!("{id}.receipt.json")),
                    &json!({"input":input_digest,"seed":report.data["initialization_seed_decimal"].as_str().and_then(|seed| seed.parse::<u64>().ok())}),
                )?;
                let _guard = lock(&storage)?;
                if self.runtime_key()? == environment {
                    write_state(
                        &storage.join("latest-capture.json"),
                        &json!({"capture":id,
                        "environment":environment,"binding":draft.graph["data"],"seed":report.data["initialization_seed_decimal"]}),
                    )?;
                }
                Some(id)
            }
            Some((id, directory)) => {
                let _ = fs::remove_file(directory.join(id).with_extension("json"));
                None
            }
            None => capture.map(str::to_owned),
        };
        if report.success() && operations.is_none() && !trial && experiment.is_none() {
            let _lock = lock(&storage)?;
            if self.runtime_key()? == environment {
                write_state(
                    &storage.join("observation.json"),
                    &json!({"graph_identity":Self::graph_identity(&draft.graph),"environment":environment,"report":report}),
                )?;
            }
        }
        let mut selected = serde_json::Map::new();
        for key in [
            "target_observations",
            "named_output_observations",
            "input_output_paths",
            "input_sources",
            "observed_factories",
            "factory_reference",
            "draft_factory_line",
            "possible_node_id",
            "graph_port_shapes",
            "observed_graph_nodes",
            "possible_port",
            "location_scope",
            "objective_output",
            "objective_target",
            "output_signature",
            "graph_metrics",
            "mean_metrics",
            "mean_losses",
            "mean_loss",
            "optimizer_updates",
            "checkpoint_saved",
            "preview_scope",
            "weights_loaded",
            "draft_graph_sha256",
            "draft_graph_content_sha256",
            "draft_source_sha256",
            "contract_review",
            "supervision",
            "forward_execution",
            "invariance",
            "mechanism_signals",
            "mechanism",
            "heldout",
            "heldout_evaluation",
            "initialization_seed_decimal",
            "draft_config_revision",
            "runtime",
            "batch_content",
            "batch_snapshot",
            "training_targets",
            "validation",
            "sample_identity",
        ] {
            if let Some(value) = report.data.get(key) {
                selected.insert(key.to_owned(), value.clone());
            }
        }
        selected.insert("capture".into(), json!(capture));
        selected.insert("input_digest".into(), json!(input_digest));
        selected.insert("graph_identity".into(), json!(Self::graph_identity(graph)));
        selected.insert("environment".into(), json!(environment));
        report.data = Value::Object(selected);
        Ok(report)
    }

    pub(super) fn measure_saved_graph(&self, graph: &Value, capture: &str) -> io::Result<Report> {
        let (file, receipt) = self.capture(capture)?;
        let (candidate, digest) = scratch(graph)?;
        let config = self.config_revision()?;
        let mut checker = self.clone();
        checker.seed = receipt.seed.or(self.seed).or(Some(0));
        checker.execute("graph-draft-probe", &[
            "--graph", internal_path(candidate.path())?, "--if-graph", &digest,
            "--if-config", &config, "--snapshot", internal_path(&file)?,
            "--input-sha256", &receipt.input,
        ])
    }

    pub(super) fn measure_experiment(
        &self,
        base: &str,
        capture: &str,
        operations: Vec<Value>,
        check: Experiment,
        plan: Option<Value>,
    ) -> io::Result<Report> {
        let candidate = (!operations.is_empty()).then_some(operations.as_slice());
        let mut result = self.probe(base, Some(capture), false, candidate, Some(&check))?;
        if let Some(plan) = &plan {
            result.data["prediction_result"] =
                crate::ai::experiment::evaluate(&json!({"plan":plan,"report":result}));
        }
        let storage = self.storage(true)?.expect("workspace storage initialized");
        let _guard = lock(&storage)?;
        let path = storage.join("experiments.json");
        let mut rows = self.experiment_rows(&path)?;
        let id = capture_id()?;
        if rows.len() == 24 {
            rows.remove(0);
        }
        rows.push(
            json!({"id":id,"base":base,"capture":capture,"check":check,"operations":operations,
            "plan":plan,"report":result}),
        );
        write_state(&path, &json!(rows))?;
        result.data["experiment_id"] = json!(id);
        Ok(result)
    }

    fn experiment_rows(&self, path: &Path) -> io::Result<Vec<Value>> {
        let Some(bytes) = read(path, STATE_LIMIT)? else {
            return Ok(Vec::new());
        };
        serde_json::from_slice(&bytes).map_err(invalid)
    }

    pub(super) fn decision_observation(&self, base: &str, id: &str) -> io::Result<Value> {
        if !safe_capture(id) {
            return Err(invalid("Select a recorded experiment observation"));
        }
        let storage = self.storage(false)?.ok_or_else(|| invalid("Run an experiment first"))?;
        let runtime = self.runtime_key()?;
        let records = self.experiment_rows(&storage.join("experiments.json"))?;
        let row = records.iter().find(|item| item["id"] == id && item["base"] == base)
            .ok_or_else(|| invalid("The observation belongs to a different draft."))?;
        let result = &row["report"];
        let data = &result["data"];
        if data["environment"] != runtime || !self.observed_factories_current(&data["observed_factories"]) {
            return Err(invalid("The observation uses an earlier runtime or source revision."));
        }
        let signals: Vec<_> = data["mechanism_signals"].as_array().into_iter().flatten().take(16)
            .map(|signal| json!({"definition":signal["definition"],"parameter":signal["parameter"],"finding":signal["finding"]}))
            .collect();
        let mut gradients = Vec::new();
        if let Some(steps) = data["mechanism"]["steps"].as_array()
            && let (Some(first), Some(last)) = (steps.first(), steps.last())
        {
            for (definition, component) in last["components"].as_object().into_iter().flatten() {
                for (name, end) in component["parameters"].as_object().into_iter().flatten() {
                    if gradients.len() == 16 { break; }
                    let start = &first["components"][definition]["parameters"][name];
                    gradients.push(json!({"definition":definition,"parameter":name,
                        "first_gradient":start["gradient"],"last_gradient":end["gradient"],"last_update_rms":end["update_rms"]}));
                }
            }
        }
        Ok(json!({"id":id,"status":result["status"],"check":row["check"],"capture":row["capture"],
            "candidate":row["operations"].as_array().is_some_and(|ops| !ops.is_empty()),
            "signals":signals,"gradient_sample":gradients,"invariance":data["invariance"]["status"],
            "input_digest":data["input_digest"],"updates":data["optimizer_updates"],
            "code":result["diagnostics"][0]["code"],"node":data["possible_node_id"],
            "torch":data["runtime"]["pytorch_version"],"split":data["heldout_evaluation"]["split"],
            "metrics":data["heldout_evaluation"]["metrics"]}))
    }

    pub(super) fn approve_comparisons(
        &self, base: &str, operations: &[Value], gates: &[ComparisonGate],
    ) -> io::Result<Report> {
        let ready = || Report::ok("external_comparisons", json!({"ready":true}));
        if gates.is_empty() {
            return Ok(ready());
        }
        let storage = self.storage(false)?.ok_or_else(|| invalid("Run both experiments first"))?;
        let rows = self.experiment_rows(&storage.join("experiments.json"))?;
        let runtime = self.runtime_key()?;
        let row = |id: &str| rows.iter().find(|row| row["id"] == id && row["base"] == base
            && row["report"]["status"] == "success" && row["report"]["data"]["environment"] == runtime
            && self.observed_factories_current(&row["report"]["data"]["observed_factories"]));
        for gate in gates {
            let candidate_operations = json!(operations);
            let matched = row(&gate.baseline).is_some_and(|baseline|
                baseline["operations"].as_array().is_some_and(Vec::is_empty)
                && row(&gate.candidate).is_some_and(|candidate|
                    candidate["operations"] == candidate_operations && candidate["capture"] == baseline["capture"]));
            if !matched || !gate.minimum_gain.is_finite() || gate.minimum_gain < 0.0 {
                return Ok(Report::error("external_comparisons", "WORKSPACE_COMPARISON_STALE",
                    "Compare this exact candidate with the unchanged baseline on the same captured training input.",
                    "Run both checks again for the current draft."));
            }
            let verdict = self.compare_experiments(&gate.baseline, &gate.candidate, &gate.metric,
                gate.direction, gate.minimum_gain)?;
            if !verdict.success() || verdict.data["decision"] != "independent_gain_confirmed" {
                let mut blocked = Report::error("external_comparisons", "WORKSPACE_COMPARISON_HOLD",
                    "The independent holdout did not confirm the candidate at the required metric threshold.",
                    "Open the two experiment receipts together.");
                blocked.data = verdict.data;
                return Ok(blocked);
            }
        }
        Ok(ready())
    }

    pub(super) fn experiment_history(&self) -> io::Result<Report> {
        let rows = match self.storage(false)? {
            Some(storage) => self.experiment_rows(&storage.join("experiments.json"))?,
            None => Vec::new(),
        };
        let rows: Vec<_> = rows.into_iter().rev().map(|row| json!({"id":row["id"],"base":row["base"],
            "check":row["check"],"status":row["report"]["status"],"input_digest":row["report"]["data"]["input_digest"],
            "metrics":row["report"]["data"]["heldout_evaluation"]["metrics"],
            "updates":row["report"]["data"]["optimizer_updates"],"candidate":row["operations"].as_array().is_some_and(|ops| !ops.is_empty())})).collect();
        Ok(Report::ok(
            "workspace_experiment",
            json!({"experiments":rows}),
        ))
    }

    pub(super) fn compare_experiments(
        &self,
        baseline: &str,
        candidate: &str,
        metric: &str,
        direction: Direction,
        minimum_gain: f64,
    ) -> io::Result<Report> {
        if baseline == candidate || !safe_capture(baseline) || !safe_capture(candidate) {
            return Err(invalid("Select two recorded experiments"));
        }
        let storage = self
            .storage(false)?
            .ok_or_else(|| invalid("Run the experiments first"))?;
        let rows = self.experiment_rows(&storage.join("experiments.json"))?;
        let find = |id: &str| {
            rows.iter()
                .find(|row| row["id"] == id && row["check"]["kind"] == "holdout")
        };
        let (Some(left), Some(right)) = (find(baseline), find(candidate)) else {
            return Err(invalid("Select two recorded holdout checks"));
        };
        let left_result = &left["report"];
        let right_result = &right["report"];
        let cohort = &left_result["data"]["heldout_evaluation"]["split"];
        let verdict = crate::ai::experiment::evaluate(
            &json!({"comparison":{"mode":"drop_in","metric":metric,"direction":direction,"minimum_gain":minimum_gain},
            "pairs":[{"pair":"baseline-and-candidate","group":cohort,"baseline":left_result,"candidate":right_result}]}),
        );
        let decision = if cohort == "test" && verdict["status"] == "candidate_improved" {
            "independent_gain_confirmed"
        } else if cohort == "test" {
            "hold"
        } else {
            "exploratory"
        };
        Ok(Report::ok(
            "workspace_experiment",
            json!({"baseline":baseline,"candidate":candidate,"metric":metric,
            "decision":decision,"verdict":verdict,"split":cohort}),
        ))
    }

    pub(super) fn deliver(
        &self,
        base: &str,
        source: &str,
        plan: Option<&str>,
        capture: Option<&str>,
    ) -> io::Result<Report> {
        // The graph transaction only supports a simple Python file name.
        if !source.strip_suffix(".py").is_some_and(|name| {
            !name.is_empty()
                && name.len() <= 120
                && name.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_')
        }) {
            return Err(invalid("Use a Python file name in the project root"));
        }
        let storage = self.storage(true)?.expect("workspace storage initialized");
        let _lock = lock(&storage)?;
        let (saved, graph) = self.saved()?;
        let mut draft = self.load(Some(&storage), (saved, graph))?;
        if Self::revision(&draft) != base {
            return Ok(stale(
                "The draft changed after review. Review the latest version.",
            ));
        }
        let (temp, digest) = scratch(&draft.graph)?;
        let mut args = vec![
            "--draft",
            internal_path(temp.path())?,
            "--if-draft",
            &digest,
            "--output",
            GRAPH_FILE,
            "--if-base",
            &draft.saved_base,
            "--source",
            source,
        ];
        let authorized_capture;
        let knowledge_config;
        if let Some(plan) = plan {
            args.extend(["--if-plan", plan]);
            if let Some(id) = capture {
                authorized_capture = self.capture(id)?;
                args.extend([
                    "--protection-snapshot",
                    internal_path(&authorized_capture.0)?,
                    "--protection-input-sha256",
                    &authorized_capture.1.input,
                ]);
            }
            if let Some(path) = std::env::var_os("MODEL_MAVEN_NEWERA_CONFIG") {
                knowledge_config = PathBuf::from(path);
                args.extend(["--knowledge-config", internal_path(&knowledge_config)?]);
            }
        }
        let mut report = self.execute(
            if plan.is_some() {
                "graph-delivery-start"
            } else {
                "graph-delivery-plan"
            },
            &args,
        )?;
        if plan.is_some() && report.success() && report.data["committed"] == true {
            let (revision, graph) = self.saved()?;
            draft.saved_base = revision.clone();
            draft.sequence = draft
                .sequence
                .checked_add(1)
                .ok_or_else(|| invalid("Draft has reached the revision limit"))?;
            write_state(
                &storage.join("draft.json"),
                &serde_json::to_value(&draft).map_err(invalid)?,
            )?;
            report.data["view"] = self.view(&draft, &revision, &Self::graph_identity(&graph));
        }
        Ok(report)
    }

    pub(super) fn delivery_undo(&self, confirmation: Option<&str>) -> io::Result<Report> {
        match confirmation {
            Some(revision) => self.execute(
                "graph-delivery-undo",
                &["--apply", "--if-delivery", revision],
            ),
            None => self.execute("graph-delivery-undo", &[]),
        }
    }
}

impl Workspace {
    pub(super) fn observed_factories_current(&self, sources: &Value) -> bool {
        sources
            .as_object()
            .into_iter()
            .flatten()
            .all(|(_, factory)| {
                let Some(path) = factory["path"]
                    .as_str()
                    .and_then(|path| self.project_path(path, false).ok())
                else {
                    return false;
                };
                let stored = factory["sha256"].as_str();
                read(&path, 16 * 1024 * 1024)
                    .ok()
                    .flatten()
                    .is_some_and(|bytes| Some(sha(&bytes).as_str()) == stored)
            })
    }

    pub(super) fn inspect_node(&self, base: &str, node: &str) -> io::Result<Report> {
        let storage = self.storage(false)?;
        let draft = self.load(storage.as_deref(), self.saved()?)?;
        if Self::revision(&draft) != base {
            return Ok(stale("The selected node belongs to an older draft."));
        }
        if !draft.graph["nodes"]
            .as_array()
            .is_some_and(|rows| rows.iter().any(|row| row["id"] == node))
        {
            return Err(invalid("Select a block from the current graph"));
        }
        Ok(Report::ok(
            "workspace_impact",
            self.selected_impact(&draft.graph, node)?,
        ))
    }

    pub(super) fn observed_report(&self, graph: &Value) -> io::Result<Value> {
        let Some(storage) = self.storage(false)? else {
            return Ok(Value::Null);
        };
        let Some(bytes) = read(&storage.join("observation.json"), STATE_LIMIT)? else {
            return Ok(Value::Null);
        };
        let cached: Value = serde_json::from_slice(&bytes).map_err(invalid)?;
        if cached["graph_identity"] != Self::graph_identity(graph)
            || cached["environment"] != self.runtime_key()?
        {
            return Ok(Value::Null);
        }
        if !self.observed_factories_current(&cached["report"]["data"]["observed_factories"]) {
            return Ok(Value::Null);
        }
        Ok(cached["report"].clone())
    }

    pub(super) fn selected_impact(&self, graph: &Value, id: &str) -> io::Result<Value> {
        let (temp, digest) = scratch(graph)?;
        let mut arguments = vec![
            "--graph",
            internal_path(temp.path())?,
            "--if-graph",
            &digest,
            "--node",
            id,
        ];
        let cached = self.observed_report(graph)?;
        let observation;
        if cached.is_object() {
            observation = scratch(&cached)?.0;
            arguments.extend(["--observation", internal_path(observation.path())?]);
        }
        let result = self.execute("graph-impact", &arguments)?;
        Ok(if result.success() {
            result.data
        } else {
            Value::Null
        })
    }

    pub(super) fn data_fields(&self, base: &str, binding: Option<&Value>) -> io::Result<Report> {
        let saved = self.saved()?;
        let storage = self.storage(false)?;
        let draft = self.load(storage.as_deref(), saved)?;
        if Self::revision(&draft) != base {
            return Ok(stale("The graph changed before reading its data."));
        }
        let proposal;
        let data = if let Some(binding) = binding {
            proposal = self.candidate(&draft.graph, &[json!({"action":"update_graph","changes":{"data":binding}})])?;
            if !proposal.success() {
                return Ok(proposal);
            }
            &proposal.data["graph"]["data"]
        } else {
            &draft.graph["data"]
        };
        let factory = data["factory"]
            .as_str()
            .ok_or_else(|| invalid("Set the batch factory first"))?;
        let params: Vec<String> = data["params"]
            .as_object()
            .into_iter()
            .flatten()
            .map(|(key, value)| format!("{key}={value}"))
            .collect();
        let mut arguments = vec![
            "preview",
            "--batch",
            factory,
            "--whole-batch",
            "--renderer",
            "summary",
            "--samples",
            "1",
            "--no-split",
        ];
        for param in &params {
            arguments.extend(["--param", param]);
        }
        let environment = self.runtime_key()?;
        let mut report = self.execute("data", &arguments)?;
        if report.success() && report.data["batch_fields"].is_object() {
            let fields = report.data["batch_fields"].clone();
            let directory = self.storage(true)?.expect("workspace storage initialized");
            let _lock = lock(&directory)?;
            if binding.is_none() && self.runtime_key()? == environment {
                write_state(
                    &directory.join("data-fields.json"),
                    &json!({"binding":data,"fields":fields,"input_signature":report.data["input_signature"],"environment":environment}),
                )?;
            }
            report.data = json!({"fields":fields,"input_signature":report.data["input_signature"],"environment":environment});
        }
        Ok(report)
    }

    pub(super) fn observed_fields(&self, binding: &Value) -> io::Result<Value> {
        let Some(path) = self.storage(false)? else {
            return Ok(Value::Null);
        };
        let Some(bytes) = read(&path.join("data-fields.json"), GRAPH_LIMIT)? else {
            return Ok(Value::Null);
        };
        let observed: Value = serde_json::from_slice(&bytes).map_err(invalid)?;
        Ok(
            if observed["binding"] == *binding && observed["environment"] == self.runtime_key()? {
                observed["fields"].clone()
            } else {
                Value::Null
            },
        )
    }
}
