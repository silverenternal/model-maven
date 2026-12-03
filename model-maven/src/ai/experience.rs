//! Construct publication documents from local worker receipts.
use super::newera;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::collections::HashMap;
use std::path::Path;
use std::time::{SystemTime, UNIX_EPOCH};

#[path = "experience_conditions.rs"]
mod conditions;
#[path = "experience_subgraph.rs"]
pub(crate) mod subgraph;

pub(super) const SCHEMA: &str = "model-maven-project-experience-v1";

pub(super) fn expired(value: &Value) -> bool {
    let current = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs();
    value.as_u64().is_some_and(|expires| expires <= current)
}

fn digest(value: &Value) -> String {
    format!("{:x}", Sha256::digest(value.to_string().as_bytes()))
}

pub(super) fn valid_digest(value: &Value) -> bool {
    value.as_str().is_some_and(|text| {
        text.len() == 64
            && text
                .bytes()
                .all(|byte| byte.is_ascii_hexdigit() && !byte.is_ascii_uppercase())
    })
}

fn label(value: &Value, limit: usize) -> Option<&str> {
    value.as_str().filter(|text| {
        !text.is_empty()
            && text.len() <= limit
            && text
                .bytes()
                .all(|byte| byte.is_ascii_alphanumeric() || b"_.:+-".contains(&byte))
    })
}

/// Compare topology by ordered declaration position, port positions, and factory
/// signatures. Node, definition and port labels are excluded from the key.
pub(super) fn topology_key(graph: &Value) -> Option<String> {
    let definitions = graph["definitions"].as_array()?;
    let nodes = graph["nodes"].as_array()?;
    let edges = graph["edges"].as_array()?;
    if nodes.len() > 512 || definitions.len() > 512 || edges.len() > 2048 {
        return None;
    }
    let definition_index: HashMap<_, _> = definitions
        .iter()
        .enumerate()
        .map(|(index, definition)| Some((definition["id"].as_str()?, index)))
        .collect::<Option<_>>()?;
    let node_index: HashMap<_, _> = nodes
        .iter()
        .enumerate()
        .map(|(index, node)| Some((node["id"].as_str()?, index)))
        .collect::<Option<_>>()?;
    let endpoint = |value: &Value, field: &str| -> Option<[usize; 2]> {
        let node = *node_index.get(value["node"].as_str()?)?;
        let port = nodes[node][field]
            .as_array()?
            .iter()
            .position(|port| *port == value["port"])?;
        Some([node, port])
    };
    let mut links = edges
        .iter()
        .map(|edge| {
            Some([
                endpoint(&edge["from"], "outputs")?,
                endpoint(&edge["to"], "inputs")?,
            ])
        })
        .collect::<Option<Vec<_>>>()?;
    links.sort_unstable();
    let declarations = nodes
        .iter()
        .map(|node| {
            let definition = node["definition"]
                .as_str()
                .and_then(|id| definition_index.get(id));
            let contracts = |ports: &str, shapes: &str, dtypes: &str| {
                node[ports]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .filter_map(|port| {
                        let name = port.as_str()?;
                        Some(json!([node[shapes][name], node[dtypes][name]]))
                    })
                    .collect::<Vec<_>>()
            };
            json!([
                node["kind"],
                definition,
                node["axis"],
                node["axes"],
                node["width"],
                contracts("inputs", "input_shapes", "input_dtypes"),
                contracts("outputs", "output_shapes", "output_dtypes")
            ])
        })
        .collect::<Vec<_>>();
    let factories = definitions
        .iter()
        .map(|definition| {
            json!([
                definition["factory"],
                definition["params"],
                definition["children"].as_array().map(|children| children
                    .iter()
                    .map(|id| id.as_str().and_then(|id| definition_index.get(id)))
                    .collect::<Vec<_>>())
            ])
        })
        .collect::<Vec<_>>();
    Some(digest(&json!([declarations, factories, links])))
}

