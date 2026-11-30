//! User-approved graph invariants. The graph remains the authority for edits.
use super::{Graph, Node, Shape, csv_field_dtype, csv_objective_field, identifier, json};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::{BTreeMap, HashSet};

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Contract {
    id: String,
    mode: Mode,
    rule: Rule,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    evidence: Option<Evidence>,
}

#[derive(Clone, Copy, Deserialize, Serialize, PartialEq)]
#[serde(rename_all = "snake_case")]
enum Mode {
    Required,
    Advisory,
}

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct Evidence {
    snapshot_id: String,
    record_id: String,
    source_revision: String,
    span_sha256: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    publication_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    request_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    citation: Option<Value>,
}

impl Evidence {
    fn valid(&self) -> bool {
        let identifier = |value: &str| {
            !value.is_empty() && value.len() <= 512 && !value.chars().any(char::is_control)
        };
        let hex = |value: &str, len| {
            value.len() == len
                && value
                    .bytes()
                    .all(|byte| byte.is_ascii_digit() || matches!(byte, b'a'..=b'f'))
        };
        identifier(&self.snapshot_id)
            && identifier(&self.record_id)
            && identifier(&self.source_revision)
            && hex(&self.span_sha256, 64)
            && self.request_id.is_some() == self.publication_id.is_some()
            && self.request_id.as_ref().is_none_or(|id| hex(id, 32))
            && self.publication_id.as_ref().is_none_or(|id| hex(id, 32))
            && self.citation.as_ref().is_none_or(|citation| {
                citation["snapshot_id"] == self.snapshot_id
                    && citation["record_id"] == self.record_id
                    && citation["source_revision"] == self.source_revision
                    && citation["span_sha256"] == self.span_sha256
                    && crate::ai::valid_citation(citation)
            })
    }
}

#[derive(Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
enum Direction {
    Input,
    Output,
}

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub(super) struct PortRef {
    node: String,
    port: String,
    direction: Direction,
}

impl PortRef {
    fn valid(&self) -> bool {
        identifier(&self.node) && identifier(&self.port)
    }

    fn resolve<'a>(&self, nodes: &BTreeMap<String, &'a Node>) -> Option<&'a Node> {
        let node = *nodes.get(&self.node)?;
        let ports = match self.direction {
            Direction::Input => &node.inputs,
            Direction::Output => &node.outputs,
        };
        ports.contains(&self.port).then_some(node)
    }

    fn shape<'a>(&self, shapes: &'a PortShapes<'_>) -> Option<&'a Shape> {
        let map = match self.direction {
            Direction::Input => shapes.input,
            Direction::Output => shapes.output,
        };
        map.get(&(self.node.clone(), self.port.clone()))?.as_ref()
    }

    fn key(&self) -> (&str, &str, &str) {
        let direction = match self.direction {
            Direction::Input => "input",
            Direction::Output => "output",
        };
        (&self.node, &self.port, direction)
    }
}

#[derive(Deserialize, Serialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
enum Rule {
    SharedDefinition {
        nodes: Vec<String>,
    },
    AxisSize {
        port: PortRef,
        axis: u8,
        size: u64,
    },
    EqualAxis {
        left: PortRef,
        left_axis: u8,
        right: PortRef,
        right_axis: u8,
    },
    TargetDtype {
        output: String,
        target: String,
        dtype: String,
    },
    Supervision {
        port: PortRef,
        rule_kind: String,
        rule_mode: String,
    },
    MaskedPadding {
        padding: BTreeMap<String, String>,
        outputs: Vec<String>,
        fill: f64,
        atol: f64,
    },
}

