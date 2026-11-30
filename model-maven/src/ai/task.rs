//! Local, revision-checked journal for collaboration tasks and their tool plans.
use fs2::FileExt;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::collections::{BTreeMap, HashSet};
use std::fs::{self, File, OpenOptions};
use std::io::{self, Read, Write};
use std::path::Path;

mod decision_state;
mod facts;
pub(super) mod trace;

pub(super) use decision_state::{command as decision_command, context as decision_context};

const LIMIT: u64 = 256 * 1024;
const VERSION: u32 = 1;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub(super) enum Stage {
    Design,
    Data,
    Contracts,
    Diagnose,
    Trial,
    Compare,
    Train,
    Deliver,
}

impl Stage {
    fn description(self) -> &'static str {
        match self {
            Self::Design => "Review a graph proposal based on the currently discovered operators",
            Self::Data => "Review the current data source, targets and training settings",
            Self::Contracts => "Review project evidence and bind approved model contracts",
            Self::Diagnose => "Inspect the current failed run and propose a local repair",
            Self::Trial => "Replay an observed batch or run a temporary candidate",
            Self::Compare => "Compare temporary candidates with identical evaluation conditions",
            Self::Train => "Review the training configuration and launch or resume a run",
            Self::Deliver => "Review the graph, generated Python and project settings together",
        }
    }
}

const STAGES: [Stage; 8] = [
    Stage::Design,
    Stage::Data,
    Stage::Contracts,
    Stage::Diagnose,
    Stage::Trial,
    Stage::Compare,
    Stage::Train,
    Stage::Deliver,
];

pub(super) fn tools(context: &Value) -> Value {
    let available = context["task"]["available"].as_array();
    let stages: Vec<_> = STAGES
        .iter()
        .filter_map(|stage| {
            let id = json!(stage);
            available.filter(|values| values.contains(&id))?;
            Some(json!({"stage":id,"description":stage.description(),
            "authorization":match stage {
                Stage::Design | Stage::Data | Stage::Contracts | Stage::Diagnose => "review",
                Stage::Trial | Stage::Compare => "bounded_trial",
                Stage::Train | Stage::Deliver => "explicit_commit",
            }}))
        })
        .collect();
    json!({"status":"ready","task_id":context["task"]["id"],"stages":stages,
        "scopes":["node","port","definition","data","training","contracts","project","runtime","evidence",
            "source","batch","candidate","run"],
        "limits":{"max_steps":8},"prior_checks":context["task"]["prior_checks"],
        "active_step":context["task"]["active_step"],"steps":context["task"]["steps"]})
}

