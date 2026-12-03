//! Narrow MCP interface for an editor-owned, per-turn work directory.
//! The model may submit suggestions here. Only the editor can apply them.
mod decisions;
mod execution;
mod experience;
pub(crate) mod experiment;
pub(crate) mod local_newera;
mod newera;
pub(crate) mod project;
mod project_tools;
mod task;

pub(super) fn newera_relative_ok(path: &Path) -> bool {
    newera::workspace::relative_file(path)
}

pub fn task_journal(directory: &Path, write: bool) -> Value {
    task::journal(directory, write)
}

pub fn task_dispatch(directory: &Path, id: &str, action: &str) -> Value {
    task::dispatch(directory, id, action)
}

pub fn task_decisions(directory: &Path, id: &str, action: &str, argument: Option<&str>) -> Value {
    task::decision_command(directory,id,action,argument)
}

pub fn task_trace(directory: &Path, id: &str, review: bool) -> Value {
    task::trace::command(directory,id,review)
}

pub fn task_source_impact(directory: &Path) -> Value {
    task::source_impact(directory)
}

pub fn task_fingerprints() -> Value {
    task::fingerprints()
}

pub fn evaluate_experiment() -> Value {
    let mut bytes = Vec::new();
    if io::stdin()
        .take(MAX_CONTEXT + 1)
        .read_to_end(&mut bytes)
        .is_err()
        || bytes.len() as u64 > MAX_CONTEXT
    {
        return json!({"status":"invalid_report"});
    }
    serde_json::from_slice(&bytes).map_or_else(
        |_| json!({"status":"invalid_report"}),
        |payload| experiment::evaluate(&payload),
    )
}

pub fn task_review(directory: &Path, task: &str, digest: Option<&str>) -> Value {
    task::review(directory, task, digest)
}

pub fn task_execution(action: &str, directory: &Path, task: &str, args: &[String]) -> Value {
    execution::cli(action, directory, task, args)
}

pub fn run_newera_job(directory: &Path, config: &Path, id: &str) -> Value {
    match newera::jobs::run(directory, config, id) {
        Ok(()) => json!({"status":"ready"}),
        Err(error) => json!({"status":error.code()}),
    }
}

pub(crate) fn start_workspace_evidence(
    directory: &Path, config: &Path, context: &Value, target: &Value,
) -> Value {
    match newera::jobs::begin(directory, config, context, &target.to_string()) {
        Ok(job) => json!({"status":"accepted","job":job}),
        Err(error) => json!({"status":error.code()}),
    }
}

pub fn task_evidence_jobs(directory: &Path, config: &Path, task: &str, id: Option<&str>) -> Value {
    let outcome = if let Some(id) = id {
        newera::jobs::task_job(directory, config, task, id)
    } else {
        newera::jobs::task_jobs(directory, config, task)
    };
    outcome.unwrap_or_else(|error| json!({"status":error.code()}))
}

pub(crate) fn control_evidence_job(directory: &Path, config: &Path, task: &str, id: &str, cancel: bool) -> Value {
    newera::jobs::control_task_job(directory, config, task, id, cancel)
        .unwrap_or_else(|error| json!({"status":error.code()}))
}

pub fn newera_knowledge(config: &Path, action: &str) -> Value {
    newera::manage_knowledge(config, action)
}

pub fn newera_experience(config: &Path, action: &str, input: &Path) -> Value {
    let load = || -> io::Result<Value> {
        let file = File::open(input)?;
        let mut bytes = Vec::new();
        file.take(512 * 1024 + 1).read_to_end(&mut bytes)?;
        if bytes.len() > 512 * 1024 {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "Experience input too large",
            ));
        }
        Ok(serde_json::from_slice(&bytes)?)
    };
    match load() {
        Ok(input) => experience::execute(config, action, &input),
        Err(_) => json!({"status":"receipt_invalid"}),
    }
}

pub fn check_newera(config: &Path) -> Value {
    newera::check(config)
}

pub fn newera_scope(config: &Path) -> Value {
    newera::scope(config)
}

pub(crate) fn valid_citation(source: &Value) -> bool {
    serde_json::from_value::<newera::subscriptions::Citation>(source.clone())
        .is_ok_and(|citation| citation.valid())
}

pub(crate) fn verify_citation(config: &Path, source: &Value) -> Result<(), &'static str> {
    let citation = serde_json::from_value(source.clone()).map_err(|_| "invalid_citation")?;
    newera::subscriptions::verify(config, &citation, None).map(|_| ()).map_err(newera::Failure::code)
}

pub(crate) use experience::{validate_transfer_reference, verify_transfer_reference};
pub(crate) use experience::subgraph::{adapt as adapt_local_subgraph, extract as extract_local_subgraph};

pub(crate) fn workspace_citation(config: &Path, evidence: &Value, evidence_id: &str) -> Option<Value> {
    let hit = evidence["evidence"].as_array()?.iter().find(|hit| hit["id"] == evidence_id)?;
    let publication_id = evidence_id.split_once(':')?.0;
    let publication = evidence["publications"].as_array()?.iter().find(|entry| entry["id"] == publication_id)?;
    let proof = newera::subscriptions::Citation::from_hit(&evidence["snapshot_id"], hit)?
        .bind_receipt(&publication["request_id"], &publication["id"])?;
    let citation = json!(proof);
    verify_citation(config,&citation).ok()?;
    Some(json!({"citation":citation,"snapshot_id":evidence["snapshot_id"],"record_id":hit["record_id"],
        "request_id":publication["request_id"],"publication_id":publication_id,"source_revision":hit["source_revision"],"span_sha256":hit["span_sha256"]}))
}

pub(crate) fn workspace_experience_context(config: &Path, graph: &Value, anchor: Option<&str>, intent: &str, torch: &str, snapshot: &Value) -> Value {
    let topology = experience::execute(config, "topology", &json!({"graph":graph,"anchor":anchor}));
    if topology["status"] != "ready" {
        return Value::Null;
    }
    let intent: String = intent.char_indices().take_while(|(index, ch)| index + ch.len_utf8() <= 500).map(|(_, ch)| ch).collect();
    json!({"intent":intent,"snapshot_id":snapshot,"torch":torch,"topology":topology["key"],
        "local_behavior":topology["local_behavior"],"protected_metrics":topology["protected_metrics"]})
}

pub(crate) fn revalidate_workspace_evidence(config: &Path, evidence: &Value) -> Value {
    let sources: Vec<_> = evidence["evidence"]
        .as_array()
        .into_iter()
        .flatten()
        .filter(|hit| hit["record_id"].is_string() && hit["source_category"].is_string())
        .map(|hit| {
            json!({"record_id":hit["record_id"], "source_category":hit["source_category"],
                "source_revision":hit["source_revision"], "source_family":hit["source_family"],
                "record_sha256":hit["record_sha256"], "expires_at":hit["experience"]["expires_at"]})
        })
        .collect();
    newera::revalidate(config, &json!({"snapshot_id":evidence["snapshot_id"],
        "publications":evidence["publications"],"evidence":evidence["evidence"],"relations":evidence["relations"],"sources":sources}))
}

pub fn revalidate_newera(config: &Path, receipt: &Path) -> Value {
    let read = || -> io::Result<Value> {
        let file = File::open(receipt)?;
        let mut bytes = Vec::new();
        file.take(MAX_CONTEXT + 1).read_to_end(&mut bytes)?;
        if bytes.len() as u64 > MAX_CONTEXT {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "Receipt too large",
            ));
        }
        Ok(serde_json::from_slice(&bytes)?)
    };
    match read() {
        Ok(receipt) => newera::revalidate(config, &receipt),
        Err(_) => json!({"status":"invalid_response"}),
    }
}

mod catalog;
mod provider;
mod turn;

use newera::jobs::EvidenceTarget;
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value, json};
use std::{
    collections::{HashMap, HashSet},
    fs::{self, File},
    io::{self, Read, Write},
    path::{Path, PathBuf},
    sync::Mutex,
};
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokitai::tool;
use tokitai_mcp_server::StdioServer;

const MAX_CONTEXT: u64 = 64 * 1024;
const CONTEXT: &str = "model-maven-context.json";
const EXPERIMENT_REPORTS: [&str; 4] = ["prediction", "drop_in", "equal_tuning_budget", "study_sequence"];

fn save_experiment(token: &str, category: &str, result: &Value) -> io::Result<()> {
    if !EXPERIMENT_REPORTS.contains(&category) {
        return Err(io::ErrorKind::InvalidInput.into());
    }
    let mut file = tempfile::NamedTempFile::new_in(".")?;
    serde_json::to_writer(&mut file, &json!({"turn_token":token,"result":result}))?;
    file.flush()?;
    file.persist(format!("model-maven-experiment-{category}.json"))
        .map(drop)
        .map_err(|error| error.error)
}
const SUGGESTION: &str = "model-maven-suggestion.json";

fn read_evidence(token: &str) -> Value {
    let result = (|| -> io::Result<Value> {
        let file = File::open(newera::EVIDENCE)?;
        let mut bytes = Vec::new();
        file.take(MAX_CONTEXT + 1).read_to_end(&mut bytes)?;
        if bytes.len() as u64 > MAX_CONTEXT {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "Evidence too large",
            ));
        }
        Ok(serde_json::from_slice(&bytes)?)
    })();
    result
        .ok()
        .filter(|receipt| receipt["turn_token"] == token)
        .map_or(Value::Null, |receipt| receipt["result"].clone())
}

#[derive(Default)]
struct Canvas {
    tools: catalog::Profile,
    inspected_turn: Mutex<Option<String>>,
    newera_config: Option<PathBuf>,
    execution: Option<ExecutionHost>,
    evidence_directory: Option<PathBuf>,
    evidence_jobs: Mutex<StagedQueries>,
    project_tools: Option<project_tools::ProjectTools>,
}

#[derive(Default)]
struct StagedQueries {
    turn: String,
    requests: HashMap<String, String>,
    results: Map<String, Value>,
    retries: std::collections::HashSet<String>,
    observed: HashSet<String>,
    last_result_ms: HashMap<String, u64>,
}

pub struct ExecutionHost {
    pub directory: PathBuf,
    pub task: String,
    pub ticket: String,
    pub graph: String,
}

fn read_context() -> io::Result<Value> {
    let file = File::open(CONTEXT)?;
    if !file.metadata()?.is_file() {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "Expected a context file",
        ));
    }
    let mut bytes = Vec::new();
    file.take(MAX_CONTEXT + 1).read_to_end(&mut bytes)?;
    if bytes.len() as u64 > MAX_CONTEXT {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "Context exceeds the size limit",
        ));
    }
    Ok(serde_json::from_slice(&bytes)?)
}

fn propose(context: &Value, change: Value) -> io::Result<()> {
    // A single candidate per turn. The editor validates the suggestion again
    // against its local snapshot and runs the existing graph planner.
    let mut file = File::options()
        .write(true)
        .create_new(true)
        .open(SUGGESTION)?;
    let result = serde_json::to_writer(
        &mut file,
        &json!({
            "revision": context["revision"], "turn_token": context["turn_token"], "change": change,
        }),
    )
    .map_err(io::Error::from)
    .and_then(|()| file.flush());
    if result.is_err() {
        let _ = fs::remove_file(SUGGESTION);
    }
    result
}

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct Endpoint {
    node: String,
    port: String,
}

