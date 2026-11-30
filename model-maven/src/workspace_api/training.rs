use super::*;
use crate::{adapters::project_config::FileProjectConfigStore, ports::ProjectConfigStore};

#[derive(Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub(crate) enum Operation {
    Prepare {
        settings: NewRun,
    },
    Start {
        settings: NewRun,
        revision: String,
    },
    Inspect {
        run: String,
    },
    Poll {
        run: String,
    },
    Stop {
        run: String,
    },
    Resume {
        run: String,
        checkpoint: String,
        additional_steps: u32,
        request_id: String,
        #[serde(default)]
        allow_state_reset: bool,
    },
    Compare {
        left: String,
        right: String,
    },
    Evaluate {
        run: String,
        checkpoint: String,
        evaluator: String,
        data: String,
        split: String,
        samples: u64,
    },
    Export {
        run: String,
        checkpoint: String,
        destination: String,
        sample: Option<String>,
    },
}

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct NewRun {
    steps: u32,
    checkpoint_every: u32,
    request_id: String,
    name: Option<String>,
    #[serde(default)]
    supervision: bool,
}

fn run_id(id: &str) -> io::Result<&str> {
    if id.is_empty()
        || id.len() > 96
        || id.starts_with('-')
        || !id
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || b"-_".contains(&byte))
    {
        return Err(invalid("Select a recorded run"));
    }
    Ok(id)
}

fn verified_digest(value: &str) -> io::Result<&str> {
    if value.len() == 64
        && value
            .bytes()
            .all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte))
    {
        Ok(value)
    } else {
        Err(invalid("Review the checkpoint before continuing"))
    }
}

fn step_limit(value: u32) -> io::Result<String> {
    if !(1..=1_000_000).contains(&value) {
        return Err(invalid("Step count is outside the available range"));
    }
    Ok(value.to_string())
}

impl Workspace {
    fn train_saved(&self, run: &NewRun, confirm: Option<&str>) -> io::Result<Report> {
        let steps = step_limit(run.steps)?;
        let interval = step_limit(run.checkpoint_every)?;
        let id = run_id(&run.request_id)?;
        if !cfg!(target_os = "linux") {
            return Ok(Report::error(
                "workspace_training",
                "TRAINING_BACKGROUND_UNAVAILABLE",
                "Background training is unavailable on this platform.",
                "Open the project in a runtime with background training.",
            ));
        }
        let storage = self.storage(true)?.expect("workspace storage initialized");
        let _guard = lock(&storage)?;
        let (saved_revision, graph) = self.saved()?;
        let draft = self.load(Some(&storage), (saved_revision.clone(), graph.clone()))?;
        if saved_revision == "absent" || draft.graph != graph {
            return Ok(Report::error(
                "workspace_training",
                "WORKSPACE_REVISION_CONFLICT",
                "Deliver the current graph before starting a formal run.",
                "",
            ));
        }
        let config = FileProjectConfigStore
            .load(&self.root)
            .map_err(invalid)?
            .ok_or_else(|| invalid("Deliver the model and data binding first"))?;
        let config_id = crate::domain::input::content_revision(&config).map_err(invalid)?;
        let target = config["model"]
            .as_str()
            .and_then(|model| model.strip_suffix(":model"))
            .filter(|name| {
                name.bytes()
                    .all(|byte| byte.is_ascii_alphanumeric() || byte == b'_')
            })
            .ok_or_else(|| invalid("Select the formally delivered graph model"))?;
        if config["batch"] != graph["data"]["factory"]
            || !config["batch"].is_string()
            || config["batch_params"]
                .as_object()
                .cloned()
                .unwrap_or_default()
                != graph["data"]["params"]
                    .as_object()
                    .cloned()
                    .unwrap_or_default()
        {
            return Err(invalid(
                "Restore or deliver the graph data binding before training",
            ));
        }
        let source = format!("{target}.py");
        let observed = self.open_source(&source)?;
        let expected = self.execute(
            "graph-generate",
            &["--graph", GRAPH_FILE, "--if-graph", &saved_revision],
        )?;
        if !expected.success() || observed.data["revision"] != expected.data["source_sha256"] {
            return Ok(Report::error(
                "workspace_training",
                "WORKSPACE_SOURCE_CONFLICT",
                "The delivered model source differs from the graph.",
                "Review and deliver the current model again.",
            ));
        }
        if graph["training"].is_null() && !graph["objectives"].is_array() {
            return Err(invalid("Choose a training entry or set model objectives"));
        }
        let plan = json!({"graph_revision":saved_revision,"config_revision":config_id,"environment":self.runtime_key()?,
            "source_revision":observed.data["revision"],"source":source,"model":config["model"],
            "training":graph["training"],"batch":config["batch"],"settings":run});
        let plan_revision = crate::domain::input::content_revision(&plan).map_err(invalid)?;
        let Some(confirm) = confirm else {
            return Ok(Report::ok(
                "workspace_training",
                json!({"plan":plan,"plan_revision":plan_revision}),
            ));
        };
        if confirm != plan_revision {
            return Ok(Report::error(
                "workspace_training",
                "WORKSPACE_RUN_CONFLICT",
                "The approved training plan is out of date.",
                "Review the latest training inputs.",
            ));
        }
        let mut args = vec![
            "--training-recipe",
            GRAPH_FILE,
            "--steps",
            &steps,
            "--checkpoint-every",
            &interval,
            "--detach",
            "--request-id",
            id,
            "--if-config-revision",
            &config_id,
        ];
        if let Some(name) = run.name.as_deref().filter(|name| !name.is_empty()) {
            args.extend(["--name", name]);
        }
        if run.supervision {
            args.push("--apply-supervision");
        }
        Self::remember_run_graph(&storage, id, &graph)?;
        self.execute("train", &args)
    }

