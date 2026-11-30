//! Stable fingerprints for the observed facts that a modeling step depends on.
use super::{LIMIT, Scope, Step, valid_steps};
use serde::Deserialize;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::{
    collections::{BTreeMap, HashSet},
    io::{self, Read},
};

pub(super) const SCHEME: &str = "task-facts-v1";

#[derive(Clone, Debug, serde::Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub(super) enum Direction {
    Input,
    Output,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Material {
    graph: Value,
    #[serde(default)]
    conditions: Value,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Request {
    graph: Value,
    #[serde(default)]
    conditions: Value,
    steps: Vec<Step>,
}

fn items(value: &Value) -> impl Iterator<Item = &Value> {
    value.as_array().into_iter().flatten()
}

fn named<'a>(value: &'a Value, id: &str) -> Option<&'a Value> {
    items(value).find(|item| item["id"] == id)
}

impl Material {
    pub(super) fn decision_dependencies(
        &self,
        scopes: &[Scope],
        protected: &[String],
    ) -> Option<Value> {
        let reads = scopes
            .iter()
            .map(|scope| self.fact(scope))
            .collect::<Option<Vec<_>>>()?;
        let mut contracts = BTreeMap::new();
        for id in protected {
            contracts.insert(id, named(&self.graph["contracts"], id)?);
        }
        Some(json!({"reads":reads,"protected":contracts}))
    }

    fn definitions(&self, id: &str) -> Option<BTreeMap<String, &Value>> {
        let mut pending = vec![id];
        let mut definitions = BTreeMap::new();
        while let Some(id) = pending.pop() {
            if definitions.contains_key(id) {
                continue;
            }
            let value = named(&self.graph["definitions"], id)?;
            pending.extend(items(&value["children"]).filter_map(Value::as_str));
            definitions.insert(id.to_owned(), value);
        }
        Some(definitions)
    }

    fn node(&self, id: &str) -> Option<Value> {
        let node = named(&self.graph["nodes"], id)?;
        let edges: Vec<_> = items(&self.graph["edges"])
            .filter(|edge| edge["from"]["node"] == id || edge["to"]["node"] == id)
            .collect();
        let definitions = if let Some(reference) = node["definition"].as_str() {
            Some(self.definitions(reference)?)
        } else {
            None
        };
        Some(json!({"node":node,"edges":edges,"definitions":definitions}))
    }

    fn port(&self, id: &str, port: &str, direction: &Direction) -> Option<Value> {
        let node = named(&self.graph["nodes"], id)?;
        let (ports, shapes, dtypes, endpoint) = match direction {
            Direction::Input => ("inputs", "input_shapes", "input_dtypes", "to"),
            Direction::Output => ("outputs", "output_shapes", "output_dtypes", "from"),
        };
        let index = items(&node[ports]).position(|candidate| candidate == port)?;
        let edges: Vec<_> = items(&self.graph["edges"])
            .filter(|edge| edge[endpoint]["node"] == id && edge[endpoint]["port"] == port)
            .collect();
        let definitions = if let Some(reference) = node["definition"].as_str() {
            Some(self.definitions(reference)?)
        } else {
            None
        };
        Some(
            json!({"index":index,"shape":node[shapes][port],"dtype":node[dtypes][port],
            "edges":edges,"definitions":definitions,"semantics":node["semantics"][port],
            "rules":node["draft_rules"][port]}),
        )
    }

    fn binding(&self, group: &str, id: &str) -> Option<Value> {
        let value = self.conditions.get(group)?.get(id)?;
        (!value.is_null()).then(|| value.clone())
    }

    fn fact(&self, scope: &Scope) -> Option<Value> {
        match scope {
            Scope::Node { id } => self.node(id),
            Scope::Port {
                node,
                port,
                direction,
            } => self.port(node, port, direction),
            Scope::Definition { id } => Some(json!(self.definitions(id)?)),
            Scope::Data => {
                Some(json!({"binding":self.graph["data"],"local":self.conditions["data"]}))
            }
            Scope::Training => Some(json!({"settings":self.graph["training"],
                "objectives":self.graph["objectives"],"supervision":self.graph["supervision"]})),
            Scope::Contracts => Some(self.graph["contracts"].clone()),
            Scope::Source { id } => self.binding("sources", id),
            Scope::Batch { id } => self.binding("batches", id),
            Scope::Candidate { id } => self.binding("candidates", id),
            Scope::Run { id } => self.binding("runs", id),
            Scope::Project => Some(self.conditions["project"].clone()),
            Scope::Runtime => Some(self.conditions["runtime"].clone()),
            Scope::Evidence => Some(self.conditions["evidence"].clone()),
        }
    }

    pub(super) fn valid(&self) -> bool {
        self.graph.is_object() && (self.conditions.is_null() || self.conditions.is_object())
    }

    pub(super) fn fingerprints(&self, steps: &[Step]) -> Value {
        let mut hashes = BTreeMap::new();
        let mut missing = BTreeMap::new();
        for step in steps {
            let Some(id) = step.id.as_deref() else {
                continue;
            };
            let facts: Vec<_> = step.scope.iter().map(|scope| self.fact(scope)).collect();
            let absent: Vec<_> = step
                .scope
                .iter()
                .zip(&facts)
                .filter_map(|(scope, value)| value.is_none().then_some(scope))
                .collect();
            let dependencies = step
                .depends_on
                .iter()
                .map(|prior| hashes.get(prior.as_str()).cloned())
                .collect::<Option<Vec<_>>>();
            if !absent.is_empty() || dependencies.is_none() {
                let blocked: HashSet<_> = step
                    .depends_on
                    .iter()
                    .filter(|id| !hashes.contains_key(id.as_str()))
                    .collect();
                let mut blocked: Vec<_> = blocked.into_iter().collect();
                blocked.sort_unstable();
                missing.insert(id, json!({"scopes":absent,"dependencies":blocked}));
                continue;
            }
            let scoped = (!step.scope.is_empty()).then_some(facts);
            let value = json!([
                "model-maven-task-facts-v1",
                step,
                dependencies,
                scoped,
                step.scope.is_empty().then_some(&self.graph)
            ]);
            hashes.insert(
                id,
                format!("{:x}", Sha256::digest(value.to_string().as_bytes())),
            );
        }
        json!({"status":"ready","scheme":SCHEME,"fingerprints":hashes,"missing":missing})
    }
}

pub(super) fn command() -> Value {
    let mut bytes = Vec::new();
    if io::stdin().take(LIMIT + 1).read_to_end(&mut bytes).is_err() || bytes.len() as u64 > LIMIT {
        return json!({"status":"invalid_facts"});
    }
    match serde_json::from_slice::<Request>(&bytes) {
        Ok(Request {
            graph,
            conditions,
            steps,
        }) if valid_steps(&steps) => {
            let material = Material { graph, conditions };
            if material.valid() {
                material.fingerprints(&steps)
            } else {
                json!({"status":"invalid_facts"})
            }
        }
        _ => json!({"status":"invalid_facts"}),
    }
}
