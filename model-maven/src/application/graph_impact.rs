//! Bounded traversal of the declared model graph with optional current execution evidence.
use super::{Graph, Path, Report, Value, json};
use std::collections::{BTreeMap, HashSet, VecDeque};

const NODE_LIMIT: usize = 128;

fn walk<'a>(
    roots: impl IntoIterator<Item = &'a str>,
    edges: &BTreeMap<&'a str, Vec<&'a str>>,
) -> (HashSet<&'a str>, bool) {
    let mut queue: VecDeque<_> = roots.into_iter().collect();
    let mut reached = HashSet::new();
    while let Some(node) = queue.pop_front() {
        if reached.contains(node) {
            continue;
        }
        if reached.len() == NODE_LIMIT {
            return (reached, true);
        }
        reached.insert(node);
        if let Some(next) = edges.get(node) {
            queue.extend(next.iter().copied());
        }
    }
    (reached, false)
}

pub(in crate::app::application) fn analyze(
    path: &Path,
    expected: &str,
    selected: &str,
    observation: Option<&Path>,
) -> Report {
    let fail = |code, message: String| {
        Report::error(
            "graph_impact",
            code,
            message,
            "重新读取当前草稿；此分析不执行模型或修改项目。",
        )
    };
    let bytes = match super::super::scaffold::read_recipe_for_update(path) {
        Ok(bytes) => bytes,
        Err(error) => return fail("GRAPH_READ_FAILED", error),
    };
    if super::super::scaffold::sha256_bytes(&bytes) != expected {
        return fail("GRAPH_CONFLICT", "用于分析的草稿已变化。".into());
    }
    let graph: Graph = match serde_json::from_slice(&bytes) {
        Ok(graph) => graph,
        Err(error) => return fail("GRAPH_INVALID", error.to_string()),
    };
    let content = serde_json::from_slice::<Value>(&bytes)
        .ok()
        .map(|value| super::super::scaffold::sha256_bytes(value.to_string().as_bytes()));
    let mut review = super::plan(path, expected);
    if !review.success() {
        review.operation = "graph_impact".into();
        return review;
    }
    let Some(node) = graph.nodes.iter().find(|node| node.id == selected) else {
        return fail("GRAPH_NODE_INVALID", "选择的节点已不存在。".into());
    };
    let mut definition_parents = BTreeMap::<_, Vec<_>>::new();
    for definition in &graph.definitions {
        for child in &definition.children {
            definition_parents
                .entry(child.as_str())
                .or_default()
                .push(definition.id.as_str());
        }
    }
    let (definitions, clipped_defs) = walk(node.definition.as_deref(), &definition_parents);
    let calls: Vec<_> = graph
        .nodes
        .iter()
        .filter(|other| {
            other.id == selected
                || other
                    .definition
                    .as_deref()
                    .is_some_and(|id| definitions.contains(id))
                || other
                    .dtype_definitions
                    .iter()
                    .any(|id| definitions.contains(id.as_str()))
        })
        .map(|item| item.id.as_str())
        .collect();
    let mut successors = BTreeMap::<_, Vec<_>>::new();
    let mut predecessors = BTreeMap::<_, Vec<_>>::new();
    for edge in &graph.edges {
        successors
            .entry(edge.from.node.as_str())
            .or_default()
            .push(edge.to.node.as_str());
        predecessors
            .entry(edge.to.node.as_str())
            .or_default()
            .push(edge.from.node.as_str());
    }
    let (affected, clipped_forward) = walk(calls.iter().copied(), &successors);
    let ordered = graph.nodes.iter().map(|node| node.id.as_str());
    let (upstream, clipped_backward) =
        walk(ordered.filter(|id| affected.contains(id)), &predecessors);
    let observed = observation
        .and_then(|path| super::super::scaffold::read_recipe_for_update(path).ok())
        .and_then(|bytes| serde_json::from_slice::<Value>(&bytes).ok())
        .filter(|report| {
            report["operation"] == "graph_draft_probe"
                && (report["data"]["draft_graph_sha256"] == expected
                    || content.as_deref().is_some_and(|digest| {
                        report["data"]["draft_graph_content_sha256"] == digest
                    }))
                && report["data"]["preview_scope"] == "fresh-worker-graph-draft"
        });
    let trace: HashSet<_> = observed
        .as_ref()
        .and_then(|report| report["data"]["observed_graph_nodes"].as_array())
        .into_iter()
        .flatten()
        .filter_map(Value::as_str)
        .collect();
    let factories = observed
        .as_ref()
        .and_then(|report| report["data"]["observed_factories"].as_object());
    let observed_outputs = observed.as_ref().and_then(|report| {
        let data = &report["data"];
        data["preflight"]["outputs"]["items"]
            .as_object()
            .or_else(|| data["outputs"]["items"].as_object())
    });
    let connection_coverage = |id: &str| {
        if trace.contains(id) {
            "observed"
        } else {
            "pending"
        }
    };
    let mut boundaries = Vec::new();
    let mut affected_nodes = Vec::new();
    for node in &graph.nodes {
        if affected.contains(node.id.as_str()) {
            affected_nodes.push(
                json!({"id":node.id,"kind":node.kind,"coverage":connection_coverage(&node.id)}),
            );
        }
        if node.kind == "output" && affected.contains(node.id.as_str()) {
            let objectives: Vec<_> = graph
                .objectives
                .iter()
                .filter(|item| item.output == node.id)
                .map(|item| json!({"target":item.target,"loss":item.loss}))
                .collect();
            let rules: usize = node.draft_rules.values().map(Vec::len).sum();
            let output = node.output_name.as_ref().unwrap_or(&node.id);
            let observed = observed_outputs
                .and_then(|items| items.get(output))
                .filter(|metadata| metadata["shape"].is_array() && metadata["dtype"].is_string())
                .map(|metadata| json!({"shape":metadata["shape"],"dtype":metadata["dtype"]}));
            boundaries.push(json!({"node":node.id,"output":output,
                "ports":node.inputs,"objectives":objectives,"metrics":node.metrics,"supervision_count":rules,
                "coverage":connection_coverage(&node.id),"observed_tensor":observed,
                "semantics":node.semantics}));
        }
    }
    let inputs: Vec<_> = graph
        .nodes
        .iter()
        .filter(|node| {
            node.kind == "input"
                && (upstream.contains(node.id.as_str()) || affected.contains(node.id.as_str()))
        })
        .map(|node| {
            json!({"node":node.id,"ports":node.outputs,"data_binding_declared":graph.data.is_some(),
        "coverage":connection_coverage(&node.id)})
        })
        .collect();
    let touches = |value: &Value| value.as_str().is_some_and(|id| affected.contains(id));
    let current_checks: BTreeMap<_, _> = observed
        .as_ref()
        .and_then(|report| report["data"]["contract_review"].as_array())
        .into_iter()
        .flatten()
        .filter_map(|rule| Some((rule["id"].as_str()?, &rule["status"])))
        .collect();
    let contracts: Vec<_> = review.data["contract_review"].as_array().into_iter().flatten().filter(|row| {
        let check = &row["check"];
        touches(&row["node_id"]) || touches(&check["left"]["node"]) || touches(&check["right"]["node"])
            || check["nodes"].as_array().is_some_and(|items| items.iter().any(touches))
            || check["outputs"].as_array().is_some_and(|items| items.iter().any(touches))
    }).map(|row| json!({"id":row["id"],"mode":row["mode"],"phase":row["phase"],"node_id":row["node_id"],"port":row["port"],
        "status":row["id"].as_str().and_then(|id| current_checks.get(id).copied()).unwrap_or(&row["status"]),
        "source_record":row["evidence"]["record_id"],"check_kind":row["check"]["kind"]})).collect();
    Report::ok(
        "graph_impact",
        json!({"input_sha256":expected,"selection":selected,"calls":calls,
        "affected_nodes":affected_nodes,"inputs":inputs,"outputs":boundaries,"contracts":contracts,
        "observed_factories":factories,
        "coverage":if trace.is_empty() {"declared"} else {"current_draft_observation"},
        "truncated":clipped_defs || clipped_forward || clipped_backward}),
    )
}