    pub(super) fn training(&self, operation: Operation) -> io::Result<Report> {
        match operation {
            Operation::Prepare { settings } => self.train_saved(&settings, None),
            Operation::Start { settings, revision } => self.train_saved(&settings, Some(&revision)),
            Operation::Inspect { run } => self.execute("runs", &["show", run_id(&run)?]),
            Operation::Poll { run } => {
                self.execute("runs", &["attach", run_id(&run)?, "--follow=false"])
            }
            Operation::Stop { run } => self.execute("runs", &["stop", run_id(&run)?]),
            Operation::Compare { left, right } => {
                self.execute("runs", &["compare", run_id(&left)?, run_id(&right)?])
            }
            Operation::Resume {
                run,
                checkpoint,
                additional_steps,
                request_id,
                allow_state_reset,
            } => {
                let steps = step_limit(additional_steps)?;
                let mut args = vec![
                    "--resume",
                    run_id(&run)?,
                    "--additional-steps",
                    &steps,
                    "--if-checkpoint-sha256",
                    verified_digest(&checkpoint)?,
                    "--detach",
                    "--request-id",
                    run_id(&request_id)?,
                ];
                if allow_state_reset {
                    args.push("--allow-state-reset");
                }
                self.execute("train", &args)
            }
            Operation::Evaluate {
                run,
                checkpoint,
                evaluator,
                data,
                split,
                samples,
            } => {
                if split.chars().any(char::is_control) || samples == 0 || samples > 1_000_000 {
                    return Err(invalid("Select an evaluation split and sample budget"));
                }
                let mut result = self.execute(
                    "evaluate",
                    &[
                        "--run",
                        run_id(&run)?,
                        "--if-checkpoint-sha256",
                        verified_digest(&checkpoint)?,
                        "--evaluator",
                        &evaluator,
                        "--data",
                        &data,
                        "--split",
                        &split,
                        "--samples",
                        &samples.to_string(),
                    ],
                )?;
                if result.success()
                    && let Some(id) = result.data["evaluation_run_id"]
                        .as_str()
                        .and_then(|id| run_id(id).ok())
                    && let Ok(detail) = self.execute("runs", &["show", id])
                    && detail.success()
                {
                    let evaluation = &detail.data["report"]["data"]["evaluation"];
                    result.data["metrics"] = evaluation["metrics"].clone();
                    result.data["sample_count"] = evaluation["samples_evaluated"].clone();
                }
                Ok(result)
            }
            Operation::Export {
                run,
                checkpoint,
                destination,
                sample,
            } => {
                let name = run_id(&destination)?;
                let sample = sample.as_deref().map(|id| self.capture(id)).transpose()?;
                let base = match std::env::var_os("MODEL_MAVEN_EXPORT_DIR") {
                    Some(path) => {
                        let path = PathBuf::from(path);
                        if !path.is_absolute() {
                            return Err(invalid("Configure an absolute export directory"));
                        }
                        path
                    }
                    None => self
                        .root
                        .parent()
                        .ok_or_else(|| invalid("Configure a separate export directory"))?
                        .join(".model-maven-exports"),
                };
                if base.starts_with(&self.root) {
                    return Err(invalid("Choose an export directory outside this project"));
                }
                directory(&base, true)?;
                let base = base.canonicalize()?;
                if base.starts_with(&self.root) {
                    return Err(invalid("Choose an export directory outside this project"));
                }
                let parent = base.join(sha(self.root.to_string_lossy().as_bytes()));
                directory(&parent, true)?;
                let path = parent.join(name);
                let path = path
                    .to_str()
                    .ok_or_else(|| invalid("Unsupported export destination"))?;
                let mut report = self.execute(
                    "export",
                    &[
                        path,
                        "--run",
                        run_id(&run)?,
                        "--if-checkpoint-sha256",
                        verified_digest(&checkpoint)?,
                    ],
                )?;
                if report.success() && let Some((sample, receipt)) = sample {
                    let verdict = self.attach_inference(Path::new(path), &sample, &receipt.input);
                    report.data["inference"] = verdict.unwrap_or_else(|error|
                        json!({"status":"failed","diagnostic":error.to_string()}));
                    if report.data["inference"]["status"] == "passed"
                        && let Some(count) = report.data["file_count"].as_u64() {
                        report.data["file_count"] = json!(count + 3);
                    }
                }
                Ok(report)
            }
        }
    }

