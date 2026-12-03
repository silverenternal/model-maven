//! Validation of model-proposed project settings against the editor's observed inventory.
use super::valid_id;
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value, json};
use std::collections::{BTreeMap, HashMap, HashSet};

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct CsvTraining {
    inputs: BTreeMap<String, Vec<String>>,
    targets: Vec<Target>,
    optimizer: Optimizer,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    scheduler: Option<Scheduler>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    split: Option<Split>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    metrics: Vec<Metric>,
    #[serde(default)]
    supervision: Vec<Rule>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    citations: Vec<Citation>,
}

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct Target {
    output: String,
    target: String,
    #[serde(default)]
    columns: Vec<String>,
    loss: String,
    #[serde(default, skip_serializing_if = "Map::is_empty")]
    loss_params: Map<String, Value>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    target_dtype: Option<String>,
}

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct Citation {
    subject: String,
    id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    relation: Option<CitationRelation>,
}

#[derive(Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
enum CitationRelation {
    Supports,
    Conflicts,
    Uncertain,
}

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct Optimizer {
    factory: String,
    #[serde(default)]
    params: Map<String, Value>,
}

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct Scheduler {
    factory: String,
    #[serde(default)]
    params: Map<String, Value>,
    event: String,
}

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct Split {
    train: u32,
    val: u32,
    test: u32,
    seed: u32,
}

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct Metric {
    output: String,
    target: String,
    kind: String,
}

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct Rule {
    output: String,
    port: String,
    mode: String,
}

impl CsvTraining {
    pub(crate) fn apply_observed(self, graph: &mut Value) -> Result<(), String> {
        if !graph["data"]["factory"].is_string() || !self.inputs.is_empty() || self.split.is_some()
            || self.targets.is_empty() || self.targets.iter().any(|target| !target.columns.is_empty())
        {
            return Err("复用已绑定的批次和具名目标。".into());
        }
        if graph["training"]["mode"].as_str().is_some_and(|mode| mode != "managed-step") {
            return Err("请先在工作台确认托管训练模式。".into());
        }
        let nodes = graph["nodes"].as_array_mut().ok_or("图缺少节点。")?;
        let by_id: HashMap<_, _> = nodes.iter().enumerate().filter_map(|(index, node)| {
            (node["kind"] == "output").then(|| node["id"].as_str().map(|id| (id.to_owned(), index))).flatten()
        }).collect();
        let mut objectives = Vec::new();
        let mut target_names = HashSet::new();
        for target in self.targets {
            let node = &nodes[*by_id.get(&target.output).ok_or("目标需要已存在的输出。")?];
            let output = node["output_name"].as_str().unwrap_or(&target.output);
            if !target_names.insert(target.target.clone()) {
                return Err("训练目标名称重复。".into());
            }
            objectives.push(json!({"output":output,"target":target.target,"loss":target.loss,
                "loss_params":target.loss_params,"weight":1.0}));
        }
        for rule in self.supervision {
            let node = &mut nodes[*by_id.get(&rule.output).ok_or("监督规则需要已存在的输出。")?];
            if !node["semantics"][&rule.port].is_string() || !matches!(rule.mode.as_str(),"observe" | "require") {
                return Err("请先在输出上手动标注监督语义。".into());
            }
            let rules = &mut node["draft_rules"][&rule.port];
            if rules.is_null() { *rules = json!([]); }
            let rules = rules.as_array_mut().ok_or("输出规则无效。")?;
            if !rules.iter().any(|previous| previous["kind"] == "finite" && previous["mode"] == rule.mode) {
                rules.push(json!({"kind":"finite","mode":rule.mode}));
            }
        }
        for metric in self.metrics {
            let node = &mut nodes[*by_id.get(&metric.output).ok_or("指标需要已存在的输出。")?];
            let output = node["output_name"].as_str().unwrap_or(&metric.output);
            if !objectives.iter().any(|item| item["output"] == output && item["target"] == metric.target) {
                return Err("指标应引用同一输出的具名训练目标。".into());
            }
            let mut observed = json!({"kind":metric.kind,"target":metric.target});
            if matches!(metric.kind.as_str(), "accuracy" | "f1") { observed["decision"] = json!("argmax"); }
            if metric.kind == "f1" { observed["average"] = json!("macro"); }
            let metrics = &mut node["metrics"];
            if metrics.is_null() { *metrics = json!([]); }
            let metrics = metrics.as_array_mut().ok_or("输出指标无效。")?;
            metrics.retain(|old| old["kind"] != metric.kind);
            metrics.push(observed);
        }
        let old_objectives = graph["objectives"].as_array();
        for objective in &mut objectives {
            if let Some(previous) = old_objectives.into_iter().flatten().find(|item| {
                item["output"] == objective["output"] && item["loss"] == objective["loss"]
            }) {
                objective["weight"] = previous["weight"].clone();
                if objective["loss_params"].as_object().is_some_and(Map::is_empty)
                    && previous["loss_params"].is_object()
                {
                    objective["loss_params"] = previous["loss_params"].clone();
                }
            }
        }
        graph["objectives"] = json!(objectives);
        graph["training"]["mode"] = json!("managed-step");
        if graph["training"]["trial_steps"].is_null() { graph["training"]["trial_steps"] = json!(1); }
        graph["training"]["optimizer"] = json!(self.optimizer);
        if let Some(scheduler) = self.scheduler { graph["training"]["scheduler"] = json!(scheduler); }
        Ok(())
    }