pub(super) fn valid_set(contracts: &[Contract]) -> bool {
    let mut ids = HashSet::new();
    contracts.len() <= 64
        && contracts.iter().all(|item| {
            identifier(&item.id)
                && ids.insert(item.id.as_str())
                && item.evidence.as_ref().is_none_or(Evidence::valid)
                && match &item.rule {
                    Rule::SharedDefinition { nodes } => {
                        (2..=32).contains(&nodes.len())
                            && nodes.iter().all(|id| identifier(id))
                            && nodes.iter().collect::<HashSet<_>>().len() == nodes.len()
                    }
                    Rule::AxisSize { port, axis, size } => {
                        port.valid() && *axis < 16 && (1..=1_000_000_000_000).contains(size)
                    }
                    Rule::EqualAxis {
                        left,
                        left_axis,
                        right,
                        right_axis,
                    } => {
                        left.valid()
                            && right.valid()
                            && *left_axis < 16
                            && *right_axis < 16
                            && (left.key(), left_axis) != (right.key(), right_axis)
                    }
                    Rule::TargetDtype {
                        output,
                        target,
                        dtype,
                    } => {
                        identifier(output)
                            && identifier(target)
                            && super::python_identifier(dtype)
                            && dtype.is_ascii()
                            && dtype.len() <= 64
                    }
                    Rule::Supervision {
                        port,
                        rule_kind,
                        rule_mode,
                    } => {
                        port.valid()
                            && matches!(port.direction, Direction::Input)
                            && matches!(rule_kind.as_str(), "finite" | "range")
                            && matches!(rule_mode.as_str(), "observe" | "require")
                    }
                    Rule::MaskedPadding {
                        padding,
                        outputs,
                        fill,
                        atol,
                    } => {
                        (1..=8).contains(&padding.len())
                            && (1..=8).contains(&outputs.len())
                            && padding.iter().all(|(input, mask)| {
                                input != mask
                                    && identifier(input)
                                    && identifier(mask)
                                    && !padding.contains_key(mask)
                            })
                            && outputs.iter().all(|output| identifier(output))
                            && outputs.iter().collect::<HashSet<_>>().len() == outputs.len()
                            && *fill != 0.0
                            && fill.is_finite()
                            && atol.is_finite()
                            && *atol >= 0.0
                            && item
                                .evidence
                                .as_ref()
                                .is_none_or(|evidence| evidence.citation.is_some())
                    }
                }
        })
}

type ShapeMap = BTreeMap<(String, String), Option<Shape>>;
pub(super) struct PortShapes<'a> {
    pub(super) input: &'a ShapeMap,
    pub(super) output: &'a ShapeMap,
}

fn result(
    contract: &Contract,
    node: &str,
    port: Option<&str>,
    status: &str,
    phase: &str,
    expected: Value,
    actual: Value,
) -> Value {
    json!({
        "id":contract.id, "mode":contract.mode, "node_id":node, "port":port,
        "status":status, "phase":phase, "expected":expected, "actual":actual,
        "check":contract.rule, "evidence":contract.evidence,
    })
}

fn normalize_dtype(name: &str) -> &str {
    match name {
        "long" => "int64",
        "int" => "int32",
        "short" => "int16",
        "float" => "float32",
        "double" => "float64",
        "half" => "float16",
        other => other,
    }
}

