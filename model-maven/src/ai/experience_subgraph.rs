//! Prepare a bounded, editable subgraph and map it onto a different project declaration.

use super::{digest, valid_digest};
use serde_json::{Value, json};
use std::collections::{BTreeMap, BTreeSet};

fn list(value: &Value) -> impl Iterator<Item = &Value> {
    value.as_array().into_iter().flatten()
}

fn named<'a>(rows: &'a Value, id: &str) -> Option<&'a Value> {
    list(rows).find(|row| row["id"] == id)
}

fn local_id(value: &Value) -> Option<&str> {
    value
        .as_str()
        .filter(|id| super::super::valid_id(id) && id.len() <= 100)
}

fn port_contract(node: &Value, port: &str, outgoing: bool) -> Value {
    let order = if outgoing { "outputs" } else { "inputs" };
    let shape = if outgoing {
        "output_shapes"
    } else {
        "input_shapes"
    };
    let dtype = if outgoing {
        "output_dtypes"
    } else {
        "input_dtypes"
    };
    json!({"exists":list(&node[order]).any(|value| value == port),"shape":node[shape][port],
        "dtype":node[dtype][port],"semantic":node["semantics"][port]})
}

fn param_kind(value: &Value) -> &'static str {
    if value.is_number() {
        "number"
    } else if value.is_boolean() {
        "boolean"
    } else {
        "string"
    }
}

pub(crate) fn extract(graph: &Value, selected: &Value, actual: &Value) -> Option<Value> {
    let nodes: BTreeSet<_> = selected
        .as_array()?
        .iter()
        .map(local_id)
        .collect::<Option<_>>()?;
    if !(2..=12).contains(&nodes.len()) {
        return None;
    }
    if actual["draft_graph_content_sha256"] != digest(graph)
        || actual["batch_snapshot"]["status"] != "replayed"
        || !valid_digest(&actual["batch_content"]["digest"])
    {
        return None;
    }
    let mut calls = Vec::new();
    let mut wanted = Vec::new();
    for id in &nodes {
        let node = named(&graph["nodes"], id)?;
        if matches!(node["kind"].as_str()?, "input" | "output") {
            return None;
        }
        if let Some(definition) = node["definition"].as_str() {
            wanted.push(definition);
        }
        wanted.extend(list(&node["dtype_definitions"]).filter_map(Value::as_str));
        calls.push(node);
    }
    let mut definitions = BTreeMap::new();
    while let Some(id) = wanted.pop() {
        if definitions.contains_key(id) {
            continue;
        }
        let definition = named(&graph["definitions"], id)?;
        if definitions.len() == 12
            || definition["params"].as_object().is_none_or(|values| {
                values
                    .values()
                    .any(|value| !value.is_number() && !value.is_boolean())
            })
        {
            return None;
        }
        definitions.insert(id, definition);
        wanted.extend(list(&definition["children"]).filter_map(Value::as_str));
    }

    let mut edges = Vec::new();
    let mut boundaries = Vec::new();
    for edge in list(&graph["edges"]) {
        let from = local_id(&edge["from"]["node"])?;
        let to = local_id(&edge["to"]["node"])?;
        let (outgoing, internal, external) = match (nodes.contains(from), nodes.contains(to)) {
            (true, true) => {
                edges.push(edge);
                continue;
            }
            (true, false) => (true, &edge["from"], &edge["to"]),
            (false, true) => (false, &edge["to"], &edge["from"]),
            (false, false) => continue,
        };
        let endpoint = named(&graph["nodes"], local_id(&external["node"])?)?;
        let port = local_id(&external["port"])?;
        let contract = port_contract(endpoint, port, !outgoing);
        let rules = outgoing.then_some(&endpoint["draft_rules"][port]);
        let objectives: Vec<_> = list(&graph["objectives"])
            .filter(|objective| {
                outgoing && endpoint["kind"] == "output" && objective["output"] == endpoint["id"]
            })
            .filter(|objective| objective["loss"].is_string())
            .collect();
        boundaries.push(json!({"id":format!("b{}",boundaries.len()+1),"direction":if outgoing {"out"} else {"in"},
            "inside":internal,"outside":external,"contract":contract,"supervision":rules,"objectives":objectives}));
    }
    if !(2..=18).contains(&boundaries.len())
        || !boundaries.iter().any(|item| item["direction"] == "out")
    {
        return None;
    }
    let optimizer = graph["training"]["optimizer"].as_object().filter(|row| {
        row.get("params")
            .and_then(Value::as_object)
            .is_none_or(|params| {
                params
                    .values()
                    .all(|item| item.is_number() || item.is_boolean())
            })
    });
    Some(
        json!({"version":1,"nodes":calls,"definitions":definitions.values().collect::<Vec<_>>(),"edges":edges,
        "boundaries":boundaries,"optimizer":optimizer,"source_torch":actual["runtime"]["pytorch_version"],
        "source_command":"same_captured_batch","requires_retest":if actual["optimizer_updates"] == 1 {"one_update"} else {"forward"}}),
    )
}

