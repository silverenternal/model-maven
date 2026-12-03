//! Record what a trial measured and describe an anchored graph without node names.
use serde_json::{Value, json};
use std::cell::RefCell;
use std::collections::{HashMap, HashSet};

use super::{digest, label, valid_digest};

fn items(value: &Value) -> impl Iterator<Item = &Value> {
    value.as_array().into_iter().flatten()
}

struct Slice<'a> {
    nodes: HashMap<&'a str, &'a Value>,
    definitions: HashMap<&'a str, &'a Value>,
    definition_keys: RefCell<HashMap<&'a str, String>>,
    parents: HashMap<(&'a str, &'a str), (&'a str, &'a str)>,
    anchor_definition: Option<&'a str>,
    anchor: &'a str,
}

impl<'a> Slice<'a> {
    fn definition(&self, id: &'a str, depth: usize) -> Option<String> {
        if depth > 16 {
            return None;
        }
        if let Some(key) = self.definition_keys.borrow().get(id) {
            return Some(key.clone());
        }
        let value = self.definitions.get(id)?;
        let children = items(&value["children"])
            .map(|child| self.definition(child.as_str()?, depth + 1))
            .collect::<Option<Vec<_>>>()?;
        let key = digest(&json!([value["factory"], value["params"], children]));
        self.definition_keys.borrow_mut().insert(id, key.clone());
        Some(key)
    }

    fn signature(
        &self,
        id: &'a str,
        cache: &mut HashMap<&'a str, (String, bool)>,
        pending: &mut HashSet<&'a str>,
    ) -> Option<(String, bool)> {
        if let Some(value) = cache.get(id) {
            return Some(value.clone());
        }
        if cache.len() + pending.len() >= 128 || !pending.insert(id) {
            return None;
        }
        let node = self.nodes.get(id)?;
        let shared = self.anchor_definition.is_some()
            && node["definition"].as_str() == self.anchor_definition;
        let mut touches_anchor = shared || id == self.anchor;
        let mut incoming = Vec::new();
        for port in items(&node["inputs"]) {
            let port = port.as_str()?;
            if let Some(&(source, from)) = self.parents.get(&(id, port)) {
                let (key, upstream) = self.signature(source, cache, pending)?;
                let index = items(&self.nodes.get(source)?["outputs"])
                    .position(|value| value.as_str() == Some(from))?;
                touches_anchor |= upstream;
                incoming.push(json!([key, index]));
            } else {
                incoming.push(Value::Null);
            }
        }
        let port_signatures = |ports: &str, shape: &str, dtype: &str| {
            items(&node[ports])
                .filter_map(Value::as_str)
                .map(|port| {
                    json!([
                        node[shape][port],
                        node[dtype][port],
                        node["semantics"][port]
                    ])
                })
                .collect::<Vec<_>>()
        };
        let definition = match node["definition"].as_str() {
            Some(id) => Some(self.definition(id, 0)?),
            None => None,
        };
        let result = (
            digest(&json!([
                node["kind"],
                definition,
                node["axis"],
                node["axes"],
                node["width"],
                shared,
                port_signatures("inputs", "input_shapes", "input_dtypes"),
                port_signatures("outputs", "output_shapes", "output_dtypes"),
                incoming
            ])),
            touches_anchor,
        );
        pending.remove(id);
        cache.insert(id, result.clone());
        Some(result)
    }
}

