//! Scoped decisions and their verified temporary checks in the task journal.
use super::*;
use crate::ai::execution::{self, Check};
use crate::ai::newera::{
    Failure,
    subscriptions::{self, Authority, Citation},
};

pub(super) const MAX_DECISIONS: usize = 16;

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct Specification {
    id: String,
    field: String,
    goal: String,
    reads: Vec<Scope>,
    #[serde(default)]
    protected: Vec<String>,
    #[serde(default)]
    evidence: Vec<Reference>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    sources: Vec<Citation>,
    #[serde(default)]
    edits: Option<Value>,
    check: Check,
}

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct Measurement {
    job: String,
    digest: String,
    passed: bool,
}

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Decision {
    specification: Specification,
    fingerprint: String,
    version: u32,
    #[serde(default)]
    stale: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    measurement: Option<Measurement>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    source_authority: BTreeMap<String, Authority>,
}

fn digest(value: &impl Serialize) -> Option<String> {
    let raw = serde_json::to_vec(value).ok()?;
    Some(format!("{:x}", Sha256::digest(raw)))
}

impl Specification {
    fn valid(&self, id: &str) -> bool {
        self.id == id
            && step_id(id)
            && acceptable_text(&self.field, 180)
            && acceptable_text(&self.goal, 320)
            && (1..=12).contains(&self.reads.len())
            && self.reads.iter().all(Scope::valid)
            && self.protected.len() <= 8
            && self.protected.iter().all(|id| step_id(id))
            && self.evidence.len() <= 8
            && self.evidence.iter().all(|reference| {
                acceptable_text(&reference.record, 256)
                    && acceptable_text(&reference.snapshot, 256)
                    && hex(&reference.span_sha256, 64)
            })
            && self.sources.len() <= 8
            && self.sources.iter().all(Citation::valid)
            && self.edits.as_ref().is_none_or(|edits| {
                edits.to_string().len() <= 2048
                    && edits.as_array().is_some_and(|rows| {
                        (1..=16).contains(&rows.len()) && rows.iter().all(Value::is_object)
                    })
            })
            && (self.check != Check::Plan || self.edits.is_some())
            && matches!(
                self.check,
                Check::Plan
                    | Check::Forward
                    | Check::Invariance
                    | Check::OneUpdate
                    | Check::Heldout
                    | Check::Mechanism
            )
    }

    fn fingerprint(&self, facts: &facts::Material) -> Option<String> {
        digest(&(
            "model-maven-decision-v1",
            self,
            facts.decision_dependencies(&self.reads, &self.protected)?,
        ))
    }
}

impl Decision {
    pub(super) fn valid(&self, id: &str) -> bool {
        self.specification.valid(id)
            && hex(&self.fingerprint, 64)
            && self.version > 0
            && self.source_authority.len() <= self.specification.sources.len()
            && self
                .source_authority
                .iter()
                .all(|(key, value)| hex(key, 64) && value.valid())
            && self
                .measurement
                .as_ref()
                .is_none_or(|item| hex(&item.job, 32) && hex(&item.digest, 64))
    }

    pub(super) fn refresh(&mut self, facts: &facts::Material) -> bool {
        if !self.stale
            && self.specification.fingerprint(facts).as_deref() != Some(&self.fingerprint)
        {
            self.stale = true;
            return true;
        }
        false
    }

    fn view(&self) -> Value {
        let next = if self.stale {
            "review_changed_scope"
        } else {
            match &self.measurement {
                Some(proof) if proof.passed => "review_verified_candidate",
                Some(_) => "adjust_candidate",
                None => "run_temporary_check",
            }
        };
        json!({"id":self.specification.id,"field":self.specification.field,
            "goal":self.specification.goal,"version":self.version,"fingerprint":self.fingerprint,
            "reads":self.specification.reads,"protected":self.specification.protected,
            "evidence":self.specification.evidence,"sources":self.specification.sources,
            "candidate":self.specification.edits,
            "check":self.specification.check,"measurement":self.measurement,
            "stale":self.stale,"next":next})
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Request {
    revision: u32,
    graph: String,
    #[serde(default)]
    facts: Option<facts::Material>,
    #[serde(default)]
    specification: Option<Specification>,
    #[serde(default)]
    decision: Option<String>,
    #[serde(default)]
    version: Option<u32>,
    #[serde(default)]
    job: Option<String>,
    #[serde(default)]
    newera_config: Option<std::path::PathBuf>,
}

fn find<'a>(journal: &'a Journal, id: &str, graph: &str) -> Option<&'a Task> {
    journal
        .tasks
        .iter()
        .find(|task| task.id == id && task.graph == graph && task.state != Status::Cancelled)
}