fn compatible(source: &Value, target: &Value) -> bool {
    if target["exists"] != true {
        return false;
    }
    if ["dtype", "semantic"]
        .into_iter()
        .any(|key| source[key].is_string() && target[key].is_string() && source[key] != target[key])
    {
        return false;
    }
    match (source["shape"].as_array(), target["shape"].as_array()) {
        (Some(left), Some(right)) => {
            left.len() == right.len()
                && left
                    .iter()
                    .zip(right)
                    .all(|(left, right)| left.is_null() || right.is_null() || left == right)
        }
        _ => true,
    }
}

pub(crate) fn adapt(portable: &Value, input: &Value) -> Result<Value, &'static str> {
    let graph = &input["graph"];
    let prefix = local_id(&input["prefix"]).ok_or("prefix_required")?;
    let names = |id: &Value| -> Result<String, &'static str> {
        let original = local_id(id).ok_or("subgraph_invalid")?;
        let combined = format!("{prefix}_{original}");
        (combined.len() <= 128)
            .then_some(combined)
            .ok_or("prefix_too_long")
    };
    if portable["version"] != 1
        || !graph.is_object()
        || input["runtime"]["pytorch_version"].as_str().is_none()
    {
        return Err("runtime_or_subgraph_invalid");
    }
    let mut operations = Vec::new();
    let mut runtime_changes = Vec::new();
    for mut definition in list(&portable["definitions"]).cloned() {
        let original = local_id(&definition["id"]).ok_or("subgraph_invalid")?;
        let id = names(&definition["id"])?;
        if named(&graph["definitions"], &id).is_some() {
            return Err("destination_id_conflict");
        }
        let target = &input["factories"][original];
        let reference = target["reference"]
            .as_str()
            .ok_or("destination_factory_required")?;
        if target["runtime_version"] != input["runtime"]["pytorch_version"]
            || reference.split_once(':').is_none()
        {
            return Err("destination_factory_unverified");
        }
        if definition["params"].as_object().is_none_or(|params| {
            params
                .iter()
                .any(|(name, value)| target["parameters"][name].as_str() != Some(param_kind(value)))
        }) {
            return Err("destination_parameter_incompatible");
        }
        runtime_changes
            .push(json!({"id":id,"source":definition["factory"],"destination":reference}));
        definition["id"] = json!(id);
        definition["factory"] = json!(reference);
        if let Some(children) = definition.get_mut("children").and_then(Value::as_array_mut) {
            for child in children {
                *child = json!(names(child)?);
            }
        }
        operations.push(json!({"action":"add_definition","definition":definition}));
    }
    let mut shared: BTreeMap<String, usize> = BTreeMap::new();
    for mut node in list(&portable["nodes"]).cloned() {
        let id = names(&node["id"])?;
        if named(&graph["nodes"], &id).is_some() {
            return Err("destination_id_conflict");
        }
        node["id"] = json!(id);
        if let Some(reference) = node.get_mut("definition") {
            let definition = names(reference)?;
            *shared.entry(definition.clone()).or_default() += 1;
            *reference = json!(definition);
        }
        if let Some(references) = node.get_mut("dtype_definitions").and_then(Value::as_array_mut) {
            for reference in references {
                *reference = json!(names(reference)?);
            }
        }
        operations.push(json!({"action":"add_node","node":node}));
    }
    let remap = |endpoint: &Value| -> Result<Value, &'static str> {
        let port = local_id(&endpoint["port"]).ok_or("subgraph_invalid")?;
        Ok(json!({"node":names(&endpoint["node"])?,"port":port}))
    };
    for edge in list(&portable["edges"]) {
        operations.push(
            json!({"action":"connect","from":remap(&edge["from"])?,"to":remap(&edge["to"])?}),
        );
    }
    let mut used_targets = BTreeSet::new();
    let mut mapped = Vec::new();
    for boundary in list(&portable["boundaries"]) {
        let id = local_id(&boundary["id"]).ok_or("subgraph_invalid")?;
        let target = &input["mapping"][id];
        let node_id = local_id(&target["node"]).ok_or("destination_port_required")?;
        let port = local_id(&target["port"]).ok_or("destination_port_required")?;
        let node = named(&graph["nodes"], node_id).ok_or("destination_port_required")?;
        let outgoing = boundary["direction"] == "out";
        if !compatible(&boundary["contract"], &port_contract(node, port, !outgoing)) {
            return Err("destination_port_incompatible");
        }
        let inside = remap(&boundary["inside"])?;
        let destination = json!({"node":node_id,"port":port});
        if outgoing {
            if !used_targets.insert((node_id, port)) {
                return Err("destination_port_conflict");
            }
            if let Some(edge) = list(&graph["edges"]).find(|edge| edge["to"] == destination) {
                if target["replace_from"] != edge["from"] {
                    return Err("destination_connection_requires_review");
                }
                operations
                    .push(json!({"action":"disconnect","from":edge["from"],"to":destination}));
            }
            if boundary["supervision"].is_array() {
                if node["kind"] != "output"
                    || node["semantics"][port] != boundary["contract"]["semantic"]
                {
                    return Err("destination_supervision_not_mapped");
                }
                let mut rules = node["draft_rules"].as_object().cloned().unwrap_or_default();
                if rules
                    .get(port)
                    .is_some_and(|current| current != &boundary["supervision"])
                {
                    return Err("destination_supervision_conflict");
                }
                rules.insert(port.to_owned(), boundary["supervision"].clone());
                operations.push(
                    json!({"action":"update_node","id":node_id,"changes":{"draft_rules":rules}}),
                );
            }
            operations.push(json!({"action":"connect","from":inside,"to":destination}));
        } else {
            operations.push(json!({"action":"connect","from":destination,"to":inside}));
        }
        mapped.push(json!({"boundary":id,"destination":destination,"objectives_for_review":boundary["objectives"]}));
    }
    let candidate = &input["candidate"];
    let validation = &input["validation"];
    let measured = &validation["data"];
    let verified = candidate.is_object()
        && candidate["data"] == graph["data"]
        && validation["status"] == "success"
        && measured["draft_graph_content_sha256"] == digest(candidate)
        && measured["runtime"]["pytorch_version"] == input["runtime"]["pytorch_version"]
        && measured["batch_snapshot"]["status"] == "replayed"
        && valid_digest(&input["captured_batch"])
        && measured["batch_content"]["digest"] == input["captured_batch"]
        && (portable["requires_retest"] != "one_update" || measured["optimizer_updates"] == 1)
        && operations
            .iter()
            .filter_map(|edit| edit["node"]["id"].as_str())
            .all(|id| list(&measured["observed_graph_nodes"]).any(|observed| observed == id));
    Ok(
        json!({"status":"ready","applicability":if verified {"verified_for_review"} else {"needs_local_verification"},"operations":operations,
        "shared_definitions":shared.into_iter().filter(|(_,calls)| *calls>1).collect::<BTreeMap<_,_>>(),
        "mapping":mapped,"runtime_changes":runtime_changes,"optimizer_for_review":portable["optimizer"],
        "minimum_retest":portable["requires_retest"],"source_torch":portable["source_torch"],
        "destination_torch":input["runtime"]["pytorch_version"],"retains_destination_bindings":true}),
    )
}