#[derive(Clone, Copy, Debug, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
enum Gate {
    GraphPlan,
    SameBatch,
    OneUpdate,
    Heldout,
    Mechanism,
    Approval,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
enum Scope {
    Node {
        id: String,
    },
    Port {
        node: String,
        port: String,
        direction: facts::Direction,
    },
    Definition {
        id: String,
    },
    Data,
    Training,
    Contracts,
    Project,
    Runtime,
    Evidence,
    Source {
        id: String,
    },
    Batch {
        id: String,
    },
    Candidate {
        id: String,
    },
    Run {
        id: String,
    },
}

impl Scope {
    fn valid(&self) -> bool {
        match self {
            Self::Node { id }
            | Self::Definition { id }
            | Self::Source { id }
            | Self::Batch { id }
            | Self::Candidate { id }
            | Self::Run { id } => acceptable_text(id, 128),
            Self::Port { node, port, .. } => {
                acceptable_text(node, 128) && acceptable_text(port, 128)
            }
            _ => true,
        }
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Budget {
    checks: u8,
    seconds: u16,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Step {
    stage: Stage,
    label: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    id: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    depends_on: Vec<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    scope: Vec<Scope>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    goal: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    gate: Option<Gate>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    budget: Option<Budget>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    experiment: Option<super::experiment::Plan>,
}

fn step_id(id: &str) -> bool {
    !id.is_empty()
        && id.len() <= 40
        && id
            .bytes()
            .all(|c| c.is_ascii_alphanumeric() || b"-_".contains(&c))
}

fn valid_steps(steps: &[Step]) -> bool {
    let mut prior = HashSet::new();
    steps.len() <= 8
        && steps.iter().all(|step| {
            let dependencies: HashSet<_> = step.depends_on.iter().map(String::as_str).collect();
            acceptable_text(&step.label, 180)
                && step
                    .goal
                    .as_ref()
                    .is_none_or(|goal| acceptable_text(goal, 320))
                && step.scope.len() <= 24
                && step.scope.iter().all(Scope::valid)
                && step.budget.as_ref().is_none_or(|value| {
                    (1..=12).contains(&value.checks) && (1..=600).contains(&value.seconds)
                })
                && step
                    .experiment
                    .as_ref()
                    .is_none_or(super::experiment::Plan::valid)
                && dependencies.len() == step.depends_on.len()
                && dependencies.is_subset(&prior)
                && match &step.id {
                    Some(id) => step_id(id) && prior.insert(id.as_str()),
                    None => step.depends_on.is_empty(),
                }
        })
}

pub(super) fn fingerprints() -> Value {
    facts::command()
}

pub(super) fn plan(context: &Value, raw: &str) -> Result<Value, String> {
    let mut steps: Vec<Step> =
        serde_json::from_str(raw).map_err(|err| format!("Invalid plan: {err}"))?;
    let available = context["task"]["available"]
        .as_array()
        .ok_or("No stages are available.")?;
    if steps.is_empty() || !valid_steps(&steps) {
        return Err("Use 1–8 steps with unique IDs and dependencies that refer only to earlier steps. Use scope as an array of scope objects.".into());
    }
    if let Some(step) = steps
        .iter()
        .find(|step| !available.contains(&json!(step.stage)))
    {
        return Err(format!(
            "Stage {:?} is unavailable. Choose a stage from inspect_task_tools.",
            step.stage
        ));
    }
    let mut previous = None;
    for (index, step) in steps.iter_mut().enumerate() {
        if step.id.is_none() {
            step.id = Some(format!("step-{}", index + 1));
            step.depends_on.extend(previous);
        }
        previous = step.id.clone();
    }
    if !valid_steps(&steps) {
        return Err(
            "Generated legacy step IDs collide. Give each step a unique explicit ID.".into(),
        );
    }
    Ok(json!({"action":"task_plan","task_id":context["task"]["id"],"steps":steps}))
}

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct Event {
    stage: Stage,
    state: Status,
    summary: String,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    evidence: Vec<Reference>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    receipt: Option<ExecutionReceipt>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    decisions: Vec<ReviewedDecision>,
}

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct ReviewedDecision {
    operation: usize,
    field: String,
    check: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    retest: Option<String>,
    reason: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    subject: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    priority: Option<String>,
    #[serde(default, skip_serializing_if = "Value::is_null")]
    current: Value,
    #[serde(default, skip_serializing_if = "Value::is_null")]
    candidate: Value,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    references: Vec<Reference>,
}

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct ExecutionReceipt {
    operation: String,
    sha256: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    input_sha256: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    run: Option<String>,
}

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct Reference {
    record: String,
    snapshot: String,
    span_sha256: String,
}

#[derive(Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
enum Status {
    Ready,
    Running,
    Review,
    Committed,
    Failed,
    Cancelled,
    Stale,
}

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct Task {
    id: String,
    intent: String,
    graph: String,
    stage: Stage,
    state: Status,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    anchor: Option<String>,
    #[serde(default)]
    steps: Vec<Step>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    active_step: Option<String>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    step_results: BTreeMap<String, StepResult>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pending_review: Option<ReviewRef>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    continuation: Option<Continuation>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    evidence_scope: Option<EvidenceScope>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    decisions: BTreeMap<String, decision_state::Decision>,
    #[serde(default)]
    events: Vec<Event>,
}

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct Continuation {
    enabled: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    lease: Option<StepLease>,
}

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct StepLease {
    step: String,
    owner: String,
    until: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pid: Option<u32>,
}

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct EvidenceScope {
    mode: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    snapshot_id: Option<String>,
    #[serde(default)]
    sources: Vec<String>,
}

impl EvidenceScope {
    fn valid(&self) -> bool {
        if self.mode == "off" {
            return self.snapshot_id.is_none() && self.sources.is_empty();
        }
        matches!(self.mode.as_str(), "quotes" | "linked")
            && self
                .snapshot_id
                .as_deref()
                .is_some_and(|id| acceptable_text(id, 512))
            && self.sources.len() <= 4
            && self
                .sources
                .iter()
                .all(|source| acceptable_text(source, 80))
    }
}

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct StepResult {
    state: Status,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    fingerprint: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    fingerprint_scheme: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    receipt_sha256: Option<String>,
}

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct ReviewRef {
    sha256: String,
    graph: String,
    stage: Stage,
}

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct Journal {
    schema: u32,
    revision: u32,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    active: Option<String>,
    tasks: Vec<Task>,
}

impl Default for Journal {
    fn default() -> Self {
        Self {
            schema: VERSION,
            revision: 0,
            active: None,
            tasks: Vec::new(),
        }
    }
}

fn hex(value: &str, length: usize) -> bool {
    value.len() == length
        && value
            .bytes()
            .all(|c| c.is_ascii_digit() || (b'a'..=b'f').contains(&c))
}

fn acceptable_text(value: &str, max: usize) -> bool {
    !value.trim().is_empty() && value.len() <= max && !value.chars().any(char::is_control)
}

impl Journal {
    fn valid(&self) -> bool {
        let mut ids = std::collections::HashSet::new();
        self.schema == VERSION
            && self.tasks.len() <= 20
            && self.tasks.iter().all(|task| {
                hex(&task.id, 32)
                    && ids.insert(&task.id)
                    && hex(&task.graph, 64)
                    && acceptable_text(&task.intent, 2048)
                    && task
                        .anchor
                        .as_ref()
                        .is_none_or(|anchor| acceptable_text(anchor, 128))
                    && valid_steps(&task.steps)
                    && task
                        .active_step
                        .as_ref()
                        .is_none_or(|id| task.steps.iter().any(|s| s.id.as_ref() == Some(id)))
                    && task.step_results.iter().all(|(id, result)| {
                        task.steps.iter().any(|s| s.id.as_ref() == Some(id))
                            && result
                                .receipt_sha256
                                .as_ref()
                                .is_none_or(|sha| hex(sha, 64))
                            && result.fingerprint.as_ref().is_none_or(|sha| hex(sha, 64))
                            && result
                                .fingerprint_scheme
                                .as_deref()
                                .is_none_or(|scheme| scheme == facts::SCHEME)
                    })
                    && task
                        .pending_review
                        .as_ref()
                        .is_none_or(|r| hex(&r.sha256, 64) && hex(&r.graph, 64))
                    && task
                        .continuation
                        .as_ref()
                        .and_then(|run| run.lease.as_ref())
                        .is_none_or(|lease| {
                            hex(&lease.owner, 32)
                                && task
                                    .steps
                                    .iter()
                                    .any(|step| step.id.as_ref() == Some(&lease.step))
                        })
                    && task
                        .evidence_scope
                        .as_ref()
                        .is_none_or(EvidenceScope::valid)
                    && task.decisions.len() <= decision_state::MAX_DECISIONS
                    && task
                        .decisions
                        .iter()
                        .all(|(id, decision)| decision.valid(id))
                    && task.events.len() <= 20
                    && task.events.iter().all(|event| {
                        acceptable_text(&event.summary, 400)
                            && event.receipt.as_ref().is_none_or(|receipt| {
                                acceptable_text(&receipt.operation, 100)
                                    && hex(&receipt.sha256, 64)
                                    && receipt
                                        .input_sha256
                                        .as_ref()
                                        .is_none_or(|value| hex(value, 64))
                                    && receipt
                                        .run
                                        .as_ref()
                                        .is_none_or(|value| acceptable_text(value, 128))
                            })
                            && event.decisions.len() <= 12
                            && event.decisions.iter().all(|decision| {
                                (1..=64).contains(&decision.operation)
                                    && acceptable_text(&decision.field, 180)
                                    && matches!(
                                        decision.check.as_str(),
                                        "graph_plan"
                                            | "same_batch"
                                            | "one_update"
                                            | "heldout"
                                            | "mechanism"
                                    )
                                    && decision.retest.as_deref().is_none_or(|value| {
                                        matches!(
                                            value,
                                            "forward" | "one_update" | "heldout" | "mechanism"
                                        )
                                    })
                                    && acceptable_text(&decision.reason, 320)
                                    && decision
                                        .id
                                        .as_ref()
                                        .is_none_or(|id| acceptable_text(id, 64))
                                    && decision
                                        .subject
                                        .as_ref()
                                        .is_none_or(|subject| acceptable_text(subject, 128))
                                    && decision.priority.as_ref().is_none_or(|kind| {
                                        matches!(
                                            kind.as_str(),
                                            "required" | "preference" | "investigation"
                                        )
                                    })
                                    && decision.current.to_string().len() <= 512
                                    && decision.candidate.to_string().len() <= 512
                                    && decision.references.len() <= 8
                                    && decision.references.iter().all(|r| {
                                        acceptable_text(&r.record, 256)
                                            && acceptable_text(&r.snapshot, 256)
                                            && hex(&r.span_sha256, 64)
                                    })
                            })
                            && event.evidence.len() <= 8
                            && event.evidence.iter().all(|reference| {
                                acceptable_text(&reference.record, 256)
                                    && acceptable_text(&reference.snapshot, 256)
                                    && hex(&reference.span_sha256, 64)
                            })
                    })
            })
            && self.active.as_ref().is_none_or(|id| ids.contains(id))
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct DispatchRequest {
    graph: String,
    owner: String,
    revision: u32,
    #[serde(default)]
    stages: Vec<Stage>,
    #[serde(default)]
    lease_seconds: Option<u16>,
    #[serde(default)]
    pid: Option<u32>,
    #[serde(default)]
    facts: Option<facts::Material>,
    #[serde(default)]
    rebase: bool,
}

fn owner_is_live(lease: &StepLease) -> bool {
    #[cfg(unix)]
    if let Some(pid) = lease
        .pid
        .and_then(|pid| i32::try_from(pid).ok())
        .filter(|pid| *pid > 1)
    {
        if unsafe { libc::kill(pid, 0) } != 0 {
            return io::Error::last_os_error().raw_os_error() != Some(libc::ESRCH);
        }
    }
    let _ = lease;
    true
}

fn run_dispatch(
    directory: &Path,
    id: &str,
    action: &str,
    request: DispatchRequest,
) -> io::Result<Value> {
    if !hex(id, 32) || !hex(&request.graph, 64) || !hex(&request.owner, 32) {
        return Err(io::ErrorKind::InvalidInput.into());
    }
    let saved = execute(directory, None)?;
    let mut journal: Journal = serde_json::from_value(saved["journal"].clone()).map_err(invalid)?;
    if request.revision != journal.revision {
        return Ok(json!({"status":"conflict","revision":journal.revision}));
    }
    if journal.active.as_deref() != Some(id) {
        return Ok(json!({"status":"inactive"}));
    }
    let Some(task) = journal.tasks.iter_mut().find(|task| task.id == id) else {
        return Ok(json!({"status":"inactive"}));
    };
    if task.state == Status::Cancelled {
        return Ok(json!({"status":"inactive"}));
    }
    if action == "reconcile" {
        let Some(material) = request.facts.as_ref().filter(|facts| facts.valid()) else {
            return Err(io::ErrorKind::InvalidInput.into());
        };
        let graph_changed = task.graph != request.graph;
        if graph_changed && !request.rebase {
            return Ok(json!({"status":"graph_changed"}));
        }
        let evidence = material.fingerprints(&task.steps);
        let mut stale = HashSet::new();
        let mut invalidated = Vec::new();
        let mut reused = Vec::new();
        for step in &task.steps {
            let Some(id) = step.id.as_deref() else {
                continue;
            };
            let Some(result) = task.step_results.get_mut(id) else {
                continue;
            };
            let scoped = result.fingerprint_scheme.as_deref() == Some(facts::SCHEME);
            let current = evidence["fingerprints"][id].as_str();
            if result.state == Status::Stale {
                stale.insert(id);
            } else if (scoped && (current.is_none() || current != result.fingerprint.as_deref()))
                || (!scoped && graph_changed)
                || step
                    .depends_on
                    .iter()
                    .any(|dependency| stale.contains(dependency.as_str()))
            {
                result.state = Status::Stale;
                stale.insert(id);
                invalidated.push(id.to_owned());
            } else if result.state == Status::Committed {
                reused.push(id.to_owned());
            }
        }
        if graph_changed
            || task
                .active_step
                .as_ref()
                .is_some_and(|id| invalidated.contains(id))
        {
            task.state = Status::Ready;
            task.pending_review = None;
            if let Some(continuation) = &mut task.continuation {
                continuation.lease = None;
            }
        }
        let mut stale_decisions = Vec::new();
        for (id, decision) in &mut task.decisions {
            if decision.refresh(material) {
                stale_decisions.push(id.clone());
            }
        }
        let changed = graph_changed || !invalidated.is_empty() || !stale_decisions.is_empty();
        task.graph = request.graph;
        let mut response = if changed {
            execute(
                directory,
                Some(&serde_json::to_vec(&journal).map_err(invalid)?),
            )?
        } else {
            saved
        };
        if response["status"] == "ready" {
            response["stale_decisions"] = json!(stale_decisions);
            response["invalidated"] = json!(invalidated);
            response["reused"] = json!(reused);
            response["missing"] = evidence["missing"].clone();
        }
        return Ok(response);
    }
    if task.graph != request.graph {
        return Ok(json!({"status":"graph_changed"}));
    }
    if matches!(action, "enable" | "pause" | "release") {
        match action {
            "enable" => {
                let state = task.continuation.get_or_insert(Continuation {
                    enabled: false,
                    lease: None,
                });
                state.enabled = true;
            }
            "pause" => {
                task.continuation = Some(Continuation {
                    enabled: false,
                    lease: None,
                });
            }
            _ => {
                let Some(state) = &mut task.continuation else {
                    return Ok(json!({"status":"idle"}));
                };
                if state
                    .lease
                    .as_ref()
                    .is_none_or(|lease| lease.owner != request.owner)
                {
                    return Ok(json!({"status":"idle"}));
                }
                state.lease = None;
            }
        }
        return execute(
            directory,
            Some(&serde_json::to_vec(&journal).map_err(invalid)?),
        );
    }
    if !matches!(action, "next" | "claim") {
        return Err(io::ErrorKind::InvalidInput.into());
    }
    let Some(continuation) = task.continuation.as_mut().filter(|run| run.enabled) else {
        return Ok(json!({"status":"paused"}));
    };
    if task
        .pending_review
        .as_ref()
        .is_some_and(|review| review.graph == task.graph)
    {
        return Ok(json!({"status":"review","step":task.active_step}));
    }
    if task.state == Status::Failed {
        return Ok(json!({"status":"attention","step":task.active_step}));
    }
    let committed = |id: &str| {
        task.step_results
            .get(id)
            .is_some_and(|result| result.state == Status::Committed)
    };
    let Some(step) = task.steps.iter().find(|step| {
        step.id.as_deref().is_some_and(|step| !committed(step))
            && step
                .depends_on
                .iter()
                .all(|dependency| committed(dependency))
    }) else {
        let status = if task.steps.iter().any(|step| step.id.is_some()) {
            "complete"
        } else {
            "plan_required"
        };
        return Ok(json!({"status":status}));
    };
    let step_id = step.id.as_deref().expect("matched a typed step");
    if let Some(turn) = super::turn::step_status(directory, id, &task.graph, step_id) {
        return Ok(turn);
    }
    if !request.stages.contains(&step.stage) {
        return Ok(json!({"status":"unsupported_stage","step":step_id,"stage":step.stage}));
    }
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs();
    if let Some(lease) = &continuation.lease
        && lease.step == step_id
        && lease.until > now
        && owner_is_live(lease)
    {
        return Ok(
            json!({"status":"running","step":step_id,"stage":step.stage,"until":lease.until}),
        );
    }
    let mut response = json!({"status":"ready","step":step_id,"stage":step.stage,
        "gate":step.gate,"goal":step.goal.as_deref().unwrap_or(&step.label),"budget":step.budget,
        "experiment":step.experiment});
    if action == "claim" {
        let Some(seconds) = request
            .lease_seconds
            .filter(|seconds| (5..=600).contains(seconds))
        else {
            return Err(io::ErrorKind::InvalidInput.into());
        };
        let revision = journal.revision;
        continuation.lease = Some(StepLease {
            step: step_id.into(),
            owner: request.owner,
            until: now + u64::from(seconds),
            pid: request.pid,
        });
        task.stage = step.stage;
        task.state = Status::Running;
        task.active_step = step.id.clone();
        let saved = execute(
            directory,
            Some(&serde_json::to_vec(&journal).map_err(invalid)?),
        )?;
        if saved["status"] != "ready" {
            return Ok(saved);
        }
        response["revision"] = json!(revision + 1);
        response["status"] = json!("claimed");
    }
    Ok(response)
}

pub(super) fn dispatch(directory: &Path, id: &str, action: &str) -> Value {
    let mut bytes = Vec::new();
    let limit = if action == "reconcile" { LIMIT } else { 8192 };
    let result = io::stdin()
        .take(limit + 1)
        .read_to_end(&mut bytes)
        .and_then(|_| {
            if bytes.len() as u64 > limit {
                return Err(io::ErrorKind::InvalidInput.into());
            }
            let request = serde_json::from_slice(&bytes).map_err(invalid)?;
            run_dispatch(directory, id, action, request)
        });
    result.unwrap_or_else(|error| {
        json!({"status":match error.kind() {
            io::ErrorKind::WouldBlock => "busy",
            io::ErrorKind::InvalidInput | io::ErrorKind::InvalidData => "invalid_task",
            _ => "unavailable",
        }})
    })
}

pub(super) fn source_impact(directory: &Path) -> Value {
    let affected = (|| -> io::Result<Value> {
        let mut bytes = Vec::new();
        io::stdin().take(8193).read_to_end(&mut bytes)?;
        if bytes.len() > 8192 {
            return Err(io::ErrorKind::InvalidInput.into());
        }
        let records: Vec<String> = serde_json::from_slice(&bytes).map_err(invalid)?;
        if records.len() > 32
            || records.iter().any(|id| {
                id.strip_prefix("urn:newera:record:")
                    .is_none_or(|hash| !hex(hash, 64))
            })
        {
            return Err(io::ErrorKind::InvalidInput.into());
        }
        let saved = execute(directory, None)?;
        let journal: Journal = serde_json::from_value(saved["journal"].clone()).map_err(invalid)?;
        let mut effects = Vec::new();
        for task in &journal.tasks {
            for event in &task.events {
                for decision in &event.decisions {
                    let ids: Vec<_> = decision
                        .references
                        .iter()
                        .filter(|reference| records.contains(&reference.record))
                        .map(|reference| &reference.record)
                        .collect();
                    if !ids.is_empty() {
                        effects.push(json!({"task":task.id,"decision":decision.id,
                            "subject":decision.subject,"field":decision.field,"records":ids}));
                    }
                }
            }
            if let Some(reference) = &task.pending_review
                && let Ok(saved) = review_artifact(directory, &task.id, Some(&reference.sha256))
            {
                for decision in saved["review"]["change"]["decisions"]
                    .as_array()
                    .into_iter()
                    .flatten()
                {
                    let ids: Vec<_> = decision["evidence_refs"]
                        .as_array()
                        .into_iter()
                        .flatten()
                        .filter_map(|reference| reference["record"].as_str())
                        .filter(|id| records.iter().any(|record| record == id))
                        .collect();
                    if !ids.is_empty() {
                        effects.push(json!({"task":task.id,"decision":decision["id"],
                            "subject":decision["subject"],"field":decision["field"],
                            "records":ids,"pending":true}));
                    }
                }
            }
        }
        Ok(json!({"status":"ready","effects":effects}))
    })();
    affected.unwrap_or_else(|_| json!({"status":"unavailable"}))
}

fn invalid(error: impl std::error::Error) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, error.to_string())
}

fn read(file: &Path) -> io::Result<Journal> {
    let mut bytes = Vec::new();
    File::open(file)?.take(LIMIT + 1).read_to_end(&mut bytes)?;
    if bytes.len() as u64 > LIMIT {
        return Err(io::ErrorKind::InvalidData.into());
    }
    let journal: Journal = serde_json::from_slice(&bytes).map_err(invalid)?;
    if !journal.valid() {
        return Err(io::ErrorKind::InvalidData.into());
    }
    Ok(journal)
}

fn execute(directory: &Path, proposal: Option<&[u8]>) -> io::Result<Value> {
    if !directory.is_absolute() || !fs::symlink_metadata(directory)?.is_dir() {
        return Err(io::ErrorKind::InvalidInput.into());
    }
    let file = directory.join("collaboration-tasks.json");
    let lock_path = directory.join("collaboration-tasks.lock");
    let mut options = OpenOptions::new();
    options.read(true).write(true).create(true).truncate(false);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600).custom_flags(libc::O_NOFOLLOW);
    }
    let lock = options.open(lock_path)?;
    lock.try_lock_exclusive()?;
    let existing = match fs::symlink_metadata(&file) {
        Ok(metadata) if metadata.is_file() => read(&file)?,
        Err(error) if error.kind() == io::ErrorKind::NotFound => Journal::default(),
        _ => return Err(io::ErrorKind::InvalidData.into()),
    };
    let Some(bytes) = proposal else {
        return Ok(json!({"status":"ready","journal":existing}));
    };
    let mut next: Journal = serde_json::from_slice(bytes).map_err(invalid)?;
    if !next.valid() {
        return Err(io::ErrorKind::InvalidInput.into());
    }
    if next.revision != existing.revision {
        return Ok(json!({"status":"conflict","revision":existing.revision}));
    }
    next.revision = next
        .revision
        .checked_add(1)
        .ok_or(io::ErrorKind::InvalidData)?;
    let mut temporary = tempfile::NamedTempFile::new_in(directory)?;
    serde_json::to_writer(&mut temporary, &next).map_err(invalid)?;
    temporary.flush()?;
    if temporary.as_file().metadata()?.len() > LIMIT {
        return Ok(json!({"status":"journal_full","revision":existing.revision}));
    }
    temporary.as_file().sync_all()?;
    temporary.persist(file).map_err(|error| error.error)?;
    crate::adapters::sync_directory(directory)?;
    Ok(json!({"status":"ready","journal":next}))
}

pub(super) fn journal(directory: &Path, write: bool) -> Value {
    let outcome = if write {
        let mut payload = Vec::new();
        io::stdin()
            .take(LIMIT + 1)
            .read_to_end(&mut payload)
            .and_then(|_| {
                if payload.len() as u64 > LIMIT {
                    return Err(io::ErrorKind::InvalidInput.into());
                }
                execute(directory, Some(&payload))
            })
    } else {
        execute(directory, None)
    };
    outcome.unwrap_or_else(|error| {
        json!({"status":match error.kind() {
            io::ErrorKind::WouldBlock => "busy",
            io::ErrorKind::InvalidData => "invalid_journal",
            io::ErrorKind::InvalidInput => "invalid_task",
            _ => "unavailable",
        }})
    })
}

const REVIEW_LIMIT: u64 = 128 * 1024;

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct PendingReview {
    graph: String,
    stage: Stage,
    change: Value,
    #[serde(default, skip_serializing_if = "Value::is_null")]
    evidence: Value,
    replay: Value,
}

fn review_artifact(directory: &Path, task: &str, digest: Option<&str>) -> io::Result<Value> {
    if !directory.is_absolute()
        || !fs::symlink_metadata(directory)?.is_dir()
        || !hex(task, 32)
        || digest.is_some_and(|value| !hex(value, 64))
    {
        return Err(io::ErrorKind::InvalidInput.into());
    }
    let name = |digest: &str| directory.join(format!("review-{task}-{digest}.json"));
    let mut bytes = Vec::new();
    if let Some(digest) = digest {
        let path = name(digest);
        if !fs::symlink_metadata(&path)?.is_file() {
            return Err(io::ErrorKind::InvalidData.into());
        }
        File::open(path)?
            .take(REVIEW_LIMIT + 1)
            .read_to_end(&mut bytes)?;
    } else {
        io::stdin().take(REVIEW_LIMIT + 1).read_to_end(&mut bytes)?;
    }
    if bytes.len() as u64 > REVIEW_LIMIT {
        return Err(io::ErrorKind::InvalidData.into());
    }
    let computed = format!("{:x}", Sha256::digest(&bytes));
    if digest.is_some_and(|digest| digest != computed) {
        return Err(io::ErrorKind::InvalidData.into());
    }
    let review: PendingReview = serde_json::from_slice(&bytes).map_err(invalid)?;
    if !hex(&review.graph, 64) || !review.change["action"].is_string() || !review.replay.is_object()
    {
        return Err(io::ErrorKind::InvalidInput.into());
    }
    let reference = ReviewRef {
        sha256: computed.clone(),
        graph: review.graph.clone(),
        stage: review.stage,
    };
    if digest.is_some() {
        return Ok(json!({"status":"ready","reference":reference,"review":review}));
    }
    let mut temporary = tempfile::NamedTempFile::new_in(directory)?;
    temporary.write_all(&bytes)?;
    temporary.as_file().sync_all()?;
    match temporary.persist_noclobber(name(&computed)) {
        Ok(_) => crate::adapters::sync_directory(directory)?,
        Err(error) if error.error.kind() == io::ErrorKind::AlreadyExists => {}
        Err(error) => return Err(error.error),
    }
    Ok(json!({"status":"ready","reference":reference}))
}

pub(super) fn review(directory: &Path, task: &str, digest: Option<&str>) -> Value {
    review_artifact(directory, task, digest).unwrap_or_else(|error| {
        json!({"status":match error.kind() {
            io::ErrorKind::NotFound => "missing_review",
            io::ErrorKind::InvalidData | io::ErrorKind::InvalidInput => "invalid_review",
            _ => "unavailable",
        }})
    })
}
