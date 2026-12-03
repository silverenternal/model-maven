use super::{runtime::write_state, *};

#[derive(Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub(crate) enum Operation {
    List,
    Save {
        base: String,
        title: String,
        operations: Vec<Value>,
    },
    Measure {
        id: String,
        capture: String,
        holdout: Option<Holdout>,
    },
    Apply {
        id: String,
        request_id: String,
    },
}

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Holdout {
    metric: String,
    direction: runtime::Direction,
    minimum_gain: f64,
}

#[derive(Clone, Deserialize, Serialize)]
struct Variant {
    id: String,
    base: String,
    title: String,
    operations: Vec<Value>,
    comparison: Option<Value>,
}

fn read_variants(storage: &Path) -> io::Result<Vec<Variant>> {
    read(&storage.join("variants.json"), STATE_LIMIT)?
        .map(|bytes| serde_json::from_slice(&bytes).map_err(invalid))
        .transpose()
        .map(Option::unwrap_or_default)
}

fn variant_result(data: Value) -> Report {
    Report::ok("workspace_variants", data)
}

fn held(code: &str, message: &str) -> Report {
    Report::error(
        "workspace_variants",
        code,
        message,
        "Review the current draft and repeat the comparison.",
    )
}

impl Workspace {
    pub(super) fn variants(&self, operation: Operation) -> io::Result<Report> {
        if matches!(&operation, Operation::List) {
            let variants = self
                .storage(false)?
                .map(|path| read_variants(&path))
                .transpose()?
                .unwrap_or_default();
            return Ok(variant_result(json!({"variants":variants})));
        }
        let storage = self.storage(true)?.expect("workspace storage initialized");
        match operation {
            Operation::List => unreachable!(),
            Operation::Save {
                base,
                title,
                operations,
            } => {
                let title = title.trim();
                if title.is_empty()
                    || title.len() > 160
                    || title.chars().any(char::is_control)
                    || operations.is_empty()
                {
                    return Err(invalid(
                        "Name the variant and specify at least one graph edit",
                    ));
                }
                let _guard = lock(&storage)?;
                let draft = self.load(Some(&storage), self.saved()?)?;
                if Self::revision(&draft) != base {
                    return Ok(held(
                        "WORKSPACE_REVISION_CONFLICT",
                        "The draft changed before saving the variant.",
                    ));
                }
                let preview = self.candidate(&draft.graph, &operations)?;
                if !preview.success() {
                    return Ok(preview);
                }
                let id = sha(&serde_json::to_vec(&(&base, title, &operations))?);
                let mut variants = read_variants(&storage)?;
                if let Some(existing) = variants.iter().find(|entry| entry.id == id) {
                    return Ok(variant_result(
                        json!({"variant":existing,"graph":preview.data["graph"]}),
                    ));
                }
                if variants.len() >= 32 {
                    return Err(invalid("The saved variant limit reached 32"));
                }
                let variant = Variant {
                    id,
                    base,
                    title: title.into(),
                    operations,
                    comparison: None,
                };
                variants.push(variant.clone());
                write_state(&storage.join("variants.json"), &json!(variants))?;
                Ok(variant_result(
                    json!({"variant":variant,"graph":preview.data["graph"]}),
                ))
            }
            Operation::Measure {
                id,
                capture,
                holdout,
            } => {
                let variant = read_variants(&storage)?
                    .into_iter()
                    .find(|entry| entry.id == id)
                    .ok_or_else(|| invalid("Select a saved variant"))?;
                let draft = self.load(Some(&storage), self.saved()?)?;
                if Self::revision(&draft) != variant.base {
                    return Ok(held(
                        "WORKSPACE_REVISION_CONFLICT",
                        "The variant belongs to another version of this draft.",
                    ));
                }
                let preview = self.candidate(&draft.graph, &variant.operations)?;
                if !preview.success() {
                    return Ok(preview);
                }
                let trial = draft.graph["training"].is_object()
                    && draft.graph["objectives"]
                        .as_array()
                        .is_some_and(|rows| !rows.is_empty());
                let candidate = Some(variant.operations.as_slice());
                let (left, right, gate) = if let Some(holdout) = holdout {
                    if !holdout.minimum_gain.is_finite() || holdout.minimum_gain < 0.0 {
                        return Err(invalid("The minimum gain must be a nonnegative number"));
                    }
                    let check = || runtime::Experiment::Holdout {
                        split: "test".into(),
                    };
                    let left = self.measure_experiment(
                        &variant.base,
                        &capture,
                        Vec::new(),
                        check(),
                        None,
                    )?;
                    let right = self.measure_experiment(
                        &variant.base,
                        &capture,
                        variant.operations.clone(),
                        check(),
                        None,
                    )?;
                    let gate = json!({"baseline":left.data["experiment_id"],"candidate":right.data["experiment_id"],
                        "metric":holdout.metric,"direction":holdout.direction,"minimum_gain":holdout.minimum_gain});
                    (left, right, Some(gate))
                } else {
                    (
                        self.probe(&variant.base, Some(&capture), trial, None, None)?,
                        self.probe(&variant.base, Some(&capture), trial, candidate, None)?,
                        None,
                    )
                };
                let matched = left.success()
                    && right.success()
                    && left.data["input_digest"].is_string()
                    && left.data["input_digest"] == right.data["input_digest"]
                    && left.data["environment"] == right.data["environment"];
                let mut comparison = json!({"baseline":left,"candidate":right,"capture":capture,"matched":matched,
                    "scope":if gate.is_some() {"test_holdout"} else if trial {"one_update"} else {"forward"},
                    "gate":gate});
                if matched && let Some(gate) = &gate {
                    let gates: [runtime::ComparisonGate; 1] =
                        serde_json::from_value(json!([gate]))?;
                    let verdict =
                        self.approve_comparisons(&variant.base, &variant.operations, &gates)?;
                    comparison["gate_ready"] = json!(verdict.success());
                    comparison["gate_result"] = verdict.data;
                }
                let _guard = lock(&storage)?;
                let mut variants = read_variants(&storage)?;
                let row = variants
                    .iter_mut()
                    .find(|entry| entry.id == id)
                    .ok_or_else(|| invalid("The variant was removed while measuring"))?;
                row.comparison = Some(comparison.clone());
                write_state(&storage.join("variants.json"), &json!(variants))?;
                Ok(variant_result(
                    json!({"comparison":comparison,"graph":preview.data["graph"]}),
                ))
            }
            Operation::Apply { id, request_id } => {
                let variant = read_variants(&storage)?
                    .into_iter()
                    .find(|entry| entry.id == id)
                    .ok_or_else(|| invalid("Select a saved variant"))?;
                let draft = self.load(Some(&storage), self.saved()?)?;
                if Self::revision(&draft) != variant.base {
                    return Ok(held(
                        "WORKSPACE_REVISION_CONFLICT",
                        "This variant is based on an earlier draft.",
                    ));
                }
                let comparison = variant
                    .comparison
                    .as_ref()
                    .filter(|row| row["matched"] == true)
                    .ok_or_else(|| {
                        invalid("Compare the exact variant on a captured input before applying it")
                    })?;
                let runtime = self.runtime_key()?;
                let current = ["baseline", "candidate"].into_iter().all(|name| {
                    let data = &comparison[name]["data"];
                    data["environment"] == runtime
                        && self.observed_factories_current(&data["observed_factories"])
                });
                if !current {
                    return Ok(held(
                        "WORKSPACE_COMPARISON_STALE",
                        "The runtime or an observed source changed.",
                    ));
                }
                if comparison["gate"].is_object() {
                    let gates: [runtime::ComparisonGate; 1] =
                        serde_json::from_value(json!([comparison["gate"]]))?;
                    let ready =
                        self.approve_comparisons(&variant.base, &variant.operations, &gates)?;
                    if !ready.success() {
                        return Ok(ready);
                    }
                }
                let preview = self.candidate(&draft.graph, &variant.operations)?;
                if !preview.success() {
                    return Ok(preview);
                }
                for graph in [&draft.graph, &preview.data["graph"]] {
                    for item in graph["contracts"]
                        .as_array()
                        .into_iter()
                        .flatten()
                        .filter(|item| item["mode"] == "required")
                    {
                        let citation = &item["evidence"]["citation"];
                        if citation.is_object()
                            && self.knowledge_path().is_none_or(|config| {
                                crate::ai::verify_citation(&config, citation).is_err()
                            })
                        {
                            return Ok(held(
                                "WORKSPACE_CONTRACT_SOURCE_STALE",
                                "A required evidence citation is no longer authorized.",
                            ));
                        }
                    }
                }
                self.edit(
                    &variant.base,
                    request_id,
                    Edit::Operations(variant.operations),
                )
            }
        }
    }
}