impl Contract {
    fn check(
        &self,
        graph: &Graph,
        nodes: &BTreeMap<String, &Node>,
        shapes: &PortShapes<'_>,
    ) -> Value {
        match &self.rule {
            Rule::SharedDefinition { nodes: calls } => {
                let definitions: Vec<_> = calls
                    .iter()
                    .map(|node| {
                        nodes
                            .get(node)
                            .filter(|node| node.kind == "call")
                            .and_then(|node| node.definition.as_deref())
                    })
                    .collect();
                let problem = definitions
                    .iter()
                    .position(|definition| definition.is_none() || definition != &definitions[0]);
                result(
                    self,
                    &calls[problem.unwrap_or(0)],
                    None,
                    if problem.is_none() {
                        "passed"
                    } else {
                        "violated"
                    },
                    "plan",
                    json!({"shared_calls":calls}),
                    json!(definitions),
                )
            }
            Rule::AxisSize { port, axis, size } => {
                let shape = port.shape(shapes);
                let actual = shape
                    .and_then(|shape| shape.get(*axis as usize))
                    .copied()
                    .flatten();
                let status = if port.resolve(nodes).is_none()
                    || shape.is_some_and(|shape| shape.len() <= *axis as usize)
                    || actual.is_some_and(|value| value != *size)
                {
                    "violated"
                } else {
                    "pending"
                };
                result(
                    self,
                    &port.node,
                    Some(&port.port),
                    status,
                    "forward",
                    json!(size),
                    json!(actual),
                )
            }
            Rule::EqualAxis {
                left,
                left_axis,
                right,
                right_axis,
            } => {
                let shape_left = left.shape(shapes);
                let shape_right = right.shape(shapes);
                let left_value = shape_left
                    .and_then(|shape| shape.get(*left_axis as usize))
                    .copied()
                    .flatten();
                let right_value = shape_right
                    .and_then(|shape| shape.get(*right_axis as usize))
                    .copied()
                    .flatten();
                let broken_left = left.resolve(nodes).is_none()
                    || shape_left.is_some_and(|shape| shape.len() <= *left_axis as usize);
                let broken_right = right.resolve(nodes).is_none()
                    || shape_right.is_some_and(|shape| shape.len() <= *right_axis as usize);
                let status = if broken_left
                    || broken_right
                    || left_value.zip(right_value).is_some_and(|(a, b)| a != b)
                {
                    "violated"
                } else {
                    "pending"
                };
                let port = if broken_left { left } else { right };
                result(
                    self,
                    &port.node,
                    Some(&port.port),
                    status,
                    "forward",
                    json!(left_value),
                    json!(right_value),
                )
            }
            Rule::TargetDtype {
                output,
                target,
                dtype,
            } => {
                let objective = graph
                    .objectives
                    .iter()
                    .find(|item| item.output == *output && item.target == *target);
                let actual = graph
                    .data
                    .as_ref()
                    .filter(|data| data.factory == "model_csv:batch")
                    .and_then(|data| {
                        objective.and_then(|objective| csv_objective_field(graph, objective, data))
                    })
                    .and_then(csv_field_dtype);
                let node = nodes.get(output);
                let status = if objective.is_none()
                    || actual.is_some_and(|name| normalize_dtype(name) != normalize_dtype(dtype))
                {
                    "violated"
                } else {
                    "pending"
                };
                result(
                    self,
                    output,
                    node.and_then(|node| node.inputs.first().map(String::as_str)),
                    status,
                    "training",
                    json!(dtype),
                    json!(actual),
                )
            }
            Rule::Supervision {
                port,
                rule_kind,
                rule_mode,
            } => {
                let covered = port.resolve(nodes).is_some_and(|node| {
                    node.kind == "output"
                        && node.semantics.contains_key(&port.port)
                        && node.draft_rules.get(&port.port).is_some_and(|rules| {
                            rules
                                .iter()
                                .any(|rule| rule.kind == *rule_kind && rule.mode == *rule_mode)
                        })
                });
                result(
                    self,
                    &port.node,
                    Some(&port.port),
                    if covered { "pending" } else { "violated" },
                    "training",
                    json!({"kind":rule_kind,"mode":rule_mode}),
                    json!(covered),
                )
            }
            Rule::MaskedPadding {
                padding,
                outputs,
                fill,
                atol,
            } => {
                let is_kind =
                    |name: &str, kind: &str| nodes.get(name).is_some_and(|node| node.kind == kind);
                let bad = padding
                    .iter()
                    .find_map(|(input, mask)| {
                        if !is_kind(input, "input") {
                            Some(input)
                        } else if !is_kind(mask, "input") {
                            Some(mask)
                        } else {
                            None
                        }
                    })
                    .or_else(|| outputs.iter().find(|output| !is_kind(output, "output")));
                let mut review = result(
                    self,
                    bad.unwrap_or(&outputs[0]),
                    None,
                    if bad.is_some() { "violated" } else { "pending" },
                    "captured_forward",
                    json!(outputs),
                    json!(null),
                );
                if bad.is_none() {
                    let names: Vec<_> = outputs
                        .iter()
                        .map(|id| nodes[id].output_name.as_ref().unwrap_or(id))
                        .collect();
                    review["runtime_check"] = json!({"kind":"masked_padding","padding":padding,"outputs":names,"fill":fill,"atol":atol});
                }
                review
            }
        }
    }
}

pub(super) fn behavior_sources(graph: &Graph) -> impl Iterator<Item = Option<&Value>> {
    graph
        .contracts
        .iter()
        .filter(|item| {
            item.mode == Mode::Required && matches!(item.rule, Rule::MaskedPadding { .. })
        })
        .map(|item| {
            item.evidence
                .as_ref()
                .and_then(|evidence| evidence.citation.as_ref())
        })
}

pub(super) fn review(
    graph: &Graph,
    nodes: &BTreeMap<String, &Node>,
    shapes: PortShapes<'_>,
) -> Vec<Value> {
    let mut reviews: Vec<_> = graph
        .contracts
        .iter()
        .map(|item| item.check(graph, nodes, &shapes))
        .collect();
    check_conflicts(&graph.contracts, &mut reviews);
    reviews
}

