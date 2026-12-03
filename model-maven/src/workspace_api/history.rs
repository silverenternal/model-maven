use super::{runtime::write_state, *};

mod study;

const MAX_POINTS: usize = 32;

#[derive(Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub(crate) enum Operation {
    List,
    Save {
        base: String,
        name: String,
    },
    Preview {
        base: String,
        point: String,
    },
    Fork {
        base: String,
        point: String,
        request_id: String,
    },
    Compare {
        base: String,
        point: String,
        capture: String,
    },
    ExportStudy {
        left: String,
        right: String,
        capture: String,
    },
    OpenStudy {
        record: Value,
    },
}

#[derive(Deserialize, Serialize)]
struct SavePoint {
    id: String,
    name: String,
    graph: Value,
    graph_identity: String,
    environment: String,
    sources: Value,
    saved_at_ms: u64,
}

fn points(storage: &Path) -> io::Result<Vec<SavePoint>> {
    read(&storage.join("save-points.json"), STATE_LIMIT)?
        .map(|bytes| serde_json::from_slice(&bytes).map_err(invalid))
        .transpose()
        .map(Option::unwrap_or_default)
}

fn timestamp() -> u64 {
    use std::time::{SystemTime, UNIX_EPOCH};
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis() as u64
}

impl Workspace {
    pub(super) fn remember_run_graph(storage: &Path, run: &str, graph: &Value) -> io::Result<()> {
        let index = storage.join("run-graphs");
        directory(&index, true)?;
        let file = index.join(format!("{}.json", sha(run.as_bytes())));
        let identity = json!({"graph_identity":Self::graph_identity(graph)});
        if let Some(bytes) = read(&file, 4096)? {
            if serde_json::from_slice::<Value>(&bytes).map_err(invalid)? != identity {
                return Err(invalid(
                    "This training request already belongs to a different model version.",
                ));
            }
            return Ok(());
        }
        write_state(&file, &identity)
    }

    fn version_runs(&self, storage: &Path) -> io::Result<serde_json::Map<String, Value>> {
        let run_index = storage.join("run-graphs");
        let mut runs = serde_json::Map::new();
        if directory(&run_index, false).is_ok() {
            let report = self.execute("runs", &["list"])?;
            if report.success() {
                for record in report.data["runs"].as_array().into_iter().flatten() {
                    let Some(id) = record["id"].as_str() else {
                        continue;
                    };
                    let key = record["request_id"].as_str().unwrap_or(id);
                    let path = |key: &str| run_index.join(format!("{}.json", sha(key.as_bytes())));
                    let flow = read(&path(key), 4096)?;
                    let stored = match flow {
                        Some(bytes) => Some(bytes),
                        None if key != id => read(&path(id), 4096)?,
                        None => None,
                    };
                    let Some(bytes) = stored else { continue };
                    let identity: Value = serde_json::from_slice(&bytes).map_err(invalid)?;
                    if let Some(key) = identity["graph_identity"].as_str() {
                        runs.entry(key.to_owned()).or_insert_with(|| json!([])).as_array_mut()
                                .expect("run index rows are arrays")
                                .push(json!({"id":id,"name":record["name"],"status":record["status"],
                                    "steps":record["summary"]["completed_steps"],"loss":record["summary"]["mean_loss"],
                                    "checkpoint":record["checkpoint"]["sha256"]}));
                    }
                }
            }
        }
        Ok(runs)
    }