fn metric_profile(graph: &Value, anchor: &str) -> Option<String> {
    let nodes = graph["nodes"].as_array()?;
    let edges = graph["edges"].as_array()?;
    let selected = nodes.iter().find(|node| node["id"] == anchor)?;
    let definition = selected["definition"].as_str();
    let mut pending: Vec<_> = nodes
        .iter()
        .filter(|node| {
            node["id"] == anchor
                || definition.is_some() && node["definition"].as_str() == definition
        })
        .filter_map(|node| node["id"].as_str())
        .collect();
    let mut reached = std::collections::HashSet::new();
    while let Some(node) = pending.pop() {
        if !reached.insert(node) {
            continue;
        }
        if reached.len() > 128 {
            return None;
        }
        pending.extend(
            edges
                .iter()
                .filter(|edge| edge["from"]["node"] == node)
                .filter_map(|edge| edge["to"]["node"].as_str()),
        );
    }
    let mut metrics = Vec::new();
    for node in nodes
        .iter()
        .filter(|node| node["id"].as_str().is_some_and(|id| reached.contains(id)))
    {
        for metric in node["metrics"].as_array().into_iter().flatten() {
            let target = metric["target"].as_str().unwrap_or_default();
            let targets = &graph["data"]["params"]["targets"];
            let bound = targets
                .get(target)
                .or_else(|| targets.get("$tensor"))
                .unwrap_or(&Value::Null);
            metrics.push(digest(&json!([
                metric["kind"],
                metric["decision"],
                metric["threshold"],
                metric["average"],
                bound["dtype"],
                bound["shape"]
            ])));
        }
    }
    metrics.sort_unstable();
    Some(digest(&json!(metrics)))
}

fn research_note(input: &Value) -> Value {
    let note = &input["reviewed_note"];
    let fields = |name: &str| {
        note[name].as_str().filter(|value| {
            !value.trim().is_empty() && value.len() <= 360 && !value.chars().any(char::is_control)
        })
    };
    let retest = note["retest"]
        .as_str()
        .filter(|mode| matches!(*mode, "forward" | "training" | "heldout" | "mechanism"));
    let failures: Vec<_> = input["failed_attempts"]
        .as_array()
        .into_iter()
        .flatten()
        .take(3)
        .filter(|receipt| {
            receipt["preview_scope"] == "fresh-worker-graph-draft"
                && valid_digest(&receipt["draft_graph_sha256"])
                && (receipt["forward_execution"] == "failed"
                    || label(&receipt["cause_code"], 64).is_some())
        })
        .map(digest)
        .collect();
    let experiment = serde_json::from_value::<super::experiment::Plan>(input["experiment"].clone())
        .ok()
        .filter(super::experiment::Plan::valid)
        .map(|plan| {
            let observed = plan.evaluate(&input["receipt"]);
            json!({"status":observed["status"],"transfer_check":observed["transfer_check"]})
        });
    json!({"hypothesis":fields("hypothesis"),"tradeoff":fields("tradeoff"),"retest":retest,
        "resource_axis":fields("resource_axis"),"transfer_boundary":fields("transfer_boundary"),
        "experiment":experiment,
        "negative_receipts":failures})
}