    pub(super) fn operation(
        mut self,
        scope: &Value,
        nodes: &HashMap<String, Value>,
        definitions: &HashMap<String, Value>,
        evidence: &Value,
    ) -> Result<Value, String> {
        let bound = scope["bound"] == true;
        let no_columns = Vec::new();
        let headers = scope["columns"].as_array().unwrap_or(&no_columns);
        if self.targets.is_empty()
            || (!bound && self.inputs.is_empty())
            || (bound && (!self.inputs.is_empty() || self.split.is_some()))
        {
            return Err(
                "Bind a target and preserve any observed batch source and input mapping.".into(),
            );
        }
        let mut used_columns = HashSet::new();
        let mut validate_columns = |columns: &[String], owner: &str| -> Result<(), String> {
            if columns.is_empty() || columns.len() > 256 {
                return Err(format!("{owner}: choose 1–256 CSV columns."));
            }
            for column in columns {
                if !headers.iter().any(|value| value.as_str() == Some(column)) {
                    return Err(format!(
                        "{owner}: column {column} is not in the selected CSV header."
                    ));
                }
                if !used_columns.insert(column.clone()) {
                    return Err(format!(
                        "{owner}: column {column} is already assigned in this proposal."
                    ));
                }
            }
            Ok(())
        };
        for (node, columns) in &self.inputs {
            if nodes.get(node).is_none_or(|entry| {
                entry["kind"] != "input"
                    || entry["outputs"]
                        .as_array()
                        .is_none_or(|ports| ports.len() != 1)
            }) {
                return Err(format!("{node}: choose a visible single-port input."));
            }
            validate_columns(columns, node)?;
        }
        let losses = scope["losses"]
            .as_array()
            .ok_or("Loss catalog is unavailable.")?;
        let mut targets = HashSet::new();
        for target in &self.targets {
            if !valid_id(&target.target)
                || !targets.insert(&target.target)
                || nodes
                    .get(&target.output)
                    .is_none_or(|node| node["kind"] != "output")
            {
                return Err(format!(
                    "{}: choose a visible output and a unique target name.",
                    target.output
                ));
            }
            if !losses
                .iter()
                .any(|loss| loss.as_str() == Some(&target.loss))
            {
                return Err(format!("{}: choose an available loss.", target.output));
            }
            if target.target_dtype.as_deref().is_some_and(|dtype| {
                !matches!(dtype, "int64" | "float32")
                    || (target.loss == "cross_entropy" && dtype != "int64")
                    || (target.loss == "mse" && dtype != "float32")
            }) {
                return Err(format!(
                    "{}: use a target dtype supported by the selected objective.",
                    target.output
                ));
            }
            if !bound
                && target.target_dtype.as_deref() == Some("int64")
                && target.columns.len() != 1
            {
                return Err(format!(
                    "{}: integer class targets require one column.",
                    target.output
                ));
            }
            let parameters = scope["loss_signatures"]
                .get(&target.loss)
                .and_then(Value::as_object);
            if target.loss_params.iter().any(|(name, value)| {
                parameters.is_none_or(|params| !params.contains_key(name))
                    || !(value.is_number() || value.is_boolean())
            }) || parameters.is_some_and(|params| {
                params.iter().any(|(name, required)| {
                    *required == true && !target.loss_params.contains_key(name)
                })
            }) {
                return Err(format!(
                    "{}: supply the observed loss parameter values.",
                    target.output
                ));
            }
            if bound {
                if !target.columns.is_empty()
                    || scope["observed_targets"].get(&target.target).is_none()
                {
                    return Err(format!(
                        "{}: select an observed target from the current batch.",
                        target.target
                    ));
                }
            } else {
                validate_columns(&target.columns, &target.target)?;
            }
        }
        let opt = scope["optimizers"]
            .as_array()
            .into_iter()
            .flatten()
            .find(|item| item["factory"] == self.optimizer.factory)
            .ok_or_else(|| {
                format!(
                    "{}: the optimizer is absent from the observed runtime catalog.",
                    self.optimizer.factory
                )
            })?;
        let found = opt["parameters"]
            .as_object()
            .ok_or("The optimizer signature is unavailable.")?;
        for (name, value) in &self.optimizer.params {
            if !found.contains_key(name) || !(value.is_number() || value.is_boolean()) {
                return Err(format!(
                    "{}: choose an observed numeric or boolean optimizer parameter.",
                    name
                ));
            }
        }
        for (name, required) in found {
            if *required == true && !self.optimizer.params.contains_key(name) {
                return Err(format!(
                    "{}: required optimizer parameter {name} is missing.",
                    self.optimizer.factory
                ));
            }
        }
        if let Some(schedule) = &self.scheduler {
            let found = scope["schedulers"]
                .as_array()
                .into_iter()
                .flatten()
                .find(|spec| spec["factory"] == schedule.factory)
                .and_then(|spec| spec["parameters"].as_object())
                .ok_or("Choose a scheduler discovered in the selected runtime.")?;
            if schedule.event != "update"
                || schedule.params.iter().any(|(name, value)| {
                    !found.contains_key(name) || !(value.is_number() || value.is_boolean())
                })
                || found.iter().any(|(name, required)| {
                    *required == true && !schedule.params.contains_key(name)
                })
            {
                return Err("Use the observed scheduler parameters and an update event.".into());
            }
        }
        if self.split.as_ref().is_some_and(|split| {
            split.train == 0
                || split.val == 0
                || [split.train, split.val, split.test]
                    .into_iter()
                    .any(|value| value > 1000000)
        }) {
            return Err(
                "An experimental CSV split needs positive train and validation weights.".into(),
            );
        }
        let mut metric_keys = HashSet::new();
        if self.metrics.len() > 16
            || self.metrics.iter().any(|metric| {
                !scope["metrics"]
                    .as_array()
                    .is_some_and(|kinds| kinds.contains(&json!(metric.kind)))
                    || !self.targets.iter().any(|target| {
                        target.output == metric.output && target.target == metric.target
                    })
                    || !metric_keys.insert((&metric.output, &metric.kind))
            })
        {
            return Err(
                "Use the available metrics on the proposed matching output and target.".into(),
            );
        }
        for rule in &self.supervision {
            let marked = scope["marked_outputs"][&rule.output].as_array();
            if marked
                .is_none_or(|ports| !ports.iter().any(|port| port.as_str() == Some(&rule.port)))
                || !matches!(rule.mode.as_str(), "observe" | "require")
            {
                return Err(format!(
                    "{}.{}: mark the output port and choose observe or require.",
                    rule.output, rule.port
                ));
            }
        }
        let hits = evidence["evidence"].as_array();
        if self.citations.len() > 32 {
            return Err("Cite at most 32 project evidence links.".into());
        }
        let mut citations = HashSet::new();
        self.citations
            .retain(|citation| citations.insert((citation.subject.clone(), citation.id.clone())));
        for citation in &self.citations {
            if !(nodes.contains_key(&citation.subject)
                || citation
                    .subject
                    .strip_prefix("definition:")
                    .is_some_and(|id| definitions.contains_key(id))
                || matches!(citation.subject.as_str(), "data" | "training"))
                || citation.subject.len() > 180
                || hits.is_none_or(|hits| !hits.iter().any(|hit| hit["id"] == citation.id))
            {
                return Err("Cite a returned NewEra evidence ID and a graph node, definition, data or training setting.".into());
            }
        }
        Ok(
            json!({"action":if bound {"configure_observed_training"} else {"configure_csv_training"},"settings":self}),
        )
    }
}
