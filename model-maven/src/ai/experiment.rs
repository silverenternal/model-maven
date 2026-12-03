//! Decision criteria for a bounded CS312-style experiment.
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
pub(super) enum Relation {
    AtLeast,
    AtMost,
    Greater,
    Less,
}

#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct Criterion {
    signal: String,
    pointer: String,
    relation: Relation,
    threshold: f64,
}

#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Plan {
    hypothesis: String,
    decision: String,
    resource_axis: String,
    heldout_metric: String,
    independent_group: String,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    controls: Vec<String>,
    predictions: Vec<Criterion>,
    falsifiers: Vec<Criterion>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    transfer_check: Option<String>,
}

fn bounded(value: &str, limit: usize) -> bool {
    !value.trim().is_empty() && value.len() <= limit && !value.chars().any(char::is_control)
}

impl Plan {
    pub(super) fn valid(&self) -> bool {
        bounded(&self.hypothesis, 420)
            && bounded(&self.decision, 280)
            && bounded(&self.resource_axis, 120)
            && bounded(&self.heldout_metric, 128)
            && bounded(&self.independent_group, 128)
            && self.controls.len() <= 8
            && self.controls.iter().all(|control| bounded(control, 100))
            && self
                .transfer_check
                .as_ref()
                .is_none_or(|check| bounded(check, 240))
            && (1..=6).contains(&self.predictions.len())
            && (1..=6).contains(&self.falsifiers.len())
            && self
                .predictions
                .iter()
                .chain(&self.falsifiers)
                .all(|criterion| {
                    bounded(&criterion.signal, 100)
                        && bounded(&criterion.pointer, 240)
                        && criterion.pointer.starts_with('/')
                        && criterion.threshold.is_finite()
                })
    }

    pub(super) fn evaluate(&self, data: &Value) -> Value {
        let test = |criterion: &Criterion| {
            let observed = data.pointer(&criterion.pointer).and_then(Value::as_f64);
            let met = observed.map(|value| match criterion.relation {
                Relation::AtLeast => value >= criterion.threshold,
                Relation::AtMost => value <= criterion.threshold,
                Relation::Greater => value > criterion.threshold,
                Relation::Less => value < criterion.threshold,
            });
            json!({"signal":criterion.signal,"observed":observed,"met":met})
        };
        let predictions: Vec<_> = self.predictions.iter().map(test).collect();
        let falsifiers: Vec<_> = self.falsifiers.iter().map(test).collect();
        let state = if falsifiers.iter().any(|criterion| criterion["met"] == true) {
            "falsified"
        } else if predictions.iter().all(|criterion| criterion["met"] == true)
            && falsifiers.iter().all(|criterion| criterion["met"] == false)
        {
            "supported_on_this_check"
        } else {
            "inconclusive"
        };
        json!({"status":state,"hypothesis":self.hypothesis,"decision":self.decision,
            "predictions":predictions,"falsifiers":falsifiers,"transfer_check":self.transfer_check})
    }
}

pub(crate) fn evaluate(raw: &Value) -> Value {
    if raw["sequence"].is_object() {
        return sequence(&raw["sequence"]);
    }
    if raw["monitor"].is_object() {
        return monitor(&raw["monitor"]);
    }
    if raw["comparison"].is_object() {
        return compare(raw);
    }
    if raw["promotion"].is_object() {
        return promotion(&raw["promotion"]);
    }
    let Ok(plan) = serde_json::from_value::<Plan>(raw["plan"].clone()) else {
        return json!({"status":"invalid_plan"});
    };
    if !plan.valid() {
        return json!({"status":"invalid_plan"});
    }
    if raw["report"]["status"] != "success" || !raw["report"]["data"].is_object() {
        return json!({"status":"missing_measurement"});
    }
    let mut observed = plan.evaluate(&raw["report"]["data"]);
    if raw["transfer_report"].is_object() && plan.transfer_check.is_some() {
        let transfer = &raw["transfer_report"];
        let result = if transfer["status"] == "success" && transfer["data"].is_object() {
            plan.evaluate(&transfer["data"])
        } else {
            json!({"status":"missing_measurement"})
        };
        if observed["status"] == "supported_on_this_check"
            && result["status"] != "supported_on_this_check"
        {
            observed["status"] = json!("local_support_only");
        }
        observed["transfer"] = result;
    }
    observed
}