    pub(super) fn history(&self, operation: Operation) -> io::Result<Report> {
        let result = |data| Ok(Report::ok("workspace_history", data));
        if let Operation::OpenStudy { record } = &operation {
            let storage = self.storage(false)?;
            return self.open_study(storage.as_deref(), record);
        }
        if matches!(operation, Operation::List) {
            let Some(storage) = self.storage(false)? else {
                return result(json!({"points":[]}));
            };
            let points = points(&storage)?;
            let runs = if points.is_empty() {
                serde_json::Map::new()
            } else {
                self.version_runs(&storage)?
            };
            let runtime = self.runtime_key()?;
            let views: Vec<_> = points.iter().rev().map(|point| json!({
                "id":point.id, "name":point.name, "graph_identity":point.graph_identity,
                "saved_at_ms":point.saved_at_ms, "runs":runs.get(&point.graph_identity).cloned().unwrap_or_else(||json!([])),
                "evidence_current":point.environment == runtime && self.observed_factories_current(&point.sources),
                "has_evidence":point.sources.is_object()
            })).collect();
            return result(json!({"points":views}));
        }
        let storage = self.storage(true)?.expect("workspace storage initialized");
        let checked = |base: &str| -> io::Result<Draft> {
            let draft = self.load(Some(&storage), self.saved()?)?;
            if Self::revision(&draft) != base {
                return Err(invalid(
                    "The current draft changed. Reload the save point preview.",
                ));
            }
            Ok(draft)
        };
        let pick = |id: &str| -> io::Result<SavePoint> {
            points(&storage)?
                .into_iter()
                .find(|row| row.id == id)
                .ok_or_else(|| invalid("Select a saved model version."))
        };
        match operation {
            Operation::List | Operation::OpenStudy { .. } => unreachable!(),
            Operation::ExportStudy {
                left,
                right,
                capture,
            } => self.export_study(&storage, &pick(&left)?, &pick(&right)?, &capture),
            Operation::Save { base, name } => {
                let name = name.trim();
                if name.is_empty() || name.len() > 160 || name.chars().any(char::is_control) {
                    return Err(invalid("Enter a model version name."));
                }
                let _guard = lock(&storage)?;
                let draft = checked(&base)?;
                let mut points = points(&storage)?;
                let id = sha(&serde_json::to_vec(&(base, name))?);
                if points.iter().any(|point| point.id == id) {
                    return result(json!({"id":id,"duplicate":true}));
                }
                if points.len() >= MAX_POINTS {
                    return Err(invalid("This project has reached its save point limit."));
                }
                let observed = self.observed_report(&draft.graph)?;
                points.push(SavePoint {
                    id: id.clone(),
                    name: name.to_owned(),
                    graph_identity: Self::graph_identity(&draft.graph),
                    graph: draft.graph,
                    environment: self.runtime_key()?,
                    sources: observed["data"]["observed_factories"].clone(),
                    saved_at_ms: timestamp(),
                });
                let value = json!(points);
                if serde_json::to_vec(&value)?.len() > STATE_LIMIT {
                    return Err(invalid("The model save point is too large."));
                }
                write_state(&storage.join("save-points.json"), &value)?;
                result(json!({"id":id}))
            }
            Operation::Preview { base, point } => {
                let draft = checked(&base)?;
                let point = pick(&point)?;
                let changes: Vec<_> = [
                    "nodes",
                    "edges",
                    "definitions",
                    "data",
                    "objectives",
                    "training",
                    "supervision",
                    "contracts",
                ]
                .into_iter()
                .filter(|key| draft.graph[*key] != point.graph[*key])
                .collect();
                result(
                    json!({"base":base,"id":point.id,"name":point.name,"changed":changes,
                    "node_count":point.graph["nodes"].as_array().map(Vec::len),
                    "same_graph":Self::graph_identity(&draft.graph) == point.graph_identity}),
                )
            }
            Operation::Fork {
                base,
                point,
                request_id,
            } => {
                let point = pick(&point)?;
                let draft = checked(&base)?;
                if !points(&storage)?
                    .iter()
                    .any(|saved| saved.graph == draft.graph)
                {
                    let backup = self.history(Operation::Save {
                        base: base.clone(),
                        name: format!("Before restoring {}", &point.id[..12]),
                    })?;
                    if !backup.success() {
                        return Ok(backup);
                    }
                }
                self.edit(&base, request_id, Edit::Replace(point.graph))
            }
            Operation::Compare {
                base,
                point,
                capture,
            } => {
                let draft = checked(&base)?;
                let point = pick(&point)?;
                let left = self.measure_saved_graph(&point.graph, &capture)?;
                let right = self.measure_saved_graph(&draft.graph, &capture)?;
                checked(&base)?;
                let same_input = left.data["batch_content"]["digest"].is_string()
                    && left.data["batch_content"]["digest"]
                        == right.data["batch_content"]["digest"];
                let comparable = same_input
                    && left.success()
                    && right.success()
                    && left.data["initialization_seed_decimal"].is_string()
                    && left.data["initialization_seed_decimal"]
                        == right.data["initialization_seed_decimal"];
                let summary = |report: Report| {
                    json!({"status":report.status,"diagnostics":report.diagnostics,
                    "output":report.data["named_output_observations"], "metrics":report.data["graph_metrics"]})
                };
                result(
                    json!({"baseline":summary(left),"candidate":summary(right),"comparable":comparable,"same_input":same_input}),
                )
            }
        }
    }
}