fn prepare(input: &Value) -> Option<Value> {
    let run = &input["receipt"];
    let base = &input["base"];
    let candidate = &input["candidate"];
    if run["preview_scope"] != "fresh-worker-graph-draft"
        || run["weights_loaded"] != false
        || !valid_digest(&run["draft_graph_sha256"])
        || !valid_digest(&run["draft_source_sha256"])
    {
        return None;
    }
    if run["draft_graph_content_sha256"].is_string()
        && run["draft_graph_content_sha256"].as_str() != Some(digest(candidate).as_str())
    {
        return None;
    }
    let topology = topology_key(base)?;
    let candidate_topology = topology_key(candidate)?;
    let torch = label(&run["runtime"]["pytorch_version"], 64)?;
    let python = label(&run["runtime"]["python_version"], 32)?;
    let trained = run["optimizer_updates"] == 1;
    let mechanism = run["optimizer_updates"].as_u64().is_some_and(|count| {
        (2..=5).contains(&count)
            && run["mechanism"]["steps"]
                .as_array()
                .is_some_and(|steps| steps.len() == count as usize)
    });
    let code = label(&run["cause_code"], 64).or_else(|| label(&input["diagnostic"], 64));
    let peer = &input["comparison_receipt"];
    let comparison = conditions::comparable(run, peer);
    let note = research_note(input);
    let (outcome, scope) = if code.is_some() || run["forward_execution"] == "failed" {
        ("failed", "trial_failure")
    } else if note["experiment"]["status"] == "falsified" {
        ("failed", "experiment_falsified")
    } else if comparison.is_some() {
        ("passed", "heldout_comparison")
    } else if mechanism && run["checkpoint_saved"] == false {
        ("passed", "mechanism_check")
    } else if trained && run["checkpoint_saved"] == false {
        ("passed", "one_update")
    } else if run["forward_execution"] == "executed"
        && run["batch_snapshot"]["status"] == "replayed"
    {
        ("passed", "same_input_forward")
    } else if run["forward_execution"] == "executed" {
        ("passed", "forward")
    } else {
        return None;
    };
    let receipt = digest(run);
    let before = base["definitions"].as_array()?;
    let after = candidate["definitions"].as_array()?;
    let mut changes = Vec::new();
    for item in after {
        let original = before.iter().find(|original| original["id"] == item["id"]);
        let Some(factory) = label(&item["factory"], 160) else {
            continue;
        };
        let params = item["params"]
            .as_object()
            .into_iter()
            .flatten()
            .filter(|(key, value)| {
                label(&json!(key), 64).is_some()
                    && (value.is_number() || value.is_boolean())
                    && original.is_none_or(|original| original["params"][key.as_str()] != **value)
            })
            .take(10)
            .map(|(key, value)| (key.clone(), value.clone()))
            .collect::<serde_json::Map<_, _>>();
        if !params.is_empty() {
            changes.push(json!({"factory":factory,"parameters":params}));
            if changes.len() >= 4 {
                break;
            }
        }
    }
    let title = input["title"]
        .as_str()
        .filter(|title| {
            !title.trim().is_empty()
                && title.chars().count() <= 72
                && !title.chars().any(char::is_control)
        })
        .unwrap_or(if outcome == "passed" {
            "Verified candidate"
        } else {
            "Failed candidate"
        });
    let local = input["anchor"]
        .as_str()
        .and_then(|id| conditions::local_key(base, id));
    let share = &input["share"];
    if !share.is_null()
        && share.as_object().is_none_or(|options| {
            options.iter().any(|(key, value)| {
                !matches!(key.as_str(), "changes" | "observations" | "research_note" | "subgraph")
                    || !value.is_boolean()
            })
        })
    {
        return None;
    }
    let expires = &input["expires_at"];
    if !expires.is_null() && (expires.as_u64().is_none() || expired(expires)) {
        return None;
    }
    if share["changes"] == false {
        changes.clear();
    }
    let observations =
        (share["observations"] != false).then(|| conditions::observations(run, comparison));
    let execution = json!({
        "seed":run["initialization_seed_decimal"].as_str().filter(|value|value.parse::<u64>().is_ok()),
        "updates":run["optimizer_updates"].as_u64().filter(|value|*value<=5),
        "profile":run["heldout_evaluation"]["training_profile_sha256"].as_str()
            .filter(|_|valid_digest(&run["heldout_evaluation"]["training_profile_sha256"])),
        "split":run["heldout_evaluation"]["split"].as_str().filter(|split|matches!(*split,"val"|"test")),
        "samples":run["heldout_evaluation"]["sample_count"].as_u64().filter(|value|*value<=128)
    });
    let mut document = json!({
        "schema":SCHEMA,"title":title,"topology":topology,"candidate_topology":candidate_topology,
        "torch":torch,"python":python,"outcome":outcome,"scope":scope,"code":code,
        "receipt_sha256":receipt,"changes":changes,
        "local_behavior":local,"observations":observations,
        "protected_metrics":input["anchor"].as_str().and_then(|id|metric_profile(base,id)),
        "reviewed_note":(share["research_note"] != false).then_some(note),
        "execution":execution,
    });
    if !expires.is_null() {
        document["expires_at"] = expires.clone();
    }
    if share["subgraph"] == true {
        if outcome != "passed" { return None; }
        document["subgraph"] = subgraph::extract(candidate, &input["selected_nodes"], run)?;
    }
    Some(document)
}