#[derive(Deserialize)]
#[serde(tag = "action", rename_all = "snake_case", deny_unknown_fields)]
enum CanvasEdit {
    ConfigureCsvTraining {
        settings: project::CsvTraining,
    },
    ConfigureObservedTraining {
        settings: project::CsvTraining,
    },
    AddInput {
        id: String,
        width: Option<u32>,
        shape: Option<Vec<Option<u32>>>,
        dtype: Option<String>,
    },
    AddOutput {
        id: String,
        name: Option<String>,
    },
    SetParameter {
        definition: String,
        name: String,
        value: Value,
    },
    SetTrainingParameter {
        group: String,
        name: String,
        value: Value,
    },
    AddDefinition {
        id: String,
        operator: String,
        params: Map<String, Value>,
    },
    AddCall {
        id: String,
        definition: String,
        inputs: Option<Vec<String>>,
        outputs: Option<Vec<String>>,
        call_style: Option<String>,
        output_style: Option<String>,
    },
    AddMerge {
        id: String,
        kind: String,
        inputs: Vec<String>,
        axis: Option<i64>,
    },
    UseDefinition {
        node: String,
        definition: String,
    },
    Connect {
        from: Endpoint,
        to: Endpoint,
    },
    Disconnect {
        from: Endpoint,
        to: Endpoint,
    },
    RemoveNode {
        node: String,
    },
    RemoveDefinition {
        definition: String,
    },
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Alternative {
    label: String,
    operations: Vec<CanvasEdit>,
    #[serde(default)]
    checks: Vec<String>,
    #[serde(default)]
    evidence_ids: Vec<String>,
    #[serde(default)]
    objectives: Vec<MetricObjective>,
}

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct MetricObjective {
    key: String,
    direction: MetricDirection,
    minimum_delta: f64,
}

#[derive(Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
enum MetricDirection {
    Increase,
    Decrease,
    Preserve,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ContractProposal {
    id: String,
    mode: String,
    evidence_id: String,
    rule: Value,
}

fn valid_id(id: &str) -> bool {
    !id.is_empty()
        && id.len() <= 128
        && id
            .bytes()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, b'_' | b'-'))
}

fn scalar_type_matches(previous: &Value, value: &Value) -> bool {
    previous.is_number() && value.is_number() || previous.is_boolean() && value.is_boolean()
}

struct BatchScope {
    nodes: HashMap<String, Value>,
    definitions: HashMap<String, Value>,
    training: Value,
}

fn indexed(values: &Value) -> HashMap<String, Value> {
    values
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|item| Some((item["id"].as_str()?.to_owned(), item.clone())))
        .collect()
}

impl BatchScope {
    fn new(context: &Value) -> Self {
        Self {
            nodes: indexed(&context["topology"]["nodes"]),
            definitions: indexed(&context["topology"]["definitions"]),
            training: context["topology"]["training"].clone(),
        }
    }

    fn check_port(&self, endpoint: &Endpoint, direction: &str) -> Result<(), &'static str> {
        if self
            .nodes
            .get(&endpoint.node)
            .and_then(|node| node[direction].as_array())
            .is_some_and(|ports| ports.iter().any(|port| port == &endpoint.port))
        {
            return Ok(());
        }
        Err("An endpoint is outside the current canvas scope or its port does not exist.")
    }

    fn operation(&mut self, edit: CanvasEdit, catalog: &Value) -> Result<Value, &'static str> {
        match edit {
            CanvasEdit::ConfigureCsvTraining { .. }
            | CanvasEdit::ConfigureObservedTraining { .. } => {
                Err("Project settings must follow canvas edits.")
            }
            CanvasEdit::AddInput { id, width, shape, dtype } => {
                let shape = match (shape, width) {
                    (None, Some(width)) if (1..=256).contains(&width) => vec![None, Some(width)],
                    (Some(shape), None)
                        if (1..=8).contains(&shape.len())
                            && shape
                                .iter()
                                .flatten()
                                .all(|axis| (1..=65536).contains(axis)) =>
                    {
                        shape
                    }
                    _ => {
                        return Err(
                            "Supply width (1–256) or a shape of up to 8 axes, using null for dynamic axes.",
                        );
                    }
                };
                if !valid_id(&id)
                    || self.nodes.contains_key(&id)
                    || !id
                        .bytes()
                        .next()
                        .is_some_and(|byte| byte.is_ascii_alphabetic() || byte == b'_')
                    || id.contains('-')
                {
                    return Err("Provide a new Python input name.");
                }
                let mut node = json!({"id":id,"kind":"input","inputs":[],"outputs":["value"],"output_shapes":{"value":shape}});
                if let Some(dtype) = dtype {
                    let mut bytes = dtype.bytes();
                    if dtype.len() > 64 || !bytes.next().is_some_and(|byte| byte.is_ascii_alphabetic())
                        || !bytes.all(|byte| byte.is_ascii_alphanumeric() || byte == b'_') {
                        return Err("Supply the dtype name from the selected runtime.");
                    }
                    node["output_dtypes"] = json!({"value":dtype});
                }
                self.nodes.insert(id, node.clone());
                Ok(json!({"action":"add_node","node":node}))
            }
            CanvasEdit::AddOutput { id, name } => {
                if !valid_id(&id)
                    || self.nodes.contains_key(&id)
                    || name.as_ref().is_some_and(|name| !valid_id(name))
                {
                    return Err("Provide a new output ID.");
                }
                let mut node = json!({"id":id,"kind":"output","inputs":["value"],"outputs":[]});
                if let Some(name) = name {
                    node["output_name"] = json!(name);
                }
                self.nodes.insert(id, node.clone());
                Ok(json!({"action":"add_node","node":node}))
            }
            CanvasEdit::SetParameter {
                definition,
                name,
                value,
            } => {
                let Some(params) = self
                    .definitions
                    .get_mut(&definition)
                    .and_then(|item| item["parameters"].as_object_mut())
                else {
                    return Err("The component definition is outside the current canvas scope.");
                };
                if !params
                    .get(&name)
                    .is_some_and(|previous| scalar_type_matches(previous, &value))
                {
                    return Err(
                        "Use an existing numeric or boolean parameter and preserve its type.",
                    );
                }
                params.insert(name.clone(), value.clone());
                Ok(
                    json!({"action":"set_parameter","definition":definition,"name":name,"value":value}),
                )
            }
            CanvasEdit::SetTrainingParameter { group, name, value } => {
                let valid = matches!(group.as_str(), "optimizer" | "scheduler")
                    && self.training[&group]["params"]
                        .get(&name)
                        .is_some_and(|previous| scalar_type_matches(previous, &value));
                if !valid {
                    return Err(
                        "Use an existing numeric or boolean training parameter from the declared recipe.",
                    );
                }
                Ok(
                    json!({"action":"set_training_parameter","group":group,"name":name,"value":value}),
                )
            }
            CanvasEdit::AddDefinition {
                id,
                operator,
                params,
            } => {
                if !valid_id(&id) || self.definitions.contains_key(&id) {
                    return Err("Use a new valid component definition ID.");
                }
                let item = catalog
                    .as_array()
                    .into_iter()
                    .flatten()
                    .find(|item| item["id"] == operator || item["reference"] == operator);
                let Some(factory) = item.and_then(|item| item["reference"].as_str()) else {
                    return Err("Use an operator from the observed catalog.");
                };
                if let Some(signature) = item.and_then(|item| item["parameters"].as_object()) {
                    let scalar = |value: &Value| {
                        value.is_number()
                            || value.is_boolean()
                            || value.is_null()
                            || value.as_str().is_some_and(|str| {
                                str.len() <= 160 && !str.chars().any(char::is_control)
                            })
                    };
                    if params.len() > 32
                        || params.iter().any(|(name, value)| {
                            !signature.contains_key(name)
                                || !(scalar(value)
                                    || value.as_array().is_some_and(|row| {
                                        row.len() <= 32 && row.iter().all(scalar)
                                    }))
                        })
                        || signature
                            .iter()
                            .any(|(name, required)| *required == true && !params.contains_key(name))
                    {
                        return Err(
                            "Supply parameters from the observed constructor signature, including required values.",
                        );
                    }
                } else if params.len() != 2
                    || ["in_features", "out_features"].iter().any(|key| {
                        !params
                            .get(*key)
                            .and_then(Value::as_u64)
                            .is_some_and(|n| n > 0 && n <= u32::MAX.into())
                    })
                {
                    return Err(
                        "Projection factories require positive integer in_features and out_features.",
                    );
                }
                self.definitions
                    .insert(id.clone(), json!({"parameters":params}));
                Ok(
                    json!({"action":"add_definition","definition":{"id":id,"factory":factory,"params":params}}),
                )
            }
            CanvasEdit::AddCall {
                id,
                definition,
                inputs,
                outputs,
                call_style,
                output_style,
            } => {
                if !valid_id(&id)
                    || self.nodes.contains_key(&id)
                    || !self.definitions.contains_key(&definition)
                {
                    return Err("Use a new node ID and an available definition.");
                }
                let inputs = inputs.unwrap_or_else(|| vec!["value".into()]);
                let outputs = outputs.unwrap_or_else(|| vec!["value".into()]);
                let ports = |values: &[String]| {
                    (1..=16).contains(&values.len())
                        && values.iter().all(|port| valid_id(port))
                        && values
                            .iter()
                            .collect::<std::collections::HashSet<_>>()
                            .len()
                            == values.len()
                };
                let call_style = call_style.as_deref().unwrap_or("positional");
                if !ports(&inputs)
                    || !ports(&outputs)
                    || !matches!(call_style, "positional" | "keyword" | "list")
                    || output_style
                        .as_deref()
                        .is_some_and(|style| !matches!(style, "mapping" | "sequence"))
                {
                    return Err(
                        "Use 1–16 unique named ports and a supported call and output style.",
                    );
                }
                let mut node = json!({"id":id,"kind":"call","definition":definition,"call_style":call_style,"inputs":inputs,"outputs":outputs});
                if let Some(style) = output_style {
                    node["output_style"] = json!(style);
                }
                self.nodes.insert(id, node.clone());
                Ok(json!({"action":"add_node","node":node}))
            }
            CanvasEdit::AddMerge {
                id,
                kind,
                inputs,
                axis,
            } => {
                if !valid_id(&id)
                    || self.nodes.contains_key(&id)
                    || !matches!(kind.as_str(), "add" | "concat")
                    || !(2..=16).contains(&inputs.len())
                    || inputs.iter().any(|port| !valid_id(port))
                    || (kind == "concat") != axis.is_some()
                {
                    return Err(
                        "Use a new Add or Concat node ID and 2–16 valid input ports. Concat requires an axis.",
                    );
                }
                let mut node = json!({"id":id,"kind":kind,"inputs":inputs,"outputs":["value"]});
                if let Some(axis) = axis {
                    node["axis"] = json!(axis);
                }
                self.nodes.insert(id, node.clone());
                Ok(json!({"action":"add_node","node":node}))
            }
            CanvasEdit::UseDefinition { node, definition } => {
                if !self
                    .nodes
                    .get(&node)
                    .is_some_and(|item| item["kind"] == "call")
                    || !self.definitions.contains_key(&definition)
                {
                    return Err("Use a visible call node and an available definition.");
                }
                Ok(json!({"action":"update_node","id":node,"changes":{"definition":definition}}))
            }
            CanvasEdit::Connect { from, to } => {
                self.check_port(&from, "outputs")?;
                self.check_port(&to, "inputs")?;
                Ok(json!({"action":"connect","from":from,"to":to}))
            }
            CanvasEdit::Disconnect { from, to } => {
                self.check_port(&from, "outputs")?;
                self.check_port(&to, "inputs")?;
                Ok(json!({"action":"disconnect","from":from,"to":to}))
            }
            CanvasEdit::RemoveNode { node } => {
                if !self.nodes.get(&node).is_some_and(|item| {
                    matches!(item["kind"].as_str(), Some("call" | "add" | "concat"))
                }) {
                    return Err(
                        "Only visible call and merge nodes can be removed. Disconnect their edges first.",
                    );
                }
                self.nodes.remove(&node);
                Ok(json!({"action":"remove_node","id":node,"cascade":false}))
            }
            CanvasEdit::RemoveDefinition { definition } => {
                if self.definitions.remove(&definition).is_none() {
                    return Err("The definition is outside the current canvas scope.");
                }
                Ok(json!({"action":"remove_definition","id":definition}))
            }
        }
    }
}

