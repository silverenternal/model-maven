//! Attach an evidence decision to an exact field of a validated operation.
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::collections::HashSet;

#[derive(Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
enum Verification {
    GraphPlan,
    SameBatch,
    OneUpdate,
    Heldout,
    Mechanism,
}

impl Verification {
    fn rank(&self) -> u8 {
        match self {
            Self::GraphPlan => 0,
            Self::SameBatch => 1,
            Self::OneUpdate => 2,
            Self::Heldout | Self::Mechanism => 3,
        }
    }
}

#[derive(Deserialize, Serialize, Default, PartialEq)]
#[serde(rename_all = "snake_case")]
enum Priority {
    Required,
    #[default]
    Preference,
    Investigation,
}

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct Decision {
    #[serde(default)]
    id: Option<String>,
    #[serde(default)]
    priority: Priority,
    operation: usize,
    field: String,
    reason: String,
    check: Verification,
    #[serde(default)]
    evidence_ids: Vec<String>,
    #[serde(default)]
    conflicting_ids: Vec<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    runtime_nodes: Vec<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    shared_calls: Vec<String>,
}

fn field_value<'a>(operation: &'a Value, field: &str) -> Option<&'a Value> {
    if field == "operation" {
        return Some(operation);
    }
    if field == "literal" && operation["before_sha256"].is_string() && operation["line"].is_u64() {
        return operation.get("after");
    }
    match operation["action"].as_str() {
        Some("set_parameter") if field == operation["name"] => operation.get("value"),
        Some("set_training_parameter")
            if field.split_once('.').is_some_and(|(group, name)| {
                group == operation["group"] && name == operation["name"]
            }) =>
        {
            operation.get("value")
        }
        Some("add_definition") => operation["definition"]["params"].get(field),
        Some("set") if operation["path"].is_string() => operation["params"].get(field),
        Some("configure_csv_training" | "configure_observed_training") => {
            let settings = &operation["settings"];
            match field.split_once('.') {
                Some(("inputs", node)) => settings["inputs"].get(node),
                Some(("targets", key)) => settings["targets"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .find(|target| target["target"] == key),
                Some(("optimizer", key)) => settings["optimizer"]
                    .get(key)
                    .or_else(|| settings["optimizer"]["params"].get(key)),
                Some(("supervision", key)) => settings["supervision"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .find(|rule| rule["output"] == key),
                Some(("scheduler", key)) => settings["scheduler"]
                    .get(key)
                    .or_else(|| settings["scheduler"]["params"].get(key)),
                _ => None,
            }
        }
        _ => None,
    }
}

fn subject(operation: &Value) -> Option<&str> {
    operation["definition"]
        .as_str()
        .or_else(|| operation["definition"]["id"].as_str())
        .or_else(|| operation["node"]["id"].as_str())
        .or_else(|| operation["id"].as_str())
        .or_else(|| operation["path"].as_str())
        .or_else(|| operation["to"]["node"].as_str())
}

pub(super) fn compile(
    raw: Option<&str>,
    operations: &[Value],
    evidence: &Value,
    context: &Value,
) -> Result<Value, &'static str> {
    let Some(raw) = raw else {
        return Ok(json!([]));
    };
    if raw.len() > 8192 {
        return Err("Decision details exceed 8 KiB.");
    }
    let decisions: Vec<Decision> =
        serde_json::from_str(raw).map_err(|_| "Invalid decision schema.")?;
    let hits: std::collections::HashMap<_, _> = evidence["evidence"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|value| value["id"].as_str().map(|id| (id, value)))
        .collect();
    let non_authoritative: HashSet<_> = evidence["decision_sources"].as_array().into_iter().flatten()
        .filter(|row| row["status"] == "excluded_implementation")
        .filter_map(|row| row["evidence_id"].as_str()).collect();
    let mut fields = HashSet::new();
    if decisions.len() > 20
        || decisions.iter().any(|decision| {
            decision.operation == 0
                || !operations
                    .get(decision.operation - 1)
                    .is_some_and(|op| field_value(op, &decision.field).is_some())
                || !fields.insert((decision.operation, decision.field.as_str()))
                || decision.reason.len() > 320
                || decision.reason.trim().is_empty()
                || decision.reason.chars().any(char::is_control)
                || decision.evidence_ids.len() + decision.conflicting_ids.len() > 8
                || decision.runtime_nodes.len() > 12
                || decision.shared_calls.len() > 12
                || decision.shared_calls.len() == 1
                || decision.shared_calls.iter().collect::<HashSet<_>>().len()
                    != decision.shared_calls.len()
                || ((!decision.runtime_nodes.is_empty() || !decision.shared_calls.is_empty())
                    && matches!(decision.check, Verification::GraphPlan))
                || decision
                    .runtime_nodes
                    .iter()
                    .chain(&decision.shared_calls)
                    .any(|node| !super::valid_id(node) || node.len() > 128)
                || decision
                    .evidence_ids
                    .iter()
                    .chain(&decision.conflicting_ids)
                    .any(|id| !hits.contains_key(id.as_str()))
                || decision
                    .evidence_ids
                    .iter()
                    .any(|id| decision.conflicting_ids.contains(id) || non_authoritative.contains(id.as_str()))
        })
    {
        return Err(
            "Bind each decision to an exact proposed field, distinct current evidence and a named check.",
        );
    }
    let mut ids = HashSet::new();
    let mut results = Vec::with_capacity(decisions.len());
    for mut decision in decisions {
        let operation = &operations[decision.operation - 1];
        let node = subject(operation);
        let generated = format!(
            "{:x}",
            Sha256::digest(
                json!([
                    operation["action"],
                    node,
                    decision.field,
                    (decision.field == "operation").then(|| operation.clone())
                ])
                .to_string()
                .as_bytes()
            )
        );
        let id = decision.id.as_deref().unwrap_or(&generated[..24]);
        if id.is_empty()
            || id.len() > 64
            || !id
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b"_-.:/".contains(&b))
            || !ids.insert(id.to_owned())
        {
            return Err("Use distinct stable decision IDs.");
        }
        let refs=decision.evidence_ids.iter().chain(&decision.conflicting_ids).map(|key| {
            let source=hits[key.as_str()];
            let linked = evidence["relations"].as_array().into_iter().flatten().any(|edge|
                edge["from"]==*key || edge["to"]==*key);
            json!({"id":key,"record":source["record_id"],"snapshot":evidence["snapshot_id"],
                "span_sha256":source["span_sha256"],"record_sha256":source["record_sha256"],
                "revision":source["source_revision"],
                "applicability":if source["source_topic"] == "method" {"experiment_method"}
                else if source["experience"].is_object() {"historical_hypothesis"}
                else if linked || source["observed_symbol"].is_string() {"verified_implementation"} else {"project_source"}})
        }).collect::<Vec<_>>();
        if decision.priority == Priority::Required
            && decision.evidence_ids.iter().any(|key| {
                let hit = hits[key.as_str()];
                let origin = &hit["decision"];
                hit["experience"].is_object()
                    || hit["source_topic"] == "method"
                    || origin["id"].as_str().is_some_and(|value| value != id)
                    || origin["field"]
                        .as_str()
                        .is_some_and(|field| field != decision.field)
            })
        {
            return Err(
                "A required field must cite current project evidence for this decision and field.",
            );
        }
        let retest = evidence["experience_retests"]
            .get(id)
            .or_else(|| evidence.get("experience_retest"));
        let retest = retest.filter(|item| {
            item["status"] == "hypothesis"
                && decision.evidence_ids.iter().any(|citation| {
                    item["successful_evidence"] == *citation || item["counterexample"] == *citation
                })
        });
        if let Some(item) = retest {
            let required = match item["next_check"].as_str() {
                Some("forward") => Verification::SameBatch,
                Some("one_update") => Verification::OneUpdate,
                Some("heldout") => Verification::Heldout,
                Some("mechanism") => Verification::Mechanism,
                _ => {
                    return Err(
                        "The historical retest is unavailable. Retrieve this decision again.",
                    );
                }
            };
            if decision.check.rank() < required.rank() {
                decision.check = required;
            }
        }
        let current = match operation["action"].as_str() {
            None if decision.field == "literal" && operation["before_sha256"].is_string() => operation.get("before"),
            Some("set_parameter") => context["topology"]["definitions"]
                .as_array()
                .into_iter()
                .flatten()
                .find(|item| item["id"] == operation["definition"])
                .and_then(|item| item["parameters"].get(&decision.field)),
            Some("configure_csv_training" | "configure_observed_training") => {
                decision.field.split_once('.').and_then(|(group, key)| {
                    context["project_workflow"]["current_settings"]
                        .get(group)
                        .and_then(|setting| setting.get(key).or_else(|| setting["params"].get(key)))
                })
            }
            Some("set_training_parameter") => {
                decision.field.split_once('.').and_then(|(group, name)| {
                    context["topology"]["training"][group]["params"].get(name)
                })
            }
            _ => None,
        };
        let state = if !decision.conflicting_ids.is_empty() {
            "conflicted"
        } else if decision.evidence_ids.is_empty() {
            "needs_check"
        } else {
            "supported"
        };
        let mut row = json!(decision);
        row["id"] = json!(id);
        row["subject"] = json!(node);
        row["current"] = json!(current);
        row["candidate"] = json!(field_value(operation, &decision.field));
        row["evidence_refs"] = json!(refs);
        row["state"] = json!(state);
        if let Some(item) = retest {
            row["experience_retest"] = item.clone();
        }
        results.push(row);
    }
    Ok(json!(results))
}