pub(super) fn execute(config: &Path, action: &str, input: &Value) -> Value {
    match action {
        "prepare" => prepare(input).map_or_else(
            || json!({"status":"receipt_invalid"}),
            |document| json!({"status":"ready","document":document}),
        ),
        "publish" => {
            let Some(document) = prepare(input) else {
                return json!({"status":"receipt_invalid"});
            };
            let previous = input["replace"].as_str();
            newera::write_experience(
                config,
                action,
                &json!({"document":document,"replace":previous}),
            )
        }
        "list" | "withdraw" => newera::write_experience(config, action, input),
        "search" => newera::retrieve_experience(config,input)
            .unwrap_or_else(|error| json!({"status":error.code()})),
        "resolve" => newera::resolve_experience(config, &input["record"], &input["document"])
            .unwrap_or_else(|error| json!({"status":error.code()})),
        "adapt" => match adapt(config,input) {
            Ok(plan) => plan,
            Err(status) => json!({"status":status}),
        },
        "adapt-subgraph" => match cited_experience(config, input).and_then(|document| {
            if document["outcome"] != "passed" || expired(&document["expires_at"]) || !document["subgraph"].is_object() {
                return Err("experience_incompatible");
            }
            if input["inspect_only"] == true {
                return Ok(json!({"status":"ready","subgraph":document["subgraph"],"source_receipt":document["receipt_sha256"]}));
            }
            let mut adapted = subgraph::adapt(&document["subgraph"], input)?;
            let citation = input["citation"].as_str().ok_or("experience_required")?;
            let evidence = &input["evidence"];
            let hit = evidence["evidence"].as_array().into_iter().flatten()
                .find(|row| row["id"] == citation).ok_or("experience_required")?;
            let mut approvals = input["graph"]["transfer_evidence"].as_array().cloned().unwrap_or_default();
            let mut authority = json!({"snapshot_id":evidence["snapshot_id"],"record_id":hit["record_id"],
                "receipt_sha256":document["receipt_sha256"]});
            if evidence["mode"] == "exact_record" {
                authority["exact_document"] = hit["exact_document"].clone();
            } else {
                let publication = citation.split_once(':').ok_or("experience_required")?.0;
                let binding = evidence["publications"].as_array().into_iter().flatten()
                    .find(|row| row["id"] == publication).ok_or("experience_required")?;
                authority["publication"] = binding.clone();
            }
            if !approvals.contains(&authority) { approvals.push(authority); }
            if approvals.len() > 8 { return Err("transfer_scope_full"); }
            adapted["operations"].as_array_mut().ok_or("subgraph_invalid")?.push(json!({
                "action":"update_graph","changes":{"transfer_evidence":approvals}}));
            Ok(adapted)
        }) {
            Ok(plan) => plan,
            Err(status) => json!({"status":status}),
        },
        "topology" => {
            let graph = input.get("graph").unwrap_or(input);
            topology_key(graph).map_or_else(
                || json!({"status":"topology_invalid"}),
                |key| json!({"status":"ready","key":key,
                    "local_behavior":input["anchor"].as_str().and_then(|id| conditions::local_key(graph,id)),
                    "protected_metrics":input["anchor"].as_str().and_then(|id|metric_profile(graph,id))}),
            )
        }
        _ => json!({"status":"invalid_action"}),
    }
}

pub(crate) fn validate_transfer_reference(reference: &Value) -> bool {
    let record = reference["record_id"].as_str().and_then(|id| id.strip_prefix("urn:newera:record:"));
    let snapshot = reference["snapshot_id"].as_str().and_then(|id| id.strip_prefix("urn:newera:snapshot:"));
    let publication = &reference["publication"];
    record.is_some_and(|id| valid_digest(&json!(id))) && snapshot.is_some_and(|id| valid_digest(&json!(id)))
        && (reference["exact_document"].as_str().is_some_and(|document| document.len() <= 4096 && publication.is_null())
            || ["id","request_id"].into_iter().all(|key| publication[key].as_str().is_some_and(|id| id.len()==32
                && id.bytes().all(|byte|byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte)))))
        && valid_digest(&reference["receipt_sha256"])
}

pub(crate) fn verify_transfer_reference(config: &Path, reference: &Value) -> Result<(), &'static str> {
    if !validate_transfer_reference(reference) { return Err("invalid_transfer_reference"); }
    let document = if reference["exact_document"].is_string() {
        exact_experience(config,&reference["snapshot_id"],reference)?
    } else {
        newera::verified_experience(config,&reference["snapshot_id"],&reference["publication"],reference)?
    };
    if document["subgraph"]["version"] != 1 || document["outcome"] != "passed"
        || expired(&document["expires_at"]) || document["receipt_sha256"] != reference["receipt_sha256"] {
        return Err("transfer_reference_changed");
    }
    Ok(())
}

fn cited_experience(config: &Path, input: &Value) -> Result<Value, &'static str> {
    let citation = input["citation"].as_str().ok_or("experience_required")?;
    let evidence = &input["evidence"];
    let hit = evidence["evidence"].as_array().into_iter().flatten()
        .find(|hit| hit["id"] == citation).ok_or("experience_required")?;
    if evidence["mode"] == "exact_record" {
        return exact_experience(config,&evidence["snapshot_id"],hit);
    }
    let publication = citation.split_once(':').ok_or("experience_required")?.0;
    let references: Vec<_> = evidence["publications"].as_array().into_iter().flatten()
        .filter(|item| item["id"] == publication).collect();
    if references.len()!=1 {
        return Err("experience_required");
    }
    newera::verified_experience(config,&evidence["snapshot_id"],references[0],hit)
}