/// A selected definition and its shared calls, input ancestry, and protected
/// output paths. Independent outputs and unmarked monitoring branches are excluded.
pub(super) fn local_key(graph: &Value, anchor: &str) -> Option<String> {
    let index = |field: &str| {
        items(&graph[field])
            .map(|value| Some((value["id"].as_str()?, value)))
            .collect::<Option<HashMap<_, _>>>()
    };
    let nodes = index("nodes")?;
    let definitions = index("definitions")?;
    let selected = nodes.get_key_value(anchor)?;
    let parents = items(&graph["edges"])
        .map(|edge| {
            Some((
                (edge["to"]["node"].as_str()?, edge["to"]["port"].as_str()?),
                (
                    edge["from"]["node"].as_str()?,
                    edge["from"]["port"].as_str()?,
                ),
            ))
        })
        .collect::<Option<HashMap<_, _>>>()?;
    if nodes.len() > 512 || definitions.len() > 512 || parents.len() > 2048 {
        return None;
    }
    let slice = Slice {
        anchor: selected.0,
        anchor_definition: selected.1["definition"].as_str(),
        nodes,
        definitions,
        definition_keys: RefCell::default(),
        parents,
    };
    let mut cache = HashMap::new();
    let mut pending = HashSet::new();
    let mut calls = Vec::new();
    let mut downstream = Vec::new();
    for (&id, node) in &slice.nodes {
        if id == anchor
            || slice.anchor_definition.is_some()
                && node["definition"].as_str() == slice.anchor_definition
        {
            calls.push(slice.signature(id, &mut cache, &mut pending)?.0);
            downstream.push(id);
        }
    }
    let mut outgoing = HashMap::<_, Vec<_>>::new();
    for ((sink, _), (source, _)) in &slice.parents {
        outgoing.entry(*source).or_default().push(*sink);
    }
    let mut affected = HashSet::new();
    while let Some(id) = downstream.pop() {
        if affected.insert(id) {
            if let Some(children) = outgoing.get(id) {
                downstream.extend(children);
            }
        }
    }
    let mut outputs = Vec::new();
    for (&id, node) in &slice.nodes {
        if node["kind"] != "output" || !affected.contains(id) {
            continue;
        }
        let objectives: Vec<_> = items(&graph["objectives"])
            .filter(|objective| objective["output"] == id)
            .map(|objective| {
                let target = objective["target"].as_str().unwrap_or_default();
                let fields = &graph["data"]["params"]["targets"];
                let binding = fields
                    .get(target)
                    .or_else(|| fields.get("$tensor"))
                    .unwrap_or(fields);
                json!([
                    objective["loss"],
                    objective["loss_params"],
                    binding["dtype"],
                    binding["shape"]
                ])
            })
            .collect();
        let rules: Vec<_> = items(&graph["contracts"])
            .filter(|contract| {
                contract["rule"]["output"] == id || contract["rule"]["port"]["node"] == id
            })
            .map(|contract| {
                let rule = &contract["rule"];
                json!([
                    contract["mode"],
                    rule["kind"],
                    rule["dtype"],
                    rule["axis"],
                    rule["size"],
                    rule["rule_kind"],
                    rule["rule_mode"]
                ])
            })
            .collect();
        if id != anchor
            && objectives.is_empty()
            && rules.is_empty()
            && node["semantics"].is_null()
            && items(&node["metrics"]).next().is_none()
        {
            continue;
        }
        let (key, affected) = slice.signature(id, &mut cache, &mut pending)?;
        if affected {
            let metric_kinds: Vec<_> = items(&node["metrics"])
                .map(|metric| &metric["kind"])
                .collect();
            let mut requirements: Vec<_> = rules.iter().map(digest).collect();
            requirements.sort_unstable();
            outputs.push(digest(&json!([
                key,
                objectives,
                requirements,
                metric_kinds,
                node["draft_rules"]
            ])))
        }
    }
    calls.sort_unstable();
    outputs.sort_unstable();
    let endpoint = |port: &Value| -> Option<Value> {
        let node = port["node"].as_str()?;
        let direction = port["direction"].as_str()?;
        let field = if direction == "input" {
            "inputs"
        } else {
            "outputs"
        };
        let index = items(&slice.nodes.get(node)?[field]).position(|name| name == &port["port"])?;
        Some(json!([&cache.get(node)?.0, direction, index]))
    };
    let mut invariants = Vec::new();
    for contract in items(&graph["contracts"]) {
        let rule = &contract["rule"];
        let binding = match rule["kind"].as_str()? {
            "shared_definition" => {
                let mut signatures = items(&rule["nodes"])
                    .map(|node| cache.get(node.as_str()?).map(|entry| &entry.0))
                    .collect::<Option<Vec<_>>>();
                signatures.as_mut().map(|keys| {
                    keys.sort_unstable();
                    json!(keys)
                })
            }
            "equal_axis" => match (endpoint(&rule["left"]), endpoint(&rule["right"])) {
                (Some(left), Some(right)) => {
                    let mut sides = [
                        json!([left, rule["left_axis"]]),
                        json!([right, rule["right_axis"]]),
                    ];
                    sides.sort_by_key(digest);
                    Some(json!(sides))
                }
                _ => None,
            },
            "axis_size" | "supervision" => endpoint(&rule["port"]).map(|port| {
                json!([
                    port,
                    rule["axis"],
                    rule["size"],
                    rule["rule_kind"],
                    rule["rule_mode"]
                ])
            }),
            "target_dtype" => rule["output"]
                .as_str()
                .and_then(|node| cache.get(node))
                .map(|node| json!([node.0, rule["dtype"]])),
            _ => None,
        };
        if let Some(binding) = binding {
            invariants.push(digest(&json!([rule["kind"], contract["mode"], binding])));
        }
    }
    invariants.sort_unstable();
    Some(digest(&json!([
        "local-behavior-v1",
        calls,
        outputs,
        invariants
    ])))
}