fn compile_operations(
    context: &Value,
    operations_json: &str,
    evidence: &Value,
) -> Result<Vec<Value>, Value> {
    if !context["topology"].is_object() || operations_json.len() > 16 * 1024 {
        return Err(
            json!({"error":"A graph selection and a batch of at most 16 KiB are required."}),
        );
    }
    let edits: Vec<CanvasEdit> = match serde_json::from_str(operations_json) {
        Ok(edits) => edits,
        Err(error) => return Err(json!({"error":format!("Invalid edit batch: {error}")})),
    };
    if !(1..=32).contains(&edits.len()) {
        return Err(json!({"error":"A batch needs 1–32 operations."}));
    }
    let mut scope = BatchScope::new(context);
    let mut operations = Vec::with_capacity(edits.len());
    let count = edits.len();
    for (index, edit) in edits.into_iter().enumerate() {
        let operation = match edit {
            CanvasEdit::ConfigureObservedTraining { settings }
                if index + 1 == count && context["project_workflow"]["bound"] == true =>
            {
                settings.operation(
                    &context["project_workflow"],
                    &scope.nodes,
                    &scope.definitions,
                    evidence,
                )
            }
            CanvasEdit::ConfigureCsvTraining { settings }
                if index + 1 == count && context["project_workflow"]["bound"] != true =>
            {
                settings.operation(
                    &context["project_workflow"],
                    &scope.nodes,
                    &scope.definitions,
                    evidence,
                )
            }
            CanvasEdit::AddInput { .. } | CanvasEdit::AddOutput { .. }
                if !context["project_workflow"].is_object()
                    && context["task"]["stage"] != "design" =>
            {
                Err(
                    "New boundary ports require a modeling task or authorized project workflow."
                        .into(),
                )
            }
            edit => scope
                .operation(edit, &context["operators"])
                .map_err(str::to_owned),
        };
        match operation {
            Ok(operation) => operations.push(operation),
            Err(error) => return Err(json!({"error":error,"operation":index+1})),
        }
    }
    if context["topology"]["truncated"] == false
        && operations.last().is_some_and(|operation| {
            matches!(
                operation["action"].as_str(),
                Some("configure_csv_training" | "configure_observed_training")
            )
        })
    {
        let endpoint = |edge: &Value| {
            let target = &edge["to"];
            Some((
                target["node"].as_str()?.to_owned(),
                target["port"].as_str()?.to_owned(),
            ))
        };
        let mut connected: HashSet<_> = context["topology"]["edges"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(endpoint)
            .collect();
        for edit in &operations {
            match (edit["action"].as_str(), endpoint(edit)) {
                (Some("connect"), Some(port)) => {
                    connected.insert(port);
                }
                (Some("disconnect"), Some(port)) => {
                    connected.remove(&port);
                }
                _ => {}
            }
        }
        let mut missing = Vec::new();
        for (id, node) in &scope.nodes {
            for name in node["inputs"]
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(Value::as_str)
            {
                if !connected.contains(&(id.clone(), name.to_owned())) {
                    missing.push(format!("{id}.{name}"));
                }
            }
        }
        if !missing.is_empty() {
            missing.sort_unstable();
            return Err(json!({"status":"incomplete_project_graph",
                "error":"Connect every unbound input port before proposing a runnable project.",
                "unbound_input_ports":missing}));
        }
    }
    Ok(operations)
}

impl Canvas {
    fn runtime_context(&self, mut context: Value) -> Value {
        let Ok((host, _)) =
            self.execution_context(context["turn_token"].as_str().unwrap_or_default())
        else {
            return context;
        };
        let Ok(status) = execution::status(
            &host.directory,
            &host.task,
            Some(&host.ticket),
            Some(&host.graph),
            None,
        ) else {
            return context;
        };
        if status["status"] != "ready" {
            return context;
        }
        for job in status["jobs"].as_array().into_iter().flatten() {
            let catalog = &job["result"]["data"]["component_catalog"];
            if job["check"] != "component_catalog"
                || job["status"] != "complete"
                || job["result"]["status"] != "success"
                || catalog["status"] != "observed"
            {
                continue;
            }
            if catalog["kind"] == "losses" && context["project_workflow"].is_object() {
                let Some(item) = catalog["components"]
                    .as_array()
                    .and_then(|items| items.first())
                else {
                    continue;
                };
                let Some(reference) = item["reference"].as_str() else {
                    continue;
                };
                let consumed = match item["kind"].as_str() {
                    Some("function") => 2,
                    Some("class") => 0,
                    _ => continue,
                };
                if let Some(parameters) = catalog::parameter_tail(&item["signature"], consumed) {
                    let workflow = &mut context["project_workflow"];
                    if let Some(losses) = workflow["losses"].as_array_mut() {
                        if losses.len() < 48 && !losses.iter().any(|existing| existing == reference)
                        {
                            losses.push(json!(reference));
                            workflow["loss_signatures"][reference] = json!(parameters);
                        }
                    }
                }
                continue;
            }
            let destination = match catalog["kind"].as_str() {
                Some("operators") => &mut context["operators"],
                Some(kind @ ("optimizers" | "schedulers"))
                    if context["project_workflow"].is_object() =>
                {
                    &mut context["project_workflow"][kind]
                }
                _ => continue,
            };
            if destination.is_null() {
                *destination = json!([]);
            }
            let Some(entries) = destination.as_array_mut() else {
                continue;
            };
            for item in catalog["components"]
                .as_array()
                .into_iter()
                .flatten()
                .take(20)
            {
                let Some(reference) = item["reference"].as_str() else {
                    continue;
                };
                if entries.len() >= 100
                    || entries.iter().any(|entry| {
                        entry["reference"] == reference || entry["factory"] == reference
                    })
                {
                    continue;
                }
                if catalog["kind"] == "schedulers" && item["event"] != "update" {
                    continue;
                }
                if let Some(parameters) = catalog::editable_parameters(&item["signature"]) {
                    entries.push(json!({"id":reference,"reference":reference,"factory":reference,"parameters":parameters}));
                }
            }
        }
        context
    }

    fn staged_context(&self, token: &str) -> Result<(&Path, &Path, Value), Value> {
        let directory = self
            .evidence_directory
            .as_deref()
            .ok_or_else(|| json!({"status":"not_configured"}))?;
        let config = self
            .newera_config
            .as_deref()
            .ok_or_else(|| json!({"status":"not_configured"}))?;
        let context = self
            .inspected_context()
            .map_err(|error| json!({"error":error}))?;
        if token.is_empty()
            || context["turn_token"] != token
            || !context["task"]["id"].is_string()
            || context["task"]["retrieval"] == "off"
            || !context["project_evidence"].is_object()
        {
            return Err(json!({"status":"not_authorized_for_this_turn"}));
        }
        Ok((directory, config, context))
    }

    fn record_staged_result(&self, token: &str, id: &str, value: &Value) -> io::Result<()> {
        let mut book = self
            .evidence_jobs
            .lock()
            .map_err(|_| io::ErrorKind::Other)?;
        if book.turn != token {
            return Err(io::ErrorKind::InvalidInput.into());
        }
        book.observed.insert(id.into());
        if value["status"] == "found" {
            book.results
                .retain(|_, prior| prior["snapshot_id"] == value["snapshot_id"]);
            book.results.insert(id.into(), value.clone());
        } else if book.results.remove(id).is_none() {
            return Ok(());
        }
        let Some(mut combined) = book.results.values().next().cloned() else {
            return match fs::remove_file(newera::EVIDENCE) {
                Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(()),
                result => result,
            };
        };
        let mut publications = Map::new();
        let mut hits = Map::new();
        let mut relations = Vec::new();
        let mut experience_retests = Map::new();
        let mut summaries = Map::new();
        for (id, job) in &book.results {
            for publication in job["publications"].as_array().into_iter().flatten() {
                if let Some(id) = publication["id"].as_str() {
                    publications.insert(id.into(), publication.clone());
                }
            }
            for hit in job["evidence"].as_array().into_iter().flatten() {
                if let Some(id) = hit["id"].as_str() {
                    hits.insert(id.into(), hit.clone());
                }
            }
            relations.extend(job["relations"].as_array().into_iter().flatten().cloned());
            if job["experience_retest"]["status"] == "hypothesis"
                && let Some(key) = job["evidence"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .find_map(|hit| hit["decision"]["id"].as_str())
            {
                experience_retests.insert(key.into(), job["experience_retest"].clone());
            }
            summaries.insert(
                id.into(),
                json!({"coverage":job["coverage"],"first_evidence_ms":job["first_evidence_ms"]}),
            );
        }
        combined["publications"] = json!(publications.into_values().collect::<Vec<_>>());
        combined["evidence"] = json!(hits.into_values().collect::<Vec<_>>());
        combined["relations"] = json!(relations);
        combined["experience_retests"] = Value::Object(experience_retests);
        combined["decision_jobs"] = Value::Object(summaries);
        let bytes = serde_json::to_vec(&json!({"turn_token":token,"result":combined}))?;
        if bytes.len() as u64 > MAX_CONTEXT {
            return Err(io::ErrorKind::InvalidData.into());
        }
        let mut temp = tempfile::NamedTempFile::new_in(".")?;
        temp.write_all(&bytes)?;
        temp.persist(newera::EVIDENCE).map_err(|err| err.error)?;
        Ok(())
    }

    fn proposal_evidence(&self, token: &str) -> Result<Value, Value> {
        let result = read_evidence(token);
        if result["decision_jobs"].is_object()
            && let Some(config) = &self.newera_config
        {
            let verified = newera::revalidate(config, &result);
            if verified["status"] != "ready" {
                return Err(
                    json!({"status":verified["status"],"error":"The current evidence no longer verifies. Retrieve the affected decisions again."}),
                );
            }
        }
        Ok(result)
    }

    fn execution_context(&self, token: &str) -> Result<(&ExecutionHost, Value), Value> {
        let host = self
            .execution
            .as_ref()
            .ok_or_else(|| json!({"status":"approval_required"}))?;
        let context = self
            .inspected_context()
            .map_err(|error| json!({"error":error}))?;
        if token.is_empty()
            || context["turn_token"] != token
            || context["task"]["id"] != host.task
            || context["task"]["planning"] == true
        {
            return Err(json!({"status":"stale_authorization"}));
        }
        Ok((host, context))
    }

    fn lookup_evidence(
        &self,
        turn_token: &str,
        required: &str,
        retrieve: fn(&Path, &Value) -> Result<Value, newera::Failure>,
    ) -> Value {
        let Some(config) = &self.newera_config else {
            return json!({"status":"not_configured"});
        };
        let context = match self.inspected_context() {
            Ok(context) => context,
            Err(error) => return json!({"status":"inspect_current_failure","error":error}),
        };
        if turn_token.is_empty() || context["turn_token"] != turn_token {
            return json!({"status":"stale_turn"});
        }
        if context["task"]["retrieval"] == "off" {
            return json!({"status":"not_authorized_for_this_turn"});
        }
        if !context[required].is_object() && context[required] != true {
            return json!({"status":"not_authorized_for_this_turn"});
        }
        let mut receipt = match File::options()
            .write(true)
            .create_new(true)
            .open(newera::EVIDENCE)
        {
            Ok(receipt) => receipt,
            Err(error) if error.kind() == io::ErrorKind::AlreadyExists => {
                return json!({"status":"already_looked_up"});
            }
            Err(_) => return json!({"status":"unavailable"}),
        };
        let result =
            retrieve(config, &context).unwrap_or_else(|error| json!({"status":error.code()}));
        if serde_json::to_writer(
            &mut receipt,
            &json!({"turn_token":turn_token,"result":result}),
        )
        .is_err()
            || receipt.flush().is_err()
        {
            return json!({"status":"unavailable"});
        }
        result
    }

    fn unread_evidence(&self, token: &str) -> Option<Value> {
        if let Ok(book) = self.evidence_jobs.lock()
            && book.turn == token
        {
            let unread: Vec<_> = book
                .requests
                .values()
                .filter(|id| !book.observed.contains(*id))
                .collect();
            if !unread.is_empty() {
                return Some(json!({"status":"evidence_pending","jobs":unread,
                    "error":"Read these evidence jobs before proposing. Use read_decision_evidence with wait_seconds=20."}));
            }
        }
        None
    }

    fn submit_batch(
        &self,
        context: &Value,
        operations: &[Value],
        evidence: &Value,
        details: Option<&str>,
        checked: Option<(&str, &Value)>,
    ) -> Value {
        let decisions = match decisions::compile(details, operations, evidence, context) {
            Ok(decisions) => decisions,
            Err(error) => return json!({"error":error}),
        };
        if evidence["decision_jobs"].is_object()
            && let Some(config) = &self.newera_config
        {
            let references = decisions
                .as_array()
                .into_iter()
                .flatten()
                .flat_map(|decision| {
                    decision["evidence_refs"]
                        .as_array()
                        .into_iter()
                        .flatten()
                        .filter_map(|reference| reference["id"].as_str())
                })
                .chain(operations.iter().flat_map(|operation| {
                    operation["settings"]["citations"]
                        .as_array()
                        .into_iter()
                        .flatten()
                        .filter_map(|citation| citation["id"].as_str())
                }));
            let publication_ids: HashSet<_> = references
                .filter_map(|id| id.split_once(':').map(|(publication, _)| publication))
                .collect();
            if !publication_ids.is_empty() {
                let publications: Vec<_> = evidence["publications"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .filter(|publication| {
                        publication["id"]
                            .as_str()
                            .is_some_and(|id| publication_ids.contains(id))
                    })
                    .collect();
                if publications.len() != publication_ids.len() {
                    return json!({"status":"invalid_response","error":"A cited publication is missing."});
                }
                let checked = newera::revalidate(
                    config,
                    &json!({"snapshot_id":evidence["snapshot_id"],"publications":publications}),
                );
                if checked["status"] != "ready" {
                    return json!({"status":checked["status"],"publication":checked["publication"],
                        "error":"A cited publication no longer verifies. Retrieve the affected decision again."});
                }
            }
        }
        let mut change = json!({"action":"batch","operations":operations,"decisions":decisions});
        if let Some((job, check)) = checked {
            change["checked_job"] = json!(job);
            change["verified_check"] = check.clone();
        }
        match propose(context, change) {
            Ok(()) => json!({"status":"awaiting_editor_review"}),
            Err(_) => json!({"error":"A suggestion already exists or could not be delivered."}),
        }
    }

    fn inspected_context(&self) -> Result<Value, &'static str> {
        let context = read_context().map_err(|_| "The canvas context is unavailable.")?;
        if let Some(token) = context["turn_token"].as_str()
            && self
                .inspected_turn
                .lock()
                .ok()
                .as_deref()
                .and_then(|seen| seen.as_deref())
                != Some(token)
        {
            return Err("Inspect the current selection before proposing an edit for this turn.");
        }
        Ok(context)
    }
}

#[tool]
impl Canvas {
    /// Inspect the current canvas selection, port contracts, nearby connections, and available actions.
    pub fn inspect_selection(&self) -> Value {
        let Ok(mut context) = read_context() else {
            return json!({"error": "The canvas context is unavailable."});
        };
        if let Ok(mut seen) = self.inspected_turn.lock() {
            *seen = context["turn_token"].as_str().map(str::to_owned);
        }
        if let (Some(directory), Some(config), Some(token), Some(task), Some(job)) = (
            self.evidence_directory.as_deref(),
            self.newera_config.as_deref(),
            context["turn_token"].as_str(),
            context["task"]["id"].as_str(),
            context["decision_evidence"]["job"].as_str(),
        ) && let Ok(mut book) = self.evidence_jobs.lock()
            && book.turn != token
            && newera::jobs::authorized(directory, config, task, job)
        {
            *book = StagedQueries {
                turn: token.into(),
                ..Default::default()
            };
            book.requests.insert(
                context["decision_evidence"]["target"].to_string(),
                job.into(),
            );
        }
        if let Some(impact) = context["impact"].as_object_mut() {
            impact.remove("observed_factories");
        }
        if let Some(tools) = &self.project_tools {
            context["approved_project_tools"] = tools.describe();
        }
        context
    }

    /// Call a user-approved local MCP tool with its declared scalar arguments only.
    /// Inspect selection first and use one name from approved_project_tools.
    pub fn call_approved_project_tool(&self, turn_token: String, tool: String, arguments_json: String) -> Value {
        if !self.inspected_context().is_ok_and(|context| {
            !turn_token.is_empty() && context["turn_token"] == turn_token && context["task"]["id"].is_string()
        }) {
            return json!({"status":"tool_scope_required"});
        }
        self.project_tools.as_ref().map_or_else(|| json!({"status":"tool_not_approved"}),
            |tools| tools.call(&tool, &arguments_json))
    }

    /// Rank bounded checks that can distinguish competing hypotheses in an approved task.
    /// Supply a JSON object with hypotheses keyed by ID, checks (id, gate, differentiates, reserve_seconds),
    /// and optional completed check IDs. Use the experiment plan schema from propose_task_plan.
    /// Set measurement_job to a completed job in this grant when revising the plan.
    pub fn plan_task_experiment(&self, turn_token: String, sequence_json: String, measurement_job: Option<String>) -> Value {
        let (host, _) = match self.execution_context(&turn_token) { Ok(value)=>value, Err(error)=>return error };
        let Ok(mut request) = serde_json::from_str::<Value>(&sequence_json) else { return json!({"status":"invalid_experiment"}); };
        if !request.is_object() || sequence_json.len() > 16 * 1024 { return json!({"status":"invalid_experiment"}); }
        let Ok(status) = execution::status(&host.directory,&host.task,Some(&host.ticket),Some(&host.graph),None)
            else {return json!({"status":"approval_required"});};
        if status["status"] != "ready" || status["revoked"] == true { return json!({"status":"stale_authorization"}); }
        let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap_or_default().as_millis() as u64;
        request["remaining"] = json!({"checks":status["checks_remaining"],"seconds":status["expires_ms"].as_u64().unwrap_or_default().saturating_sub(now)/1000});
        request["measurement"] = Value::Null;
        if let Some(id) = measurement_job {
            let Some(job) = status["jobs"].as_array().into_iter().flatten().find(|job| job["job"]==id && job["status"]=="complete")
                else {return json!({"status":"experiment_receipt_required","job":id});};
            request["measurement"] = job["result"].clone();
        }
        let result = experiment::evaluate(&json!({"sequence":request}));
        if result["hypotheses"].is_object() { let _ = save_experiment(&turn_token,"study_sequence", &result); }
        result
    }

    /// Discover the editor's available stages and recent outcomes for this modeling task.
    /// Inspect the current selection first and use its turn token.
    pub fn inspect_task_tools(&self, turn_token: String) -> Value {
        match self.inspected_context() {
            Ok(context)
                if !turn_token.is_empty()
                    && context["turn_token"] == turn_token
                    && context["task"]["id"].is_string() =>
            {
                let mut available = task::tools(&context);
                available["operation_catalog"] = self.tools.describe();
                available
            }
            _ => json!({"error":"Inspect the active modeling task first."}),
        }
    }

    /// Read the approved workspace's available temporary checks and persistent results.
    /// Inspect the current editor selection first and pass its turn_token.
    pub fn read_task_checks(&self, turn_token: String, job_id: Option<String>) -> Value {
        let (host, _) = match self.execution_context(&turn_token) {
            Ok(value) => value,
            Err(error) => return error,
        };
        let mut value = execution::status(
            &host.directory,
            &host.task,
            Some(&host.ticket),
            Some(&host.graph),
            job_id.as_deref(),
        )
        .unwrap_or_else(|_| json!({"status":"unavailable"}));
        if value["status"] == "ready" {
            let mut available = json!({
                "runtime_profile":{"requires":"selected runtime; reports supported devices"},
                "plan":{"requires":"operations_json using the same schema as propose_batch"},
                "delivery_preview":{"requires":"valid graph; returns review summary"},
                "run_history":{"requires":"project run records"},
                "run_review":{"requires":"an ID from project run history"}
            });
            if value["has_declared_data"] == true {
                available["capture"] = json!({"requires":"declared data; saves a local batch"});
                available["forward"] = json!({"requires":"capture; operations_json is optional"});
                if value["invariance"].is_object() {
                    available["invariance"] =
                        json!({"requires":"capture and reviewed input-to-output invariance rule; candidate operations are optional"});
                }
                if value["has_objectives"] == true {
                    available["one_update"] =
                        json!({"requires":"capture and declared managed objectives"});
                    if value["heldout_split"].is_string() {
                        available["heldout"] =
                            json!({"requires":"capture and approved holdout split"});
                    }
                    if value["mechanism"].is_object() {
                        available["mechanism"] =
                            json!({"requires":"capture and approved mechanism scope"});
                    }
                }
            }
            if value["source_preview"] == true {
                available["source_layers"] = json!({"requires":"configured Python model"});
                available["source_capture"] = json!({"requires":"configured Python model and batch; captures its input separately from the canvas draft"});
                available["source_preview"] =
                    json!({"requires":"editable layer path and approved constructor fields"});
                if value["source_files"].as_array().is_some_and(|items| !items.is_empty()) {
                    available["source_repair_scope"] = json!({"requires":"explicitly approved source files and raw fixture"});
                }
                if value["source_edit_files"].as_array().is_some_and(|items| !items.is_empty()) {
                    available["source_repair"] = json!({"requires":"approved file, SHA-256, line and scalar change from source_repair_scope"});
                }
            }
            if value["rollout"].is_object() {
                available["reinforcement_rollout"] =
                    json!({"requires":"explicitly approved Gymnasium runtime, evaluation policy, environment and seed"});
            }
            if value["approved_imports"]
                .as_array()
                .is_some_and(|imports| !imports.is_empty())
            {
                available["component_catalog"] =
                    json!({"requires":"approved module name and catalog kind"});
            }
            value["available"] = available;
        }
        value
    }

    /// Queue a temporary check within the user's approved grant. Call read_task_checks first.
    /// The backend assigns a job ID when omitted. An explicit ID must be 32 lowercase hexadecimal characters.
    /// Use the returned job ID to read progress. Retrying the same check will reuse an active or completed job.
    /// wait_seconds can wait up to 20 seconds for completion, useful for checks expected to finish quickly.
    /// check may be capture, plan, forward, one_update, heldout, invariance, or delivery_preview.
    /// Optional operations_json uses the same graph-edit forms as propose_batch for an isolated candidate.
    /// runtime_profile reads the selected runtime's supported devices. mechanism records the previously approved
    /// components' activation, gradient and parameter updates on the captured batch; read the grant to see its scope.
    /// If source_preview is authorized, source_layers lists the saved Python model's editable layer paths.
    /// For comparable source previews, source_capture keeps the configured Python model's input.
    /// source_preview runs a forward-checked preview of [{"action":"set","path":"model.0","params":{"out_features":4}}].
    /// If available, source_repair_scope lists approved source and fixture identities. source_repair
    /// previews an array of {path,before_sha256,line,before,after} scalar edits in a separate directory
    /// using the same raw fixture. A dtype edit may intentionally change the adapted input digest.
    /// Use run_history for recent project runs and run_review with [{"run":"run-id-from-history"}] for one run.
    /// Read-only run review gives observed metrics and checkpoint availability.
    /// A repeated equivalent check may return its previous job ID. Poll the returned ID with read_task_checks.
    /// This tool cannot commit changes or start formal training.
    pub fn run_task_check(
        &self,
        turn_token: String,
        check: String,
        job_id: Option<String>,
        operations_json: Option<String>,
        wait_seconds: Option<u64>,
    ) -> Value {
        let (host, context) = match self.execution_context(&turn_token) {
            Ok(value) => value,
            Err(error) => return error,
        };
        let Ok(check) = serde_json::from_value::<execution::Check>(json!(check)) else {
            return json!({"status":"unknown_check","hint":"Read the current grant with read_task_checks to list supported checks."});
        };
        let operations = match operations_json {
            Some(raw) if check == execution::Check::ComponentCatalog => {
                match serde_json::from_str::<Value>(&raw) {
                    Ok(value) if raw.len() <= 1024 && value.is_array() => Some(value),
                    _ => return json!({"status":"invalid_catalog_query"}),
                }
            }
            Some(raw) if check == execution::Check::RunReview => {
                let parsed: Value = match serde_json::from_str(&raw) {
                    Ok(parsed) if raw.len() <= 256 => parsed,
                    _ => return json!({"status":"invalid_run"}),
                };
                if !parsed.as_array().is_some_and(|rows| {
                    rows.len() == 1
                        && rows[0].as_object().is_some_and(|row| row.len() == 1)
                        && rows[0]["run"].as_str().is_some_and(|id| {
                            id.starts_with("run-")
                                && id.len() < 96
                                && id
                                    .bytes()
                                    .all(|byte| byte.is_ascii_alphanumeric() || byte == b'-')
                        })
                }) {
                    return json!({"status":"invalid_run"});
                }
                Some(parsed)
            }
            Some(raw) if check == execution::Check::SourcePreview => {
                let source: Value = match serde_json::from_str::<Value>(&raw) {
                    Ok(value) if raw.len() <= 4096 => value,
                    _ => return json!({"status":"invalid_source_edit"}),
                };
                let valid = source.as_array().is_some_and(|changes| {
                    (1..=8).contains(&changes.len())
                        && changes.iter().all(|change| {
                            change.as_object().is_some_and(|fields| fields.len() == 3)
                                && change["action"] == "set"
                                && change["path"].as_str().is_some_and(|path| {
                                    path.starts_with("model.")
                                        && path.len() <= 160
                                        && path.bytes().all(|byte| {
                                            byte.is_ascii_alphanumeric() || b"._".contains(&byte)
                                        })
                                })
                                && change["params"].as_object().is_some_and(|fields| {
                                    (1..=8).contains(&fields.len())
                                        && fields.iter().all(|(field, val)| {
                                            field.len() <= 80
                                                && valid_id(field)
                                                && (val.is_boolean() || val.is_number())
                                        })
                                })
                        })
                });
                if !valid {
                    return json!({"status":"invalid_source_edit",
                        "hint":"Use bounded set changes on existing model paths. Only numeric or boolean constructor fields are supported."});
                }
                Some(source)
            }
            Some(raw) if check == execution::Check::SourceRepair => {
                match serde_json::from_str::<Value>(&raw) {
                    Ok(value) if raw.len() <= 8192 && value.is_array() => Some(value),
                    _ => return json!({"status":"invalid_source_edit"}),
                }
            }
            Some(raw) => {
                match compile_operations(&self.runtime_context(context), &raw, &Value::Null) {
                    Ok(operations)
                        if operations.iter().all(|op| {
                            op["action"] != "configure_csv_training"
                        }) =>
                    {
                        Some(json!(operations))
                    }
                    Ok(_) => return json!({"status":"approve_training_settings_in_canvas"}),
                    Err(error) => return error,
                }
            }
            None => None,
        };
        let job_id = match job_id.map(Ok).unwrap_or_else(execution::random_id) {
            Ok(id) => id,
            Err(_) => return json!({"status":"unavailable"}),
        };
        let started = execution::start(
            &host.directory,
            &host.task,
            &host.ticket,
            &host.graph,
            check,
            &job_id,
            operations,
        )
        .unwrap_or_else(|error| match error.kind() {
            io::ErrorKind::InvalidInput => {
                json!({"status":"invalid_check_request","hint":"Omit job_id or supply exactly 32 lowercase hexadecimal characters."})
            }
            _ => json!({"status":"unavailable"}),
        });
        let until = std::time::Instant::now()
            + std::time::Duration::from_secs(wait_seconds.unwrap_or_default().min(20));
        let Some(id) = started["job"].as_str() else {
            return started;
        };
        let mut latest = started.clone();
        while matches!(latest["status"].as_str(), Some("queued" | "running"))
            && std::time::Instant::now() < until
        {
            let pause = until.saturating_duration_since(std::time::Instant::now());
            std::thread::sleep(pause.min(std::time::Duration::from_millis(250)));
            let Ok(status) = execution::status(
                &host.directory,
                &host.task,
                Some(&host.ticket),
                Some(&host.graph),
                Some(id),
            ) else {
                break;
            };
            latest = status;
        }
        latest
    }

    /// Discover constructor signatures from an approved module in the selected Python environment.
    /// Use read_task_checks to see approved_imports. Kind is operator, loss, optimizer or scheduler.
    /// A loss requires its exact symbol. For other kinds the symbol is optional.
    /// Use the returned job ID to read progress and verify the candidate against real data.
    pub fn lookup_runtime_components(
        &self,
        turn_token: String,
        module: String,
        kind: String,
        symbol: Option<String>,
        wait_seconds: Option<u64>,
    ) -> Value {
        self.run_task_check(
            turn_token,
            "component_catalog".into(),
            None,
            Some(json!([{"module":module,"kind":kind,"symbol":symbol}]).to_string()),
            wait_seconds,
        )
    }

    /// Capture the project's declared batch and verify a draft graph against it.
    /// Pass mode forward, one_update, heldout, or mechanism. The capture and verification
    /// consume the same approved budget as individual checks and retain separate job IDs.
    /// If the capture is still running, repeat the same request or read its job ID.
    pub fn verify_task_candidate(
        &self,
        turn_token: String,
        mode: String,
        operations_json: Option<String>,
        wait_seconds: Option<u64>,
    ) -> Value {
        if !matches!(
            mode.as_str(),
            "forward" | "one_update" | "heldout" | "mechanism"
        ) {
            return json!({"status":"invalid_verification_mode"});
        }
        let until = std::time::Instant::now()
            + std::time::Duration::from_secs(wait_seconds.unwrap_or_default().min(20));
        let capture = self.run_task_check(
            turn_token.clone(),
            "capture".into(),
            None,
            None,
            wait_seconds,
        );
        if capture["result"]["status"] != "success"
            && capture["result"]["data"]["batch_snapshot"]["status"] != "captured"
        {
            return json!({"status":capture["status"],"phase":"capture","capture":capture});
        }
        let verification = self.run_task_check(
            turn_token,
            mode,
            None,
            operations_json,
            Some(
                until
                    .saturating_duration_since(std::time::Instant::now())
                    .as_secs(),
            ),
        );
        json!({"status":verification["status"],"phase":"verification",
            "capture":capture,"verification":verification})
    }

    /// Submit a short plan for the current modeling task. Call inspect_task_tools first.
    /// steps_json is an ordered array of objects with a supported stage and a short label.
    /// Planning does not run work. Each stage stays under editor and user control.
    pub fn propose_task_plan(&self, turn_token: String, steps_json: String) -> Value {
        let Ok(context) = self.inspected_context() else {
            return json!({"error":"Inspect the active modeling task first."});
        };
        if turn_token.is_empty()
            || context["turn_token"] != turn_token
            || !context["task"]["id"].is_string()
            || context["task"]["planning"] != true
            || steps_json.len() > 4096
        {
            return json!({"error":"The editor must request a task plan for this turn."});
        }
        let change = match task::plan(&context, &steps_json) {
            Ok(change) => change,
            Err(error) => return json!({"error":error}),
        };
        match propose(&context, change) {
            Ok(()) => json!({"status":"awaiting_editor_review"}),
            Err(_) => json!({"error":"The turn already has a proposal."}),
        }
    }

    /// Put a completed and forward-checked source_preview job into the editor's review queue.
    /// Only the editor can accept the source patch. Use the job ID returned by run_task_check.
    /// Optional decisions_json cites verified evidence for exact fields of the stored source operations.
    pub fn propose_source_review(
        &self,
        turn_token: String,
        job_id: String,
        decisions_json: Option<String>,
    ) -> Value {
        let (host, context) = match self.execution_context(&turn_token) {
            Ok(value) => value,
            Err(error) => return error,
        };
        if let Some(pending) = self.unread_evidence(&turn_token) {
            return pending;
        }
        let completed = execution::status(
            &host.directory,
            &host.task,
            Some(&host.ticket),
            Some(&host.graph),
            Some(&job_id),
        );
        let Ok(report) = completed else {
            return json!({"status":"unavailable"});
        };
        let proof = &report["result"]["data"]["source_preview"];
        if report["status"] != "complete"
            || !matches!(report["check"].as_str(),Some("source_preview" | "source_repair"))
            || report["result"]["status"] != "success"
            || proof["committed"] != false
            || proof["forward"] != "passed"
        {
            return json!({"status":"source_preview_required"});
        }
        let evidence = match self.proposal_evidence(&turn_token) {
            Ok(evidence) => evidence,
            Err(error) => return error,
        };
        if evidence["decision_jobs"].is_object() && decisions_json.is_none() {
            return json!({"status":"citation_review_required","hint":"Describe the verified edits and their evidence with decisions_json."});
        }
        let Ok(Some(operations)) = execution::source_operations(
            &host.directory,
            &host.task,
            &host.ticket,
            &host.graph,
            &job_id,
        ) else {
            return json!({"status":"source_preview_required"});
        };
        let decisions = match decisions::compile(
            decisions_json.as_deref(),
            operations.as_array().map_or(&[], Vec::as_slice),
            &evidence,
            &context,
        ) {
            Ok(decisions) => decisions,
            Err(error) => return json!({"status":"invalid_source_decision","error":error}),
        };
        let verified_input = if report["check"] == "source_repair" {
            proof["input_status"] == "fixture_replayed"
                && report["result"]["data"]["repair_fixture_sha256"].is_string()
        } else {
            proof["input_status"] == "replayed"
        };
        if decisions.as_array().into_iter().flatten().any(|decision| {
            decision["state"] == "conflicted"
                || decision["check"] != "same_batch"
                || !verified_input
        }) {
            return json!({"status":"source_decision_verification_required",
                "hint":"Resolve conflicting evidence and verify these source decisions on the captured source input."});
        }
        match propose(
            &context,
            json!({"action":"source_review","source_job":job_id,"plan":proof["plan"],"decisions":decisions}),
        ) {
            Ok(()) => json!({"status":"awaiting_editor_review"}),
            Err(_) => json!({"status":"proposal_unavailable"}),
        }
    }

    /// Ask the engineer to review a formal next action for a completed run_review check.
    /// action is resume, evaluate, or export. Supply the job ID, and explain the action using its observations.
    /// This proposal opens the existing confirmation flow and has no effect on the run itself.
    pub fn propose_run_action(
        &self,
        turn_token: String,
        job_id: String,
        action: String,
        reason: String,
    ) -> Value {
        let (host, context) = match self.execution_context(&turn_token) {
            Ok(value) => value,
            Err(error) => return error,
        };
        if !matches!(action.as_str(), "resume" | "evaluate" | "export")
            || reason.trim().is_empty()
            || reason.len() > 320
            || reason.chars().any(char::is_control)
        {
            return json!({"status":"invalid_run_action","hint":"Choose resume, evaluate, or export and give a brief measured reason."});
        }
        let Ok(receipt) = execution::status(
            &host.directory,
            &host.task,
            Some(&host.ticket),
            Some(&host.graph),
            Some(&job_id),
        ) else {
            return json!({"status":"unavailable"});
        };
        let run = &receipt["result"]["data"]["run"];
        if receipt["status"] != "complete"
            || receipt["check"] != "run_review"
            || receipt["result"]["status"] != "success"
            || !run["id"].is_string()
            || run["checkpoint_available"] != true
            || !matches!(
                run["status"].as_str(),
                Some("completed" | "interrupted" | "failed")
            )
            || (action != "resume"
                && matches!(
                    run["operation"].as_str(),
                    Some("generic_loop_train" | "generic_loop_trial")
                ))
        {
            return json!({"status":"run_review_required","hint":"Read a supported terminal run with a valid checkpoint before suggesting a formal action."});
        }
        match propose(
            &context,
            json!({"action":"run_action","run_action":action,
            "run":run["id"],"run_job":job_id,"reason":reason,"observed":{
                "status":run["status"],"completed_steps":run["completed_steps"],"mean_loss":run["mean_loss"]}}),
        ) {
            Ok(()) => json!({"status":"awaiting_editor_review"}),
            Err(_) => json!({"status":"proposal_unavailable"}),
        }
    }

    /// Compare held-out jobs under the current grant. This reads completed jobs and starts no work.
    /// study_json contains comparison {mode,metric,direction,minimum_gain,protected} and pairs.
    /// mode is drop_in or equal_tuning_budget; direction is higher or lower. protected maps metrics
    /// to maximum allowed absolute changes. Each pair has pair, group, baseline and candidate job IDs.
    /// Equal tuning also requires baseline_tuning and candidate_tuning arrays of actual job IDs, including
    /// the selected result in each arm. Attempts with missing measurements remain inconclusive.
    pub fn compare_task_recipes(&self, turn_token: String, study_json: String) -> Value {
        let (host, _) = match self.execution_context(&turn_token) {
            Ok(value) => value,
            Err(error) => return error,
        };
        let request = match serde_json::from_str::<Value>(&study_json) {
            Ok(value) if study_json.len() <= 8192 => value,
            _ => return json!({"status":"invalid_recipe_comparison"}),
        };
        let compared = execution::recipe_comparison(
            &host.directory,
            &host.task,
            &host.ticket,
            &host.graph,
            &request,
        )
        .unwrap_or_else(|_| json!({"status":"invalid_recipe_comparison"}));
        if let Some(mode) = request["comparison"]["mode"].as_str()
            && compared["pairs"].is_array()
        {
            let _ = save_experiment(&turn_token, mode, &compared);
        }
        compared
    }

    /// Evaluate a CS312-style prediction and its falsifier against measured temporary checks.
    /// Pass a completed mechanism, one_update or heldout job. A distinct transfer_job verifies
    /// the same criteria at the held-out condition. Read its actual receipt before using the result.
    pub fn evaluate_task_experiment(
        &self,
        turn_token: String,
        job_id: String,
        plan_json: String,
        transfer_job: Option<String>,
    ) -> Value {
        let (host, _) = match self.execution_context(&turn_token) {
            Ok(value) => value,
            Err(error) => return error,
        };
        let Ok(plan) = serde_json::from_str::<Value>(&plan_json) else {
            return json!({"status":"invalid_plan"});
        };
        if plan_json.len() > 4096 || transfer_job.as_ref() == Some(&job_id) {
            return json!({"status":"invalid_experiment_request"});
        }
        let measured = |id: &str| {
            let status = execution::status(
                &host.directory,
                &host.task,
                Some(&host.ticket),
                Some(&host.graph),
                Some(id),
            )
            .ok()?;
            (status["status"] == "complete"
                && matches!(
                    status["check"].as_str(),
                    Some("mechanism" | "one_update" | "heldout")
                ))
            .then(|| status["result"].clone())
        };
        let Some(report) = measured(&job_id) else {
            return json!({"status":"experiment_receipt_required","job":job_id});
        };
        let transfer = transfer_job.as_deref().and_then(measured);
        if transfer_job.is_some() && transfer.is_none() {
            return json!({"status":"experiment_receipt_required","job":transfer_job});
        }
        let mut result = experiment::evaluate(&json!({"plan":plan,"report":report,
            "transfer_report":transfer}));
        result["measurement_jobs"] = json!({"local":job_id,"transfer":transfer_job});
        if result["predictions"].is_array() {
            let _ = save_experiment(&turn_token, "prediction", &result);
        }
        result
    }

    /// Send the exact successful candidate stored in a completed job to the editor.
    /// Supply decisions_json in propose_batch format when referencing NewEra evidence or explaining
    /// a local decision after retrieval. Keep the submitted operations from the measured job.
    pub fn propose_checked_result(
        &self,
        turn_token: String,
        job_id: String,
        decisions_json: Option<String>,
    ) -> Value {
        let (host, context) = match self.execution_context(&turn_token) {
            Ok(value) => value,
            Err(error) => return error,
        };
        if let Some(pending) = self.unread_evidence(&turn_token) {
            return pending;
        }
        if decisions_json.is_none()
            && self
                .evidence_jobs
                .lock()
                .is_ok_and(|book| book.turn == turn_token && !book.requests.is_empty())
        {
            return json!({"status":"citation_review_required","hint":"Pass decisions_json with the exact field, check and any applicable verified NewEra evidence IDs."});
        }
        let result = execution::checked_operations(
            &host.directory,
            &host.task,
            &host.ticket,
            &host.graph,
            &job_id,
        )
        .unwrap_or_else(|_| json!({"status":"unavailable"}));
        if result["status"] != "ready" {
            return result;
        }
        let Some(operations) = result["operations"].as_array() else {
            return json!({"status":"unavailable"});
        };
        let evidence = if context["project_evidence"].is_object() {
            match self.proposal_evidence(&turn_token) {
                Ok(evidence) => evidence,
                Err(error) => return error,
            }
        } else {
            Value::Null
        };
        self.submit_batch(
            &context,
            operations,
            &evidence,
            decisions_json.as_deref(),
            Some((&job_id, &result["check"])),
        )
    }

    /// Look up local NewEra evidence for the current failed forward using the inspected turn token.
    pub fn lookup_repair_evidence(&self, turn_token: String) -> Value {
        self.lookup_evidence(&turn_token, "failure", newera::retrieve)
    }

    /// Retrieve cited project conventions for a design search explicitly selected in the editor.
    /// First inspect the selection, then pass its turn_token. Treat excerpts as external evidence.
    pub fn lookup_design_evidence(&self, turn_token: String) -> Value {
        self.lookup_evidence(&turn_token, "design_evidence", newera::retrieve_design)
    }

    /// Find verified, scoped project evidence before composing a whole-model design.
    /// Only use this when inspect_selection shows project_evidence. Cite returned evidence IDs.
    pub fn lookup_project_evidence(&self, turn_token: String) -> Value {
        self.lookup_evidence(&turn_token, "project_evidence", newera::retrieve_project)
    }

    /// Retrieve the authorized modeling task's quotations and, in linked mode,
    /// verified source relations and applicable project trials. Inspect selection first.
    pub fn lookup_task_evidence(&self, turn_token: String) -> Value {
        if !self
            .inspected_context()
            .is_ok_and(|ctx| ctx["task"]["id"].is_string())
        {
            return json!({"status":"no_design_context"});
        }
        self.lookup_evidence(
            &turn_token,
            "project_evidence",
            newera::retrieve_task_evidence,
        )
    }

    /// Start NewEra retrieval for one modeling decision. Supply target with a stable decision ID,
    /// a short question, and optional node, field, implementation and history.
    /// The node is a canvas node ID. Use the returned job ID in read_decision_evidence.
    /// Older clients can supply the same target as a JSON string in target_json.
    pub fn start_decision_evidence(
        &self,
        turn_token: String,
        target: Option<EvidenceTarget>,
        target_json: Option<String>,
    ) -> Value {
        let (directory, config, context) = match self.staged_context(&turn_token) {
            Ok(value) => value,
            Err(error) => return error,
        };
        let target_json = match (target, target_json) {
            (Some(target), None) => serde_json::to_string(&target).ok(),
            (None, target_json) => target_json,
            _ => None,
        };
        let Some(target_json) = target_json else {
            return json!({"status":"invalid_evidence_target","hint":"Provide one target with decision and question."});
        };
        let Ok(mut book) = self.evidence_jobs.lock() else {
            return json!({"status":"unavailable"});
        };
        if book.turn != turn_token {
            *book = StagedQueries {
                turn: turn_token.clone(),
                ..Default::default()
            };
        }
        if let Some(id) = book.requests.get(&target_json) {
            return json!({"status":"accepted","job":id});
        }
        if book.requests.len() >= 4 {
            return json!({"status":"evidence_budget_exhausted"});
        }
        match newera::jobs::begin(directory, config, &context, &target_json) {
            Ok(id) => {
                book.requests.insert(target_json, id.clone());
                json!({"status":"accepted","job":id})
            }
            Err(newera::Failure::NoDesignContext) => json!({"status":"invalid_evidence_target",
                "hint":"Use decision and question, with optional node, field, implementation and history. Use a canvas node ID and keep the question under 420 bytes."}),
            Err(error) => json!({"status":error.code()}),
        }
    }

    /// Poll the current turn's NewEra decision. Verified quotes may arrive before implementation and experiments.
    /// Set wait_seconds (up to 20) to wait for an initial result or a change since the last read.
    pub fn read_decision_evidence(
        &self,
        turn_token: String,
        job_id: String,
        wait_seconds: Option<u64>,
    ) -> Value {
        let (directory, config, _) = match self.staged_context(&turn_token) {
            Ok(value) => value,
            Err(error) => return error,
        };
        let Ok(book) = self.evidence_jobs.lock() else {
            return json!({"status":"unavailable"});
        };
        if book.turn != turn_token || !book.requests.values().any(|id| id == &job_id) {
            return json!({"status":"not_authorized_for_this_turn"});
        }
        let wait = wait_seconds.unwrap_or(0).min(20);
        let since = (wait > 0)
            .then(|| book.last_result_ms.get(&job_id).copied())
            .flatten();
        drop(book);
        let until = std::time::Instant::now()
            + std::time::Duration::from_secs(wait);
        let poll = loop {
            let value = newera::jobs::poll_since(directory, config, &job_id, since);
            if std::time::Instant::now() >= until
                || !value.as_ref().is_ok_and(|item| {
                    item["unchanged"] == true
                        || (item["result"].is_null()
                            && matches!(item["status"].as_str(), Some("queued" | "running")))
                })
            {
                break value;
            }
            std::thread::sleep(std::time::Duration::from_millis(400));
        };
        match poll {
            Ok(value) => {
                let waiting = value["unchanged"] == true
                    || (value["result"].is_null()
                        && matches!(value["status"].as_str(), Some("running" | "queued")));
                if !waiting
                    && self
                        .record_staged_result(&turn_token, &job_id, &value["result"])
                        .is_err()
                {
                    return json!({"status":"evidence_receipt_limit","job":job_id});
                }
                if let Some(ms) = value["updated_ms"].as_u64()
                    && !value["result"].is_null()
                    && let Ok(mut book) = self.evidence_jobs.lock()
                    && book.turn == turn_token
                {
                    book.last_result_ms.insert(job_id, ms);
                }
                value
            }
            Err(error) => {
                let _ = self.record_staged_result(&turn_token, &job_id, &Value::Null);
                json!({"status":error.code(),"job":job_id})
            }
        }
    }

    /// Retry a transient failure or an unavailable implementation or history branch of a previously authorized decision.
    /// Reuses verified project quotations and the same provider query. The turn may retry once.
    pub fn retry_decision_evidence(&self, turn_token: String, job_id: String) -> Value {
        let (directory, config, _) = match self.staged_context(&turn_token) {
            Ok(value) => value,
            Err(error) => return error,
        };
        let Ok(mut book) = self.evidence_jobs.lock() else {
            return json!({"status":"unavailable"});
        };
        if book.turn != turn_token
            || !book.requests.values().any(|id| id == &job_id)
            || !book.retries.insert(job_id.clone())
        {
            return json!({"status":"not_authorized_for_this_turn"});
        }
        newera::jobs::retry(directory, config, &job_id)
            .unwrap_or_else(|error| json!({"status":error.code()}))
    }

    /// Retrieve verified trials or editable subgraphs for the authorized graph context.
    /// Use only when inspect_selection shows project_experience and quote only returned IDs.
    pub fn lookup_project_experience(&self, turn_token: String) -> Value {
        self.lookup_evidence(
            &turn_token,
            "project_experience",
            newera::retrieve_experience,
        )
    }

    /// Submit up to eight project contract proposals for explicit editor approval.
    /// Call lookup_project_evidence first. rules_json is an array of objects with id, mode
    /// (required or advisory), evidence_id (one of the returned exact quotes), and rule.
    /// Rule shapes: shared_definition(nodes); axis_size(port,axis,size);
    /// equal_axis(left,left_axis,right,right_axis); target_dtype(output,target,dtype);
    /// supervision(port,rule_kind,rule_mode); masked_padding(padding,outputs,fill,atol).
    /// For masked_padding give input node names mapped to Boolean-mask input node names,
    /// protected output node names, the replacement fill and absolute tolerance.
    /// Port objects have node, port and direction.
    /// Use axis 0 for the batch axis. Supervision only references manually marked output ports.
    pub fn propose_contracts(&self, turn_token: String, rules_json: String) -> Value {
        let Ok(context) = self.inspected_context() else {
            return json!({"error":"Inspect the active contract scope before proposing."});
        };
        if turn_token.is_empty()
            || context["turn_token"] != turn_token
            || context["contract_task"] != true
            || rules_json.len() > 8 * 1024
        {
            return json!({"error":"Start contract review in the editor first."});
        }
        let Ok(proposals) = serde_json::from_str::<Vec<ContractProposal>>(&rules_json) else {
            return json!({"error":"Expected ordered contract proposals."});
        };
        if !(1..=8).contains(&proposals.len()) {
            return json!({"error":"Choose one to eight rules."});
        }
        let evidence = match self.proposal_evidence(&turn_token) {
            Ok(value) => value,
            Err(error) => return error,
        };
        let scope = BatchScope::new(&context);
        let mut contracts = Vec::new();
        let mut ids = std::collections::HashSet::new();
        for candidate in proposals {
            if !ids.insert(candidate.id.clone()) {
                return json!({"error":"Each proposed rule needs a distinct ID."});
            }
            let Some(hit) = evidence["evidence"]
                .as_array()
                .into_iter()
                .flatten()
                .find(|hit| hit["id"] == candidate.evidence_id)
            else {
                return json!({"error":"Each rule must cite an exact quote retrieved in this turn."});
            };
            let Some((publication_id, _)) = candidate.evidence_id.split_once(':') else {
                return json!({"error":"The citation is missing its publication."});
            };
            let Some(publication) = evidence["publications"]
                .as_array()
                .into_iter()
                .flatten()
                .find(|item| item["id"] == publication_id)
            else {
                return json!({"error":"The citation publication is missing from the current lookup."});
            };
            let check_port = |port: &Value| {
                let Some(node) = port["node"].as_str().and_then(|node| scope.nodes.get(node))
                else {
                    return false;
                };
                let field = match port["direction"].as_str() {
                    Some("input") => "inputs",
                    Some("output") => "outputs",
                    _ => return false,
                };
                node[field]
                    .as_array()
                    .is_some_and(|ports| ports.contains(&port["port"]))
            };
            let visible = match candidate.rule["kind"].as_str() {
                Some("shared_definition") => {
                    candidate.rule["nodes"].as_array().is_some_and(|calls| {
                        calls.iter().all(|call| {
                            call.as_str().is_some_and(|id| scope.nodes.contains_key(id))
                        })
                    })
                }
                Some("axis_size") => check_port(&candidate.rule["port"]),
                Some("supervision") => {
                    check_port(&candidate.rule["port"])
                        && candidate.rule["port"]["node"].as_str().is_some_and(|node| {
                            context["contract_markings"][node]
                                .as_array()
                                .is_some_and(|ports| {
                                    ports.contains(&candidate.rule["port"]["port"])
                                })
                        })
                }
                Some("equal_axis") => {
                    check_port(&candidate.rule["left"]) && check_port(&candidate.rule["right"])
                }
                Some("target_dtype") => {
                    context["contract_targets"]
                        .as_array()
                        .is_some_and(|targets| {
                            targets.iter().any(|target| {
                                target["output"] == candidate.rule["output"]
                                    && target["target"] == candidate.rule["target"]
                            })
                        })
                }
                Some("masked_padding") => {
                    let is_kind = |name: &str, kind: &str| scope.nodes.get(name).is_some_and(|node| node["kind"] == kind);
                    candidate.rule["padding"].as_object().is_some_and(|rows| rows.iter().all(|(input, mask)| {
                        is_kind(input, "input") && mask.as_str().is_some_and(|mask| is_kind(mask, "input"))
                    })) && candidate.rule["outputs"].as_array().is_some_and(|rows| rows.iter().all(|output| {
                        output.as_str().is_some_and(|output| is_kind(output, "output"))
                    }))
                }
                _ => false,
            };
            let mut declaration = json!({"id":candidate.id,"mode":candidate.mode,"rule":candidate.rule,"evidence":{
                "snapshot_id":evidence["snapshot_id"],"record_id":hit["record_id"],
                "source_revision":hit["source_revision"],"span_sha256":hit["span_sha256"],
                "publication_id":publication_id,"request_id":publication["request_id"],
            }});
            if candidate.rule["kind"] == "masked_padding" {
                let Some(citation) = newera::subscriptions::Citation::from_hit(&evidence["snapshot_id"], hit) else {
                    return json!({"error":"Choose an exact, current project requirement as the source for this behavior check."});
                };
                declaration["evidence"]["citation"] = json!(citation);
            }
            if !visible || !crate::app::validate_canvas_contract(declaration.clone()) {
                return json!({"error":"Use a supported rule on nodes, ports and objectives in the editor's current scope."});
            }
            contracts.push(json!({"declaration":declaration,"evidence_id":candidate.evidence_id}));
        }
        match propose(
            &context,
            json!({"action":"contracts","proposals":contracts}),
        ) {
            Ok(()) => json!({"status":"awaiting_editor_review"}),
            Err(_) => json!({"error":"The turn already has a proposal."}),
        }
    }

    /// Offer two local topology alternatives when inspect_selection shows compare=true.
    /// alternatives_json is an array of two objects, each with label and operations.
    /// When impact is available, include checks with the impacted contract IDs and
    /// evidence_ids containing any citations returned by lookup_project_evidence.
    /// Optional objectives use {key, direction, minimum_delta}. Increase/decrease require improvement; preserve limits absolute change.
    /// Operations use propose_batch's topology grammar. Both start from the same inspected graph.
    pub fn propose_alternatives(&self, turn_token: String, alternatives_json: String) -> Value {
        let Ok(context) = self.inspected_context() else {
            return json!({"error":"Inspect the selected branch before proposing alternatives."});
        };
        if turn_token.is_empty()
            || context["turn_token"] != turn_token
            || context["compare"] != true
            || alternatives_json.len() > 32 * 1024
        {
            return json!({"error":"Select Compare alternatives for the current branch first."});
        }
        let Ok(alternatives) = serde_json::from_str::<[Alternative; 2]>(&alternatives_json) else {
            return json!({"error":"Expected two labeled alternatives."});
        };
        let evidence = match self.proposal_evidence(&turn_token) {
            Ok(value) => value,
            Err(error) => return error,
        };
        let contract_ids: std::collections::HashSet<_> = context["impact"]["contracts"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|rule| rule["id"].as_str())
            .collect();
        let metrics: std::collections::HashSet<_> = context["impact"]["outputs"]
            .as_array()
            .into_iter()
            .flatten()
            .flat_map(|output| {
                output["metrics"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .filter_map(|metric| {
                        Some(format!(
                            "{}/{}",
                            output["node"].as_str()?,
                            metric["kind"].as_str()?
                        ))
                    })
            })
            .collect();
        let compile = |candidate: Alternative| {
            if candidate.label.trim().is_empty()
                || candidate.label.len() > 100
                || candidate.label.chars().any(char::is_control)
                || !(1..=32).contains(&candidate.operations.len())
            {
                return Err("Use a short label and 1–32 graph operations per alternative.");
            }
            if candidate.checks.len() > 32
                || candidate
                    .checks
                    .iter()
                    .any(|id| !contract_ids.contains(id.as_str()))
                || candidate.evidence_ids.len() > 12
                || candidate.evidence_ids.iter().any(|id| {
                    !evidence["evidence"]
                        .as_array()
                        .into_iter()
                        .flatten()
                        .any(|item| item["id"] == *id)
                })
            {
                return Err("Use current impact contract IDs and returned project evidence IDs.");
            }
            if candidate.objectives.len() > 8
                || candidate.objectives.iter().any(|item| {
                    !metrics.contains(&item.key)
                        || !item.minimum_delta.is_finite()
                        || item.minimum_delta < 0.0
                })
            {
                return Err(
                    "Use current metric keys and finite nonnegative improvement thresholds.",
                );
            }
            let mut scope = BatchScope::new(&context);
            let operations = candidate
                .operations
                .into_iter()
                .map(|edit| match edit {
                    CanvasEdit::AddInput { .. } | CanvasEdit::AddOutput { .. } => {
                        Err("Alternatives must retain the same model inputs and outputs.")
                    }
                    edit => scope.operation(edit, &context["operators"]),
                })
                .collect::<Result<Vec<_>, _>>()?;
            Ok(json!({"label":candidate.label,"operations":operations,
                "checks":candidate.checks,"evidence_ids":candidate.evidence_ids,"objectives":candidate.objectives}))
        };
        let [first, second] = alternatives;
        let alternatives = match (compile(first), compile(second)) {
            (Ok(first), Ok(second))
                if first["label"] != second["label"]
                    && first["operations"] != second["operations"] =>
            {
                [first, second]
            }
            (Err(error), _) | (_, Err(error)) => return json!({"error":error}),
            _ => {
                return json!({"error":"Provide separate labels and distinctly different graph edits."});
            }
        };
        match propose(
            &context,
            json!({"action":"compare","alternatives":alternatives}),
        ) {
            Ok(()) => json!({"status":"awaiting_editor_review"}),
            Err(_) => json!({"error":"A suggestion already exists or could not be delivered."}),
        }
    }

    /// Submit one ordered canvas edit batch. First inspect_selection to get the current turn_token and topology.
    /// operations_json is a JSON-encoded array. The action forms use the following fields:
    /// set_parameter(definition,name,value); add_definition(id,operator,params); add_call(id,definition);
    /// set_training_parameter(group,name,value) for numeric or boolean optimizer or scheduler fields
    /// already declared in the current canvas. It does not change the training or data budget.
    /// add_merge(id,kind,inputs,axis) with kind add or concat; use_definition(node,definition);
    /// connect(from,to) or disconnect(from,to), where each endpoint is {node,port};
    /// remove_node(node); remove_definition(definition). Definitions and nodes introduced earlier in the batch are available.
    /// Use IDs from the current topology. Disconnect edges explicitly before deleting a node. Group all related repairs in one batch.
    /// When inspect_selection provides project_workflow, finish the batch with configure_csv_training(settings).
    /// Whole-project proposals can create ports with add_input(id,width or shape, optional dtype) and add_output(id, optional name), each using port "value".
    /// Shape uses null for dynamic axes. Calls can declare named inputs and outputs with positional, keyword, or list call_style.
    /// Settings include inputs (node ID to CSV field list), targets (output, target, columns, loss),
    /// optimizer (factory and params), and optional supervision (output, port, mode for finite checks).
    /// Targets may include observed loss_params and target_dtype (float32 or int64).
    /// Optional citations link subjects (node ID, definition:ID, data or training) to returned evidence IDs.
    /// Set relation to supports, conflicts or uncertain. This is your interpretation of the quote.
    /// Only use the observed CSV columns, graph losses, optimizer signature and manually marked ports.
    /// decisions_json can bind a task's choices to exact proposed fields. Each object has
    /// operation (1-based), field ("operation", an exact parameter, or e.g. optimizer.lr
    /// in configure_csv_training), reason, check (graph_plan/same_batch/one_update/heldout),
    /// evidence_ids and conflicting_ids from the authorized lookup.
    /// With implementation evidence, runtime_nodes lists calls that must be observed and shared_calls
    /// lists calls that must also share one definition. These constraints require a measured check.
    pub fn propose_batch(
        &self,
        turn_token: String,
        operations_json: String,
        decisions_json: Option<String>,
    ) -> Value {
        let context = match self.inspected_context() {
            Ok(context) => context,
            Err(error) => return json!({"error":error}),
        };
        if turn_token.is_empty() || context["turn_token"] != turn_token {
            return json!({"error":"The turn token is stale. Inspect the current selection again."});
        }
        if let Some(pending) = self.unread_evidence(&turn_token) {
            return pending;
        }
        let evidence = if context["project_evidence"].is_object() {
            read_evidence(&turn_token)
        } else {
            Value::Null
        };
        let context = self.runtime_context(context);
        let operations = match compile_operations(&context, &operations_json, &evidence) {
            Ok(operations) => operations,
            Err(error) => return error,
        };
        self.submit_batch(
            &context,
            &operations,
            &evidence,
            decisions_json.as_deref(),
            None,
        )
    }

    /// Submit one candidate for the user to review. First call inspect_selection.
    /// For insert_operator, set key to the exact id or reference returned in operators.
    /// Put in_features in input_width and out_features in value_json as a string (for example, "32").
    /// Use set_parameter to change a numeric or boolean constructor parameter on the selected node.
    /// Use choose_data or choose_supervision to open the editor's guided panel for that port.
    /// Use bind_csv for a single-port CSV input, with the input port as key and an array of column names as value_json.
    /// Use suggest_loss with key mse or cross_entropy and a declared target name as value_json.
    /// Use add_finite_rule with a manually marked port as key and "observe" or "require" as value_json.
    pub fn propose_change(
        &self,
        action: String,
        key: String,
        value_json: String,
        input_width: Option<u32>,
    ) -> Value {
        let context = match self.inspected_context() {
            Ok(context) => context,
            Err(error) => return json!({"error":error}),
        };
        if key.len() > 128 || value_json.len() > 1024 {
            return json!({"error": "Invalid parameter size."});
        }
        let Ok(value) = serde_json::from_str::<Value>(&value_json) else {
            return json!({"error": "Expected a JSON value."});
        };
        let eligible = match action.as_str() {
            "insert_operator" => {
                context["selection"]["kind"] == "edge"
                    && context["operators"].as_array().is_some_and(|operators| {
                        operators
                            .iter()
                            .any(|operator| operator["id"] == key || operator["reference"] == key)
                    })
                    && input_width.is_some_and(|width| width > 0)
                    && value
                        .as_u64()
                        .is_some_and(|width| width > 0 && width <= u32::MAX.into())
            }
            "set_parameter" => {
                context["selection"]["parameters"]
                    .as_object()
                    .is_some_and(|params| {
                        params.get(&key).is_some_and(|prior| {
                            prior.is_number() && value.is_number()
                                || prior.is_boolean() && value.is_boolean()
                        })
                    })
            }
            "choose_data" => {
                context["selection"]["kind"] == "input" && key.is_empty() && value == true
            }
            "choose_supervision" => {
                context["selection"]["kind"] == "output" && key.is_empty() && value == true
            }
            "bind_csv" => {
                context["selection"]["kind"] == "input"
                    && context["selection"]["outputs"]
                        .as_object()
                        .is_some_and(|ports| ports.len() == 1 && ports.contains_key(&key))
                    && value.as_array().is_some_and(|columns| {
                        !columns.is_empty()
                            && columns.len() <= 16
                            && columns.iter().all(|column| {
                                context["selection"]["columns"]
                                    .as_array()
                                    .is_some_and(|allowed| allowed.contains(column))
                            })
                    })
            }
            "suggest_loss" => {
                context["selection"]["kind"] == "output"
                    && matches!(key.as_str(), "mse" | "cross_entropy")
                    && value.is_string()
                    && context["selection"]["targets"]
                        .as_array()
                        .is_some_and(|targets| targets.contains(&value))
            }
            "add_finite_rule" => {
                context["selection"]["kind"] == "output"
                    && context["selection"]["marked_ports"]
                        .as_array()
                        .is_some_and(|ports| ports.contains(&json!(key)))
                    && matches!(value.as_str(), Some("observe" | "require"))
            }
            _ => false,
        };
        if !eligible {
            if action == "insert_operator" {
                return json!({"error": "Select an edge and use an exact operators[].id or operators[].reference, a positive input_width, and a positive integer in value_json (for example, \"32\")."});
            }
            return json!({"error": "This suggestion is unavailable for the current selection."});
        }
        match propose(
            &context,
            json!({"action": action, "key": key, "value": value, "input_width": input_width}),
        ) {
            Ok(()) => json!({"status": "awaiting_editor_review"}),
            Err(_) => json!({"error": "A suggestion already exists or could not be delivered."}),
        }
    }
}

async fn write_mcp_frames(
    reader: tokio::io::DuplexStream,
    profile: catalog::Profile,
) -> io::Result<()> {
    let mut frames = BufReader::new(reader).lines();
    let mut stdout = tokio::io::stdout();
    while let Some(line) = frames.next_line().await? {
        let mut frame: Value = serde_json::from_str(&line)?;
        if let Some(tools) = frame
            .pointer_mut("/result/tools")
            .and_then(Value::as_array_mut)
        {
            tools.retain(|tool| {
                tool["name"]
                    .as_str()
                    .is_some_and(|name| profile.available(name))
            });
            for tool in tools.iter_mut().filter_map(Value::as_object_mut) {
                // Tokitai 0.6.1 serializes this field in snake case.
                if let Some(schema) = tool.remove("input_schema") {
                    tool.insert("inputSchema".into(), schema);
                }
            }
        }
        stdout
            .write_all(serde_json::to_string(&frame)?.as_bytes())
            .await?;
        stdout.write_all(b"\n").await?;
        stdout.flush().await?;
    }
    Ok(())
}

pub fn task_turn(directory: &Path, task: &str, action: &str, argument: Option<&str>) -> Value {
    turn::command(directory, task, action, argument)
}

pub fn local_provider_models(endpoint: &str) -> Value {
    newera::local_address(endpoint).ok_or("invalid_provider_configuration")
        .and_then(provider::ollama::models)
        .unwrap_or_else(|reason| json!({"status":reason}))
}

pub fn tool_catalog(raw: &str) -> Option<Value> {
    catalog::Profile::parse(raw).map(catalog::Profile::describe)
}

pub fn serve(
    newera_config: Option<PathBuf>,
    execution: Option<ExecutionHost>,
    evidence_directory: Option<PathBuf>,
    raw_profile: Option<&str>,
    tool_config: Option<PathBuf>,
) -> io::Result<()> {
    // An ordinary project directory is never treated as an AI session.
    if !Path::new(CONTEXT).is_file() {
        return Err(io::Error::new(
            io::ErrorKind::NotFound,
            "Missing canvas context",
        ));
    }
    let project_tools = tool_config.as_deref().map(project_tools::ProjectTools::load).transpose()
        .map_err(|reason| io::Error::new(io::ErrorKind::InvalidInput,reason))?;
    tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()?
        .block_on(async {
            let (writer, reader) = tokio::io::duplex(8192);
            let newera_enabled = newera_config.is_some();
            let execution_enabled = execution.is_some();
            let staged_enabled = newera_enabled && evidence_directory.is_some();
            let tools = match raw_profile {
                Some(raw) => catalog::Profile::parse(raw)
                    .ok_or_else(|| {
                        io::Error::new(io::ErrorKind::InvalidInput, "Invalid tool profile")
                    })?
                    .bound(newera_enabled, staged_enabled, execution_enabled),
                None => catalog::Profile::legacy(newera_enabled, staged_enabled, execution_enabled),
            }.project_tools(project_tools.is_some());
            let server = StdioServer::new(catalog::Provider(Canvas {
                tools,
                newera_config,
                execution,
                evidence_directory,
                project_tools,
                ..Canvas::default()
            }));
            tokio::try_join!(
                server.serve(tokio::io::stdin(), writer),
                write_mcp_frames(reader, tools)
            )?;
            Ok(())
        })
}