fn exact_experience(config: &Path, snapshot: &Value, reference: &Value) -> Result<Value, &'static str> {
    let verified = newera::resolve_experience(config,&reference["record_id"],&reference["exact_document"])
        .map_err(newera::Failure::code)?;
    if verified["snapshot_id"] != *snapshot {
        return Err("snapshot_mismatch");
    }
    let document = verified["evidence"][0]["exact_document"].as_str().ok_or("experience_required")?;
    serde_json::from_str(document).map_err(|_| "receipt_invalid")
}

fn adapt(config: &Path, input: &Value) -> Result<Value, &'static str> {
    let citation = input["citation"].as_str().ok_or("experience_required")?;
    let experience = cited_experience(config, input)?;
    if experience["outcome"] != "passed" || expired(&experience["expires_at"]) {
        return Err("experience_incompatible");
    }
    if input["runtime"]["pytorch_version"].as_str().is_none()
        || input["runtime"]["pytorch_version"] != experience["torch"]
    {
        return Err("runtime_incompatible");
    }
    let graph = &input["graph"];
    let component = input["component"].as_str().filter(|id| super::valid_id(id)).ok_or("component_required")?;
    let definitions = graph["definitions"].as_array().ok_or("graph_invalid")?;
    let node = definitions.iter().find(|node| node["id"] == component).ok_or("component_required")?;
    let factory = node["factory"].as_str().ok_or("component_required")?;
    let affected: Vec<_> = graph["nodes"].as_array().into_iter().flatten()
        .filter(|node| node["definition"] == component).filter_map(|node| node["id"].as_str()).collect();
    if affected.is_empty() {
        return Err("component_unconnected");
    }
    if experience["protected_metrics"].is_string()
        && metric_profile(graph,affected[0]).as_deref() != experience["protected_metrics"].as_str()
    {
        return Err("protected_metrics_incompatible");
    }
    let parameters = node["params"].as_object().ok_or("component_required")?;
    let changes: Vec<_> = experience["changes"].as_array().into_iter().flatten()
        .filter(|row| row["factory"] == factory).collect();
    let [selected] = changes.as_slice() else { return Err("implementation_incompatible"); };
    let selected = selected["parameters"].as_object().ok_or("implementation_incompatible")?;
    let mut operations = Vec::new();
    let mut candidate = graph.clone();
    let candidate_definitions = candidate["definitions"].as_array_mut().ok_or("graph_invalid")?;
    let target = candidate_definitions.iter_mut().find(|item| item["id"] == component).ok_or("component_required")?;
    for (name, proposed) in selected {
        let before = parameters.get(name).ok_or("parameter_incompatible")?;
        if !super::scalar_type_matches(before,proposed) {
            return Err("parameter_incompatible");
        }
        if before != proposed {
            operations.push(json!({"action":"set_parameter","definition":component,"name":name,"value":proposed}));
            target["params"][name] = proposed.clone();
        }
    }
    if operations.is_empty() { return Err("already_applied"); }
    let base = crate::domain::input::content_revision(graph).map_err(|_| "graph_invalid")?;
    let draft = crate::domain::input::content_revision(&candidate).map_err(|_| "graph_invalid")?;
    let validation = &input["validation"];
    let verified = validation["status"] == "success" && validation["data"]["draft_graph_content_sha256"] == draft
        && validation["data"]["batch_snapshot"]["status"] == "replayed"
        && validation["data"]["runtime"]["pytorch_version"] == experience["torch"]
        && input["captured_batch"].as_str().is_some_and(|_| valid_digest(&input["captured_batch"]))
        && validation["data"]["batch_content"]["digest"] == input["captured_batch"];
    let reassess = experience["reviewed_note"]["retest"].as_str().or_else(|| match experience["scope"].as_str() {
        Some("mechanism_check") => Some("mechanism"),
        Some("heldout_comparison") => Some("heldout"),
        Some("one_update") => Some("training"),
        Some("forward" | "same_input_forward") => Some("forward"),
        _ => None,
    });
    let meets_scope = match reassess {
        Some("heldout") => validation["data"]["heldout_evaluation"]["batch_sha256"].is_string(),
        Some("mechanism") => validation["data"]["mechanism"]["steps"].as_array().is_some_and(|rows| rows.len() >= 2),
        Some("one_update" | "training") => validation["data"]["optimizer_updates"] == 1,
        Some("forward") => validation["data"]["forward_execution"] == "executed",
        _ => false,
    };
    Ok(json!({"status":"ready","applicability":if verified && meets_scope {"verified_for_review"} else {"needs_local_verification"},
        "base_graph_sha256":base,"candidate_graph_sha256":draft,"operations":operations,
        "shared_calls":affected,"component":component,"factory":factory,"citation":citation,
        "minimum_retest":reassess,"retains_destination_bindings":true}))
}