pub(in crate::ai) fn context(directory: &Path, id: &str, graph: &str) -> Option<Value> {
    let saved = execute(directory, None).ok()?;
    let journal: Journal = serde_json::from_value(saved["journal"].clone()).ok()?;
    let task = find(&journal, id, graph)?;
    let active: Vec<_> = task
        .decisions
        .values()
        .take(MAX_DECISIONS)
        .map(Decision::view)
        .collect();
    Some(json!({"revision":journal.revision,"decisions":active}))
}

fn run(directory: &Path, id: &str, action: &str, request: Request) -> io::Result<Value> {
    let invalid_request = || io::Error::from(io::ErrorKind::InvalidInput);
    if !hex(id, 32) || !hex(&request.graph, 64) {
        return Err(invalid_request());
    }
    let saved = execute(directory, None)?;
    let mut journal: Journal = serde_json::from_value(saved["journal"].clone()).map_err(invalid)?;
    if journal.revision != request.revision {
        return Ok(json!({"status":"conflict","revision":journal.revision}));
    }
    if journal.active.as_deref() != Some(id) || find(&journal, id, &request.graph).is_none() {
        return Ok(json!({"status":"inactive_or_changed"}));
    }
    let task = journal
        .tasks
        .iter_mut()
        .find(|task| task.id == id)
        .ok_or_else(invalid_request)?;

    let verify_sources = |sources: &[Citation],
                          previous: Option<&BTreeMap<String, Authority>>|
     -> Result<BTreeMap<String, Authority>, Failure> {
        if sources.is_empty() {
            return Ok(BTreeMap::new());
        }
        let config = request
            .newera_config
            .as_deref()
            .filter(|file| file.is_absolute())
            .ok_or(Failure::InvalidConfig)?;
        sources
            .iter()
            .map(|source| {
                let key = digest(source).ok_or(Failure::InvalidResponse)?;
                let stamp = previous.and_then(|proof| proof.get(&key));
                Ok((key, subscriptions::verify(config, source, stamp)?))
            })
            .collect()
    };
    if action == "refresh-evidence" {
        let mut stale = Vec::new();
        let mut pending = Vec::new();
        let mut changed = false;
        for (id, decision) in &mut task.decisions {
            if decision.stale {
                continue;
            }
            match verify_sources(
                &decision.specification.sources,
                Some(&decision.source_authority),
            ) {
                Ok(current) => {
                    changed |= current != decision.source_authority;
                    decision.source_authority = current;
                }
                Err(Failure::Authorization | Failure::SnapshotMismatch) => {
                    decision.stale = true;
                    stale.push(id.clone());
                    changed = true;
                }
                Err(error) => pending.push(json!({"id":id,"status":error.code()})),
            }
        }
        let revision = if !changed {
            journal.revision
        } else {
            let outcome = execute(
                directory,
                Some(&serde_json::to_vec(&journal).map_err(invalid)?),
            )?;
            if outcome["status"] != "ready" {
                return Ok(outcome);
            }
            journal.revision + 1
        };
        return Ok(
            json!({"status":"ready","revision":revision,"stale_decisions":stale,"pending":pending}),
        );
    }

    let decision_id;
    if action == "save" {
        let spec = request.specification.ok_or_else(invalid_request)?;
        if !spec.valid(&spec.id) {
            return Err(invalid_request());
        }
        let material = request
            .facts
            .as_ref()
            .filter(|facts| facts.valid())
            .ok_or_else(invalid_request)?;
        let Some(fingerprint) = spec.fingerprint(material) else {
            return Ok(json!({"status":"missing_dependencies","next":"refresh_bound_facts"}));
        };
        decision_id = spec.id.clone();
        let existing = task.decisions.get(&decision_id);
        if let Some(decision) = existing {
            if !decision.stale && decision.fingerprint == fingerprint {
                return Ok(
                    json!({"status":"ready","revision":journal.revision,"decision":decision.view()}),
                );
            }
            if Some(decision.version) != request.version {
                return Ok(json!({"status":"decision_changed","decision":decision.view()}));
            }
        } else if request.version.is_some() || task.decisions.len() >= MAX_DECISIONS {
            return Ok(json!({"status":"decision_unavailable"}));
        }
        let source_authority =
            match verify_sources(&spec.sources, existing.map(|item| &item.source_authority)) {
                Ok(current) => current,
                Err(error) => {
                    return Ok(json!({"status":error.code(),"next":"refresh_bound_evidence"}));
                }
            };
        let version = existing.map_or(1, |item| item.version.saturating_add(1));
        task.decisions.insert(
            decision_id.clone(),
            Decision {
                specification: spec,
                fingerprint,
                version,
                stale: false,
                measurement: None,
                source_authority,
            },
        );
    } else if action == "run" || action == "collect" {
        decision_id = request.decision.ok_or_else(invalid_request)?;
        let decision = task
            .decisions
            .get_mut(&decision_id)
            .ok_or_else(invalid_request)?;
        let material = request
            .facts
            .as_ref()
            .filter(|facts| facts.valid())
            .ok_or_else(invalid_request)?;
        let current = decision.specification.fingerprint(material);
        if Some(decision.version) != request.version
            || decision.stale
            || current.as_deref() != Some(decision.fingerprint.as_str())
        {
            return Ok(
                json!({"status":"decision_changed","next":"review_changed_scope","decision":decision.view()}),
            );
        }
        let spec = &decision.specification;
        if let Err(error) = verify_sources(&spec.sources, Some(&decision.source_authority)) {
            return Ok(json!({"status":error.code(),"next":"refresh_bound_evidence"}));
        }
        let authority = digest(&(
            decision_id.as_str(),
            decision.version,
            &decision.fingerprint,
        ))
        .ok_or_else(invalid_request)?;
        if action == "run" {
            if let Some(proof) = &decision.measurement {
                return Ok(json!({"status":"measured","job":proof.job,"decision":decision.view()}));
            }
            let grant = execution::status(directory, id, None, Some(&request.graph), None);
            let Some(ticket) = grant
                .as_ref()
                .ok()
                .filter(|value| value["status"] == "ready" && value["revoked"] != true)
                .and_then(|value| value["ticket"].as_str())
            else {
                return Ok(json!({"status":"approval_required","next":"approve_temporary_check"}));
            };
            let mut started = execution::start_scoped(
                directory,
                id,
                ticket,
                &request.graph,
                spec.check,
                &authority[..32],
                spec.edits.clone(),
                Some(&authority),
            )?;
            started["decision"] = json!(decision_id);
            started["decision_version"] = json!(decision.version);
            return Ok(started);
        }
        let job = request
            .job
            .as_deref()
            .filter(|id| hex(id, 32))
            .ok_or_else(invalid_request)?;
        let Some(result) = execution::scoped_receipt(
            directory,
            id,
            &request.graph,
            spec.check,
            &spec.edits,
            &authority,
            job,
        )?
        else {
            return Ok(
                json!({"status":"receipt_unavailable","next":"read_or_repeat_approved_check"}),
            );
        };
        if result["status"] != "complete" || !result["result"].is_object() {
            return Ok(result);
        }
        let checksum = digest(&result["result"]).ok_or_else(invalid_request)?;
        if decision
            .measurement
            .as_ref()
            .is_some_and(|record| record.job == job && record.digest == checksum)
        {
            return Ok(
                json!({"status":"ready","revision":journal.revision,"decision":decision.view()}),
            );
        }
        super::trace::measurement(directory, id, &decision_id, decision.version, &result);
        decision.measurement = Some(Measurement {
            job: job.into(),
            digest: checksum,
            passed: result["result"]["status"] == "success",
        });
    } else {
        return Err(invalid_request());
    }
    let result = task
        .decisions
        .get(&decision_id)
        .ok_or_else(invalid_request)?
        .view();
    let mut response = execute(
        directory,
        Some(&serde_json::to_vec(&journal).map_err(invalid)?),
    )?;
    if response["status"] == "ready" {
        let revision = response["journal"]["revision"].clone();
        response = json!({"status":"ready","revision":revision,"decision":result});
    }
    Ok(response)
}

pub(in crate::ai) fn command(
    directory: &Path,
    id: &str,
    action: &str,
    argument: Option<&str>,
) -> Value {
    if action == "read" {
        return argument
            .filter(|graph| hex(graph, 64))
            .and_then(|graph| context(directory, id, graph))
            .map(|mut value| {
                value["status"] = json!("ready");
                value
            })
            .unwrap_or_else(|| json!({"status":"inactive_or_changed"}));
    }
    let mut bytes = Vec::new();
    io::stdin()
        .take(LIMIT + 1)
        .read_to_end(&mut bytes)
        .and_then(|_| {
            if bytes.len() as u64 > LIMIT {
                return Err(io::ErrorKind::InvalidInput.into());
            }
            run(
                directory,
                id,
                action,
                serde_json::from_slice(&bytes).map_err(invalid)?,
            )
        })
        .unwrap_or_else(|error| {
            json!({"status":match error.kind() {
                io::ErrorKind::WouldBlock => "busy",
                io::ErrorKind::InvalidInput | io::ErrorKind::InvalidData => "invalid_decision",
                io::ErrorKind::NotFound => "receipt_unavailable",
                _ => "unavailable",
            }})
        })
}