#[derive(Deserialize)]
#[serde(rename_all = "snake_case")]
enum ExperimentCheck {
    Forward,
    Invariance,
    OneUpdate,
    Mechanism,
    Heldout,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct CandidateCheck {
    id: String,
    gate: ExperimentCheck,
    differentiates: Vec<String>,
    reserve_seconds: u64,
}

fn sequence(raw: &Value) -> Value {
    let Some(checks_left) = raw["remaining"]["checks"].as_u64() else {
        return json!({"status":"invalid_budget"});
    };
    let Some(time_left) = raw["remaining"]["seconds"].as_u64() else {
        return json!({"status":"invalid_budget"});
    };
    let Some(entries) = raw["hypotheses"]
        .as_object()
        .filter(|rows| (2..=8).contains(&rows.len()))
    else {
        return json!({"status":"invalid_hypotheses"});
    };
    let Ok(candidates) = serde_json::from_value::<Vec<CandidateCheck>>(raw["checks"].clone())
    else {
        return json!({"status":"invalid_checks"});
    };
    if candidates.is_empty()
        || candidates.len() > 12
        || candidates.iter().any(|check| {
            !bounded(&check.id, 100)
                || check.reserve_seconds == 0
                || check.differentiates.len() < 2
                || check.differentiates.len() > 8
                || check
                    .differentiates
                    .iter()
                    .any(|id| !entries.contains_key(id))
        })
    {
        return json!({"status":"invalid_checks"});
    }
    let mut hypotheses = serde_json::Map::new();
    let observation = &raw["measurement"];
    for (id, plan) in entries {
        let Ok(plan) = serde_json::from_value::<Plan>(plan.clone()) else {
            return json!({"status":"invalid_hypotheses"});
        };
        if !bounded(id, 100) || !plan.valid() {
            return json!({"status":"invalid_hypotheses"});
        }
        hypotheses.insert(
            id.clone(),
            if observation["status"] == "success" {
                plan.evaluate(&observation["data"])
            } else {
                json!({"status":"unmeasured","hypothesis":plan.hypothesis})
            },
        );
    }
    let live: std::collections::BTreeSet<_> = hypotheses
        .iter()
        .filter_map(|(id, row)| (row["status"] != "falsified").then_some(id.as_str()))
        .collect();
    if observation["data"]["contract_review"]
        .as_array()
        .into_iter()
        .flatten()
        .any(|row| row["status"] == "violated" && row["mode"] == "required")
    {
        return json!({"status":"stop","reason":"protection_violated","hypotheses":hypotheses});
    }
    if live.len() <= 1 {
        return json!({"status":"review","reason":if live.is_empty() {"all_hypotheses_falsified"} else {"one_hypothesis_remains"},
            "hypotheses":hypotheses,"remaining":raw["remaining"]});
    }
    let mut skipped = serde_json::Map::new();
    let mut eligible = Vec::new();
    for check in candidates {
        let split = check
            .differentiates
            .iter()
            .filter(|id| live.contains(id.as_str()))
            .collect::<std::collections::BTreeSet<_>>();
        let past = raw["completed"]
            .as_array()
            .into_iter()
            .flatten()
            .any(|id| id == &check.id);
        let reason = if past {
            Some("already_checked")
        } else if checks_left == 0 || check.reserve_seconds > time_left {
            Some("outside_remaining_budget")
        } else if split.len() < 2 {
            Some("cannot_distinguish_remaining_hypotheses")
        } else if matches!(check.gate, ExperimentCheck::Heldout) {
            Some("reserve_independent_data_for_final_validation")
        } else {
            None
        };
        if let Some(reason) = reason {
            skipped.insert(check.id, json!(reason));
        } else {
            eligible.push((
                check.reserve_seconds,
                std::cmp::Reverse(split.len()),
                check.id,
            ));
        }
    }
    eligible.sort_unstable();
    json!({"status":if eligible.is_empty(){"stop"}else{"ready"},"hypotheses":hypotheses,
        "next_check":eligible.first().map(|(_, _, id)| id),"skipped":skipped,"remaining":raw["remaining"]})
}

#[derive(Deserialize)]
#[serde(rename_all = "snake_case")]
enum Trigger {
    Plateau,
    Below,
    Above,
    Drop,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct MonitorRule {
    name: String,
    pointer: String,
    trigger: Trigger,
    threshold: f64,
    window: usize,
    next_check: String,
}

impl MonitorRule {
    fn observe(&self, by_step: &std::collections::BTreeMap<u64, &Value>) -> Value {
        let observed: Vec<_> = by_step
            .iter()
            .rev()
            .take(self.window)
            .filter_map(|(step, event)| {
                let value = event.pointer(&self.pointer)?.as_f64()?;
                value.is_finite().then_some((*step, value))
            })
            .collect();
        let missing = || json!({"name":self.name,"state":"insufficient_observations","next_check":self.next_check});
        if observed.len() != self.window
            || observed
                .windows(2)
                .any(|pair| pair[0].0.checked_sub(pair[1].0) != Some(1))
        {
            return missing();
        }
        let latest = observed[0];
        let first = observed[observed.len() - 1];
        let (low, high) = observed.iter().fold(
            (f64::INFINITY, f64::NEG_INFINITY),
            |(low, high), (_, value)| (low.min(*value), high.max(*value)),
        );
        let aggregate = match self.trigger {
            Trigger::Plateau => high - low,
            Trigger::Below => high,
            Trigger::Above => low,
            Trigger::Drop => first.1 - latest.1,
        };
        if !aggregate.is_finite() {
            return missing();
        }
        let triggered = match self.trigger {
            Trigger::Plateau | Trigger::Below => aggregate <= self.threshold,
            Trigger::Above | Trigger::Drop => aggregate >= self.threshold,
        };
        json!({"name":self.name,"state":if triggered {"needs_check"} else {"within_rule"},
            "next_check":self.next_check,"first_step":first.0,"last_step":latest.0,
            "first":first.1,"last":latest.1,"observed":aggregate,"threshold":self.threshold})
    }
}

fn monitor(input: &Value) -> Value {
    let Some(events) = input["events"]
        .as_array()
        .filter(|events| events.len() <= 64)
    else {
        return json!({"status":"invalid_monitor_events"});
    };
    let Ok(rules) = serde_json::from_value::<Vec<MonitorRule>>(input["rules"].clone()) else {
        return json!({"status":"invalid_monitor_rules"});
    };
    let mut names = std::collections::HashSet::new();
    if rules.len() > 12
        || rules.iter().any(|rule| {
            !bounded(&rule.name, 96)
                || !names.insert(&rule.name)
                || !bounded(&rule.pointer, 192)
                || !rule.pointer.starts_with('/')
                || !rule.threshold.is_finite()
                || !(2..=32).contains(&rule.window)
                || (matches!(rule.trigger, Trigger::Drop | Trigger::Plateau)
                    && rule.threshold < 0.0)
                || !matches!(
                    rule.next_check.as_str(),
                    "forward" | "one_update" | "mechanism" | "heldout"
                )
        })
    {
        return json!({"status":"invalid_monitor_rules"});
    }
    let mut by_step = std::collections::BTreeMap::new();
    for event in events {
        if let Some(step) = event["step"].as_u64() {
            by_step.insert(step, event);
        }
    }
    let end = by_step.last_key_value().map(|(step, _)| *step);
    let findings: Vec<_> = rules.iter().map(|rule| rule.observe(&by_step)).collect();
    json!({"status":"ready","last_step":end,"findings":findings})
}

pub(crate) fn mechanism_signals(measurement: &Value) -> Option<Value> {
    let steps = measurement["steps"].as_array()?;
    let [first, rest @ ..] = steps.as_slice() else {
        return None;
    };
    if rest.is_empty() {
        return None;
    }
    let mut signals = Vec::new();
    for (component, observation) in first["components"].as_object()? {
        let Some(parameters) = observation["parameters"].as_object() else {
            continue;
        };
        for name in parameters.keys() {
            if signals.len() == 24 {
                return Some(json!(signals));
            }
            let path = |step: &Value| {
                let value = &step["components"][component]["parameters"][name];
                (value["optimized"] == true)
                    .then(|| value["gradient"].as_str().map(str::to_owned))
                    .flatten()
            };
            let Some(initial) = path(first) else {
                continue;
            };
            let later: Option<Vec<_>> = rest.iter().map(path).collect();
            let Some(later) = later else {
                continue;
            };
            let intervention = &measurement["activation_interventions"][component];
            let finding = match initial.as_str() {
                "zero" if later.iter().any(|status| status == "nonzero") => {
                    "initial_zero_then_gradient"
                }
                "absent" if later.iter().all(|status| status == "absent") => {
                    "missing_gradient_on_observed_updates"
                }
                "nonzero"
                    if steps.iter().all(|step| {
                        let parameter = &step["components"][component]["parameters"][name];
                        parameter["gradient"] == "nonzero"
                            && parameter["update_rms"].as_f64() == Some(0.0)
                    }) =>
                {
                    "gradient_without_parameter_change"
                }
                _ => continue,
            };
            let next = match finding {
                "initial_zero_then_gradient" => "measure_after_gate_update",
                "missing_gradient_on_observed_updates" => {
                    match intervention["forward_changed"].as_bool() {
                        Some(true) => "inspect_detach_or_loss_gradient_path",
                        Some(false) => "inspect_downstream_routing_or_overwrite",
                        None => "trace_loss_dependency",
                    }
                }
                _ => "verify_update_scale_and_precision",
            };
            signals.push(
                json!({"component":component,"parameter":name,"finding":finding,
                "observed_updates":steps.len(),"initial":initial,"later":later,"next":next,
                "activation_intervention":intervention}),
            );
        }
    }
    for (name, route) in first["routes"].as_object().into_iter().flatten() {
        if signals.len() == 24 {
            break;
        }
        if route["lost_after_selection"]
            .as_u64()
            .is_some_and(|count| count > 0)
        {
            signals.push(json!({"route":name,"finding":"route_lost_after_selection",
                "attempted":route["attempted"],"preserved":route["preserved"],
                "next":"observe_downstream_route_boundary"}));
        }
    }
    Some(json!(signals))
}

#[derive(Deserialize)]
#[serde(rename_all = "snake_case")]
enum ComparisonMode {
    DropIn,
    EqualTuningBudget,
}

#[derive(Clone, Copy, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
enum Direction {
    Higher,
    Lower,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Comparison {
    mode: ComparisonMode,
    metric: String,
    direction: Direction,
    minimum_gain: f64,
    #[serde(default)]
    protected: std::collections::BTreeMap<String, f64>,
}

fn comparable_observations(left: &Value, right: &Value, mode: &ComparisonMode) -> bool {
    let left_data = &left["data"];
    let right_data = &right["data"];
    if [
        "initialization_seed_decimal",
        "runtime",
        "draft_config_revision",
    ]
    .iter()
    .any(|key| left_data[*key].is_null() || left_data[*key] != right_data[*key])
        || ["batch_content", "training_targets"].iter().any(|key| {
            !left_data[*key]["digest"].is_string()
                || left_data[*key]["digest"] != right_data[*key]["digest"]
        })
    {
        return false;
    }
    let cohort = |data: &Value| {
        let mut observed = data["heldout_evaluation"].as_object()?.clone();
        observed.remove("metrics");
        if matches!(mode, ComparisonMode::EqualTuningBudget) {
            observed.remove("training_profile_sha256");
        }
        Some(observed)
    };
    cohort(left_data).is_some_and(|left_cohort| cohort(right_data).as_ref() == Some(&left_cohort))
}

fn tuning_usage(rows: &Value) -> Option<(usize, u64, u64)> {
    let attempts = rows.as_array()?.as_slice();
    if !(1..=16).contains(&attempts.len()) {
        return None;
    }
    let updates = attempts
        .iter()
        .map(|row| row["updates"].as_u64().filter(|n| *n <= 1000))
        .sum::<Option<u64>>()?;
    let exposure = attempts
        .iter()
        .map(|row| row["exposure"].as_u64().filter(|n| *n <= 1_000_000_000))
        .sum::<Option<u64>>()?;
    Some((attempts.len(), updates, exposure))
}

fn compare(raw: &Value) -> Value {
    use std::collections::{BTreeMap, HashSet};

    let Ok(score) = serde_json::from_value::<Comparison>(raw["comparison"].clone()) else {
        return json!({"status":"invalid_comparison"});
    };
    let Some(pairs) = raw["pairs"]
        .as_array()
        .filter(|pairs| (1..=128).contains(&pairs.len()))
    else {
        return json!({"status":"invalid_comparison"});
    };
    if !bounded(&score.metric, 128)
        || !score.minimum_gain.is_finite()
        || score.minimum_gain < 0.0
        || score.protected.len() > 16
        || score
            .protected
            .values()
            .any(|threshold| !threshold.is_finite() || *threshold < 0.0)
    {
        return json!({"status":"invalid_comparison"});
    }
    let mut seen = HashSet::new();
    let mut groups: BTreeMap<&str, (usize, f64)> = BTreeMap::new();
    let mut results = Vec::new();
    let mut all_protected = true;
    for pair in pairs {
        let Some(id) = pair["pair"]
            .as_str()
            .filter(|id| bounded(id, 128) && seen.insert(*id))
        else {
            return json!({"status":"invalid_pair"});
        };
        let Some(group) = pair["group"].as_str().filter(|id| bounded(id, 128)) else {
            return json!({"status":"invalid_pair"});
        };
        let left = &pair["baseline"];
        let right = &pair["candidate"];
        let metric =
            |run: &Value, key: &str| run["data"]["heldout_evaluation"]["metrics"][key].as_f64();
        let unavailable = if left["status"] != "success" || right["status"] != "success" {
            Some("failed_or_missing_arm")
        } else if !comparable_observations(left, right, &score.mode) {
            Some("comparison_conditions_changed")
        } else if matches!(score.mode, ComparisonMode::EqualTuningBudget)
            && !tuning_usage(&pair["baseline_tuning"])
                .is_some_and(|left| tuning_usage(&pair["candidate_tuning"]) == Some(left))
        {
            Some("tuning_budget_not_matched")
        } else {
            None
        };
        if let Some(reason) = unavailable {
            results.push(json!({"pair":id,"group":group,"status":reason}));
            continue;
        }
        let (Some(before), Some(after)) =
            (metric(left, &score.metric), metric(right, &score.metric))
        else {
            results.push(json!({"pair":id,"group":group,"status":"metric_missing"}));
            continue;
        };
        let change = match score.direction {
            Direction::Higher => after - before,
            Direction::Lower => before - after,
        };
        let protected = score.protected.iter().all(|(key, limit)| {
            metric(left, key)
                .zip(metric(right, key))
                .is_some_and(|(before, after)| (after - before).abs() <= *limit)
        });
        all_protected &= protected;
        let stats = groups.entry(group).or_default();
        stats.0 += 1;
        stats.1 += change;
        results.push(
            json!({"pair":id,"group":group,"status":"scored","gain":change,"protected":protected}),
        );
    }
    let scored: usize = groups.values().map(|(count, _)| count).sum();
    let group_deltas = groups.iter().map(|(group,(count,gain))| json!({"group":group,"count":count,"mean_gain":gain / *count as f64})).collect::<Vec<_>>();
    let mean_gain = (!groups.is_empty()).then(|| {
        groups
            .values()
            .map(|(count, gain)| gain / *count as f64)
            .sum::<f64>()
            / groups.len() as f64
    });
    let status = if scored != pairs.len() {
        "inconclusive"
    } else if !all_protected {
        "protected_regression"
    } else if mean_gain.is_some_and(|gain| gain >= score.minimum_gain && gain > 0.0) {
        "candidate_improved"
    } else {
        "no_confirmed_gain"
    };
    json!({"status":status,"attempts":pairs.len(),"scored":scored,"group_mean_gain":mean_gain,
        "groups":group_deltas,"pairs":results})
}

fn promotion(raw: &Value) -> Value {
    let stages = ["drop_in", "tuned", "independent_final"];
    let mut rows = serde_json::Map::new();
    let mut used_for_selection = std::collections::BTreeSet::new();
    let mut final_groups = std::collections::BTreeSet::new();
    let mut final_contaminated = false;
    let mut goal = None;
    for stage in stages {
        let specification = &raw[stage];
        let Ok(score) = serde_json::from_value::<Comparison>(specification["comparison"].clone())
        else {
            return json!({"status":"missing_stage","stage":stage});
        };
        let expected_mode = if stage == "drop_in" {
            "drop_in"
        } else {
            "equal_tuning_budget"
        };
        if specification["comparison"]["mode"] != expected_mode
            || goal
                .as_ref()
                .is_some_and(|(metric, direction, minimum, protected)| {
                    metric != &score.metric
                        || *direction != score.direction
                        || *minimum != score.minimum_gain
                        || protected != &score.protected
                })
        {
            return json!({"status":"promotion_goal_changed","stage":stage});
        }
        let result = compare(specification);
        for pair in specification["pairs"].as_array().into_iter().flatten() {
            let heldout = &pair["baseline"]["data"]["heldout_evaluation"];
            let cohort = (
                heldout["corpus_sha256"].as_str(),
                heldout["split"].as_str(),
                heldout["batch_sha256"].as_str(),
            );
            let (Some(corpus), Some(split), Some(batch)) = cohort else {
                return json!({"status":"unverified_heldout_membership","stage":stage});
            };
            if stage == "independent_final" {
                final_contaminated |= split != "test"
                    || used_for_selection
                        .iter()
                        .any(|&(source, used_split, used_batch)| {
                            batch == used_batch || (source == corpus && split == used_split)
                        });
                final_groups.insert(pair["group"].as_str().unwrap_or_default());
            } else {
                used_for_selection.insert((corpus, split, batch));
            }
        }
        goal = Some((
            score.metric,
            score.direction,
            score.minimum_gain,
            score.protected,
        ));
        rows.insert(stage.to_owned(), result);
    }
    let Some(proxy) = raw["proxy"].as_object() else {
        return json!({"status":"missing_stage","stage":"proxy"});
    };
    let (Some(left), Some(right), Some(pointer)) = (
        proxy.get("baseline"),
        proxy.get("candidate"),
        proxy.get("pointer").and_then(Value::as_str),
    ) else {
        return json!({"status":"missing_stage","stage":"proxy"});
    };
    let (Ok(direction), Some(before), Some(after)) = (
        serde_json::from_value::<Direction>(raw["proxy"]["direction"].clone()),
        left.pointer(pointer).and_then(Value::as_f64),
        right.pointer(pointer).and_then(Value::as_f64),
    ) else {
        return json!({"status":"proxy_measurement_missing"});
    };
    let same_proxy = left["status"] == "success"
        && right["status"] == "success"
        && [
            "initialization_seed_decimal",
            "runtime",
            "batch_content",
            "training_targets",
            "optimizer_updates",
        ]
        .iter()
        .all(|key| !left["data"][*key].is_null() && left["data"][*key] == right["data"][*key]);
    if !same_proxy || !pointer.starts_with("/data/") {
        return json!({"status":"proxy_conditions_changed"});
    }
    let proxy_gain = if direction == Direction::Higher {
        after - before
    } else {
        before - after
    };
    let final_gain = rows["independent_final"]["group_mean_gain"].as_f64();
    let reversal = final_gain.is_some_and(|gain| {
        [
            Some(proxy_gain),
            rows["drop_in"]["group_mean_gain"].as_f64(),
            rows["tuned"]["group_mean_gain"].as_f64(),
        ]
        .into_iter()
        .flatten()
        .any(|previous| previous * gain < 0.0)
    });
    let verdict = if final_contaminated || final_groups.is_empty() {
        "final_holdout_used_for_selection"
    } else if rows
        .values()
        .any(|row| row["status"] == "protected_regression")
    {
        "protected_regression"
    } else if rows.values().any(|row| {
        !matches!(
            row["status"].as_str(),
            Some("candidate_improved" | "no_confirmed_gain")
        )
    }) {
        "incomplete_comparison"
    } else if reversal {
        "ranking_changed"
    } else if rows["independent_final"]["status"] == "candidate_improved" {
        "independent_gain_confirmed"
    } else {
        "no_independent_gain"
    };
    json!({"status":if verdict=="independent_gain_confirmed" {"ready_for_review"} else {"hold"},
        "reason":verdict,"proxy_gain":proxy_gain,"ranking_changed":reversal,
        "independent_final_groups":final_groups.len(),"stages":rows})
}