    fn attach_inference(&self, bundle: &Path, sample: &Path, digest: &str) -> io::Result<Value> {
        use std::time::{Duration, Instant};

        let environment = self.environment()?;
        let python = environment.data["selection"]["python"].as_str()
            .ok_or_else(|| invalid("Select a Python environment before verifying the export"))?;
        let python = if Path::new(python).is_absolute() { PathBuf::from(python) } else { self.root.join(python) };
        let sample = sample.to_str().ok_or_else(|| invalid("Unsupported sample path"))?;
        let invoke = |args: &[&str]| -> io::Result<Value> {
            let mut output = tempfile::tempfile()?;
            let mut command = Command::new(&python);
            command.current_dir(bundle).arg("verify_inference.py").args(args)
                .env("PYTHONDONTWRITEBYTECODE", "1").stdin(Stdio::null())
                .stdout(output.try_clone()?).stderr(Stdio::null());
            let mut child = command.spawn()?;
            let started = Instant::now();
            let timeout = Duration::from_secs(self.timeout.unwrap_or(30));
            let status = loop {
                if let Some(status) = child.try_wait()? { break status; }
                if started.elapsed() >= timeout {
                    let _ = child.kill();
                    let _ = child.wait();
                    return Err(invalid("Inference verification exceeded its time budget"));
                }
                std::thread::sleep(Duration::from_millis(40));
            };
            use std::io::{Seek, SeekFrom};
            output.seek(SeekFrom::Start(0))?;
            let mut bytes = Vec::new();
            output.take((GRAPH_LIMIT + 1) as u64).read_to_end(&mut bytes)?;
            let evidence: Value = serde_json::from_slice(&bytes).map_err(|_| invalid("Inference runtime produced no readable report"))?;
            if status.success() { Ok(evidence) }
            else { Err(invalid(evidence["diagnostic"].as_str().unwrap_or("Inference verification failed"))) }
        };
        invoke(&["--record", sample, "--input-sha256", verified_digest(digest)?])?;
        invoke(&[])
    }
}