pub(super) fn comparable(left: &Value, right: &Value) -> Option<Value> {
    let one = &left["heldout_evaluation"];
    let two = &right["heldout_evaluation"];
    if left["draft_graph_sha256"] == right["draft_graph_sha256"]
        || left["draft_config_revision"] != right["draft_config_revision"]
        || left["runtime"] != right["runtime"]
        || right["preview_scope"] != "fresh-worker-graph-draft"
        || right["weights_loaded"] != false
        || !valid_digest(&right["draft_graph_sha256"])
        || !valid_digest(&right["draft_source_sha256"])
        || [left, right].into_iter().any(|run| {
            !run["optimizer_updates"]
                .as_u64()
                .is_some_and(|n| (1..=5).contains(&n))
                || run["checkpoint_saved"] != false
                || run["preflight"]["forward_execution"] != "executed"
                || run["batch_snapshot"]["status"] != "replayed"
                || items(&run["contract_review"])
                    .any(|rule| rule["mode"] == "required" && rule["status"] != "passed")
        })
        || left["initialization_seed_decimal"]
            .as_str()?
            .parse::<u64>()
            .is_err()
        || left["initialization_seed_decimal"] != right["initialization_seed_decimal"]
    {
        return None;
    }
    for key in ["batch_content", "training_targets"] {
        if !valid_digest(&left[key]["digest"]) || left[key]["digest"] != right[key]["digest"] {
            return None;
        }
    }
    for key in [
        "split",
        "scope",
        "scheme",
        "corpus_sha256",
        "batch_sha256",
        "max_samples",
        "sample_count",
        "split_seed",
        "split_weights",
        "optimizer_updates",
        "training_profile_sha256",
        "metric_specs",
    ] {
        if one[key].is_null() || one[key] != two[key] {
            return None;
        }
    }
    if !matches!(
        one["scope"].as_str(),
        Some("one_heldout_batch_after_one_update" | "one_heldout_batch_after_diagnostic_updates")
    ) || left["optimizer_updates"] != one["optimizer_updates"]
        || right["optimizer_updates"] != two["optimizer_updates"]
        || !valid_digest(&one["corpus_sha256"])
        || !valid_digest(&one["batch_sha256"])
        || one["sample_count"].as_u64()? == 0
    {
        return None;
    }
    let left_metrics = one["metrics"].as_object()?;
    let right_metrics = two["metrics"].as_object()?;
    if left_metrics.is_empty() || left_metrics.keys().ne(right_metrics.keys()) {
        return None;
    }
    let deltas: Vec<_> = left_metrics
        .iter()
        .take(8)
        .map(|(name, value)| {
            let other = right_metrics.get(name)?.as_f64()?;
            Some(json!([
                name,
                value.as_f64()?,
                other,
                value.as_f64()? - other
            ]))
        })
        .collect::<Option<_>>()?;
    Some(
        json!({"split":one["split"],"samples":one["sample_count"],"budget":one["max_samples"],
        "corpus":one["corpus_sha256"],"batch":one["batch_sha256"],"peer_receipt":digest(right),
        "seed":left["initialization_seed_decimal"],"scores":deltas}),
    )
}

pub(super) fn observations(run: &Value, comparison: Option<Value>) -> Value {
    let coverage: Vec<_> = items(&run["contract_review"])
        .take(16)
        .filter_map(|rule| {
            Some(json!([
                label(&rule["id"], 64)?,
                label(&rule["phase"], 16)?,
                label(&rule["status"], 16)?
            ]))
        })
        .collect();
    let batch = &run["batch_content"]["digest"];
    let targets = &run["training_targets"]["digest"];
    let heldout = &run["heldout_evaluation"];
    let cohort = (valid_digest(&heldout["corpus_sha256"])
        && valid_digest(&heldout["batch_sha256"])
        && matches!(heldout["split"].as_str(), Some("val" | "test")))
    .then(|| {
        digest(&json!([
            heldout["corpus_sha256"],
            heldout["batch_sha256"],
            heldout["split"],
            heldout["split_seed"],
            heldout["split_weights"],
            heldout["sample_count"]
        ]))
    });
    let mut result = json!({"batch":valid_digest(batch).then_some(batch), "target":valid_digest(targets).then_some(targets),
        "coverage":coverage,"updates":run["optimizer_updates"].as_u64().filter(|count| *count <= 5),
        "comparison":comparison});
    if let Some(cohort) = cohort {
        result["heldout_cohort"] = json!(cohort);
    }
    result
}