type AxisKey<'a> = ((&'a str, &'a str, &'a str), u8);

fn check_conflicts(contracts: &[Contract], reviews: &mut [Value]) {
    let mut linked = BTreeMap::<AxisKey<'_>, Vec<AxisKey<'_>>>::new();
    for contract in contracts.iter().filter(|item| item.mode == Mode::Required) {
        if let Rule::EqualAxis {
            left,
            left_axis,
            right,
            right_axis,
        } = &contract.rule
        {
            let a = (left.key(), *left_axis);
            let b = (right.key(), *right_axis);
            linked.entry(a).or_default().push(b);
            linked.entry(b).or_default().push(a);
        }
    }
    let mut sizes = BTreeMap::new();
    let mut dtypes = BTreeMap::new();
    for (contract, review) in contracts.iter().zip(reviews) {
        if contract.mode != Mode::Required || review["status"] == "violated" {
            continue;
        }
        let conflict = match &contract.rule {
            Rule::AxisSize { port, axis, size } => {
                let key = (port.key(), *axis);
                let mut pending = vec![key];
                let mut connected = HashSet::new();
                while let Some(key) = pending.pop() {
                    if connected.insert(key) {
                        pending.extend(linked.get(&key).into_iter().flatten().copied());
                    }
                }
                let canonical = connected.into_iter().min().unwrap_or(key);
                let (other, value) = sizes.entry(canonical).or_insert((&contract.id, *size));
                (*value != *size).then(|| json!({"contract_id":other,"size":value}))
            }
            Rule::TargetDtype {
                output,
                target,
                dtype,
            } => {
                let expected = normalize_dtype(dtype);
                let (other, value) = dtypes
                    .entry((output, target))
                    .or_insert((&contract.id, expected));
                (*value != expected).then(|| json!({"contract_id":other,"dtype":value}))
            }
            _ => None,
        };
        if let Some(conflict) = conflict {
            review["status"] = json!("violated");
            review["phase"] = json!("plan");
            review["actual"] = conflict;
        }
    }
}

pub(super) fn first_required_violation(reviews: &[Value]) -> Option<&Value> {
    reviews
        .iter()
        .find(|item| item["mode"] == "required" && item["status"] == "violated")
}

pub(super) fn observed_ports(graph: &Graph) -> HashSet<(&str, &str, &str)> {
    graph
        .contracts
        .iter()
        .flat_map(|contract| match &contract.rule {
            Rule::AxisSize { port, .. } => [Some(port.key()), None],
            Rule::EqualAxis { left, right, .. } => [Some(left.key()), Some(right.key())],
            _ => [None, None],
        })
        .flatten()
        .collect()
}

pub(super) fn runtime_values(graph: &Graph) -> Vec<Value> {
    graph
        .contracts
        .iter()
        .filter_map(|contract| {
            let mut value = json!({"id":contract.id,"mode":contract.mode,"rule":contract.rule});
            match &contract.rule {
                Rule::SharedDefinition { .. } | Rule::MaskedPadding { .. } => return None,
                Rule::AxisSize { .. } | Rule::EqualAxis { .. } => (),
                Rule::TargetDtype { output, .. } => {
                    if let Some(node) = graph.nodes.iter().find(|node| node.id == *output) {
                        value["boundary_port"] = json!(node.inputs.first());
                        value["output_name"] = json!(node.output_name.as_ref().unwrap_or(&node.id));
                    }
                }
                Rule::Supervision {
                    port,
                    rule_kind,
                    rule_mode,
                } => {
                    let Some(node) = graph.nodes.iter().find(|node| node.id == port.node) else {
                        return None;
                    };
                    let Some(rules) = node.draft_rules.get(&port.port) else {
                        return None;
                    };
                    let checks: Vec<_> = rules
                        .iter()
                        .filter(|item| item.kind == *rule_kind && item.mode == *rule_mode)
                        .collect();
                    if checks.is_empty() {
                        return None;
                    }
                    value["output_name"] = json!(node.output_name.as_ref().unwrap_or(&node.id));
                    value["supervision"] = json!(checks);
                }
            }
            Some(value)
        })
        .collect()
}
