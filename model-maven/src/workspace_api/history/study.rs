use super::*;

const STUDY_LIMIT: usize = 256 * 1024;

fn observed_summary(report: &Report) -> Value {
    let metrics: serde_json::Map<_, _> = report.data["graph_metrics"]
        .as_object()
        .into_iter()
        .flatten()
        .filter_map(|(key, value)| {
            let number = value.as_f64().or_else(|| value["value"].as_f64())?;
            Some((key.clone(), json!(number)))
        })
        .collect();
    json!({"outputs":report.data["named_output_observations"],"metrics":metrics})
}

fn component_signature(graph: &Value) -> Vec<Value> {
    graph["definitions"].as_array().into_iter().flatten().map(|row| {
        json!({"id":row["id"],"factory":row["factory"],"parameters":Workspace::graph_identity(&row["params"])})
    }).collect()
}

fn citations(graph: &Value) -> impl Iterator<Item = &Value> {
    graph["contracts"]
        .as_array()
        .into_iter()
        .flatten()
        .map(|row| &row["evidence"]["citation"])
        .filter(|row| row.is_object())
}

fn summary(point: &SavePoint, runs: Option<&Value>) -> Value {
    let graph = &point.graph;
    let split = graph["data"]["params"]["split"]
        .as_str()
        .filter(|value| matches!(*value, "train" | "val" | "validation" | "test"));
    let artifacts: Vec<_> = runs
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .map(|run| {
            json!({"id":run["id"],"name":run["name"],"status":run["status"],
            "steps":run["steps"],"loss":run["loss"],"checkpoint":run["checkpoint"]})
        })
        .collect();
    let evidence: Vec<_> = citations(graph).map(|row| json!({
        "record":row["record_id"],"revision":row["source_revision"],"span":row["span_sha256"]
    })).collect();
    json!({"id":point.id,"name":point.name,"graph":point.graph_identity,
        "nodes":graph["nodes"].as_array().map(Vec::len),"edges":graph["edges"].as_array().map(Vec::len),
        "components":component_signature(graph),
        "data":{"factory":graph["data"]["factory"],"split":split,
            "declaration":Workspace::graph_identity(&graph["data"])},
        "training":{"optimizer":graph["training"]["optimizer"]["factory"],
            "scheduler":graph["training"]["scheduler"]["factory"],
            "declaration":Workspace::graph_identity(&graph["training"])},
        "runs":artifacts,"citations":evidence})
}

impl Workspace {
    pub(super) fn export_study(
        &self,
        storage: &Path,
        left: &SavePoint,
        right: &SavePoint,
        capture: &str,
    ) -> io::Result<Report> {
        if left.id == right.id {
            return Err(invalid("Select two different saved versions."));
        }
        let (_, sample) = self.capture(capture)?;
        let active = self.runtime_key()?;
        let baseline = self.measure_saved_graph(&left.graph, capture)?;
        if !baseline.success() {
            return Ok(baseline);
        }
        let candidate = self.measure_saved_graph(&right.graph, capture)?;
        if !candidate.success() {
            return Ok(candidate);
        }
        let seed = &baseline.data["initialization_seed_decimal"];
        if !seed.is_string()
            || candidate.data["initialization_seed_decimal"] != *seed
            || baseline.data["batch_content"]["digest"] != sample.input
            || candidate.data["batch_content"]["digest"] != sample.input
            || self.runtime_key()? != active
        {
            return Err(invalid(
                "The two versions need the same captured input and initialization.",
            ));
        }
        let runs = self.version_runs(storage)?;
        let entry = |point: &SavePoint, report: &Report| {
            let mut view = summary(point, runs.get(&point.graph_identity));
            view["observed"] = observed_summary(report);
            view["source_files"] = report.data["observed_factories"].as_object().map(|sources| {
                sources.values().filter_map(|source| {
                    Some(json!({"path":source["path"].as_str()?,"sha256":source["sha256"].as_str()?}))
                }).collect::<Vec<_>>()
            }).map_or_else(||json!([]), |rows|json!(rows));
            view
        };
        let data = json!({
            "schema":"model-maven.experiment.v1","project":self.project_id(),"environment":active,
            "input":{"capture":capture,"digest":sample.input,"seed":seed},
            "runtime":{"python":baseline.data["runtime"]["python_version"],"pytorch":baseline.data["runtime"]["pytorch_version"]},
            "versions":[entry(left,&baseline),entry(right,&candidate)]
        });
        if serde_json::to_vec(&data)?.len() > STUDY_LIMIT {
            return Err(invalid("The experiment record exceeds the supported size."));
        }
        let record = json!({"identity":Self::graph_identity(&data),"experiment":data});
        self.open_study(Some(storage), &record)
    }

    pub(super) fn open_study(&self, storage: Option<&Path>, record: &Value) -> io::Result<Report> {
        let view = &record["experiment"];
        let versions = view["versions"]
            .as_array()
            .filter(|items| items.len() == 2)
            .ok_or_else(|| invalid("Open a Model Maven experiment record."))?;
        if view["schema"] != "model-maven.experiment.v1"
            || view["input"]["digest"]
                .as_str()
                .is_none_or(|hash| hash.len() != 64)
            || !view["runtime"].is_object()
            || versions.iter().any(|entry| {
                !entry["id"].is_string()
                    || !entry["name"].is_string()
                    || !entry["graph"].is_string()
                    || !entry["components"].is_array()
                    || !entry["data"].is_object()
                    || !entry["training"].is_object()
                    || !entry["runs"].is_array()
            })
            || record["identity"] != Self::graph_identity(view)
            || serde_json::to_vec(record)?.len() > STUDY_LIMIT + 256
        {
            return Err(invalid(
                "The experiment record is damaged or uses an unsupported version.",
            ));
        }
        let mut issues = Vec::new();
        if view["project"] != self.project_id() {
            issues.push("project");
        }
        if view["environment"] != self.runtime_key()? {
            issues.push("runtime");
        }
        let same_batch = view["input"]["capture"]
            .as_str()
            .and_then(|id| self.capture(id).ok())
            .is_some_and(|(_, saved)| view["input"]["digest"] == saved.input);
        if !same_batch {
            issues.push("capture");
        }
        let points = if view["project"] == self.project_id() {
            storage.map(points).transpose()?.unwrap_or_default()
        } else {
            Vec::new()
        };
        let mut available = Vec::new();
        let mut source_current = true;
        let mut citation_current = true;
        for entry in versions {
            let Some(point) = points
                .iter()
                .find(|point| entry["id"] == point.id && entry["graph"] == point.graph_identity)
            else {
                continue;
            };
            available.push(point.id.clone());
            let sources: serde_json::Map<_, _> = entry["source_files"]
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(|row| Some((row["path"].as_str()?.to_owned(), row.clone())))
                .collect();
            source_current &= self.observed_factories_current(&Value::Object(sources));
            citation_current &= citations(&point.graph).all(|row| {
                self.knowledge_path()
                    .is_some_and(|config| crate::ai::verify_citation(&config, row).is_ok())
            });
        }
        if available.len() != 2 {
            issues.push("versions");
        }
        if !source_current {
            issues.push("source");
        }
        if !citation_current {
            issues.push("citations");
        }
        Ok(Report::ok(
            "workspace_history",
            json!({
                "record":record,"issues":issues,"available_versions":available,"can_replay":issues.is_empty(),
            }),
        ))
    }
}
