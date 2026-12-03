//! Persist external proposals beside the existing provider task journal.
use super::*;

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct DecisionRef {
    id: String,
    version: u64,
}

fn valid_id(id: &str) -> bool {
    id.len() == 32
        && id
            .bytes()
            .all(|byte| byte.is_ascii_digit() || matches!(byte, b'a'..=b'f'))
}

pub(super) fn review_identity(turn: &Value) -> Option<&Value> {
    if turn["status"] == "review" && turn["pending_review"]["sha256"].is_string() {
        return Some(&turn["id"]);
    }
    let external = &turn["external_review"];
    (external["state"] == "review").then_some(&external["candidate"])
}

fn stale_proposal() -> Report {
    Report::error(
        "external_candidate",
        "WORKSPACE_REVISION_CONFLICT",
        "The draft changed after proposal review.",
        "Reload the draft and preview the candidate again.",
    )
}

impl Workspace {
    fn external_reviews(&self, create: bool) -> io::Result<Option<PathBuf>> {
        let Some(storage) = self.storage(create)? else {
            return Ok(None);
        };
        let path = storage.join("external-reviews");
        match directory(&path, create) {
            Ok(()) => Ok(Some(path)),
            Err(error) if !create && error.kind() == io::ErrorKind::NotFound => Ok(None),
            Err(error) => Err(error),
        }
    }

    pub(super) fn external_candidate(&self, id: &str) -> io::Result<Option<Value>> {
        if !valid_id(id) {
            return Err(invalid("Unknown task identity"));
        }
        let Some(directory) = self.external_reviews(false)? else {
            return Ok(None);
        };
        read(&directory.join(format!("{id}.json")), STATE_LIMIT)?
            .map(|raw| serde_json::from_slice(&raw).map_err(invalid))
            .transpose()
    }

    pub(super) fn stage_external_candidate(
        &self,
        id: &str,
        base: &str,
        label: &str,
        reason: &str,
        operations: Vec<Value>,
        decisions: Vec<DecisionRef>,
        comparisons: Vec<runtime::ComparisonGate>,
    ) -> io::Result<Report> {
        if !valid_id(id)
            || label.trim().is_empty()
            || label.len() > 120
            || reason.trim().is_empty()
            || reason.len() > 2048
            || operations.is_empty()
            || decisions.len() > 8
            || comparisons.len() > 8
        {
            return Err(invalid(
                "Select a saved task and describe a nonempty proposal",
            ));
        }
        let task = self.task_status(id, false)?;
        if task.data["task"] != id
            || matches!(
                task.data["status"].as_str(),
                Some("missing_turn" | "queued" | "running" | "review")
            )
        {
            return Err(invalid(
                "Open an inactive modeling task before staging an external proposal",
            ));
        }
        let directory = self
            .external_reviews(true)?
            .expect("created external review directory");
        let _guard = lock(&directory)?;
        let source = self.saved()?;
        let graph_storage = self.storage(false)?;
        let draft = self.load(graph_storage.as_deref(), source)?;
        if Self::revision(&draft) != base {
            return Ok(stale_proposal());
        }
        let preview = self.candidate(&draft.graph, &operations)?;
        if !preview.success() {
            return Ok(preview);
        }
        let evidence = self.external_decisions(id, base, &operations, &decisions)?;
        if !evidence.success() {
            return Ok(evidence);
        }
        let compared = self.approve_comparisons(base, &operations, &comparisons)?;
        if !compared.success() {
            return Ok(compared);
        }
        let mut review = json!({
            "task":id,"base":base,"graph":Self::graph_identity(&draft.graph),
            "label":label.trim(),"reason":reason.trim(),"operations":operations,
            "candidate_graph":Self::graph_identity(&preview.data["graph"]),
            "decisions":decisions,
            "comparisons":comparisons,
        });
        let identity = sha(&serde_json::to_vec(&review)?);
        let path = directory.join(format!("{id}.json"));
        if let Some(existing) = self.external_candidate(id)? {
            if existing["candidate"] == identity {
                return Ok(Report::ok("external_candidate", existing));
            }
            if existing["state"] == "applying" {
                return Err(invalid(
                    "Resolve the interrupted review before replacing this proposal",
                ));
            }
        }
        review["kind"] = json!("external_agent");
        review["state"] = json!("review");
        review["candidate"] = json!(identity);
        review["workspace_link"] = json!(format!("/?task={id}"));
        super::runtime::write_state(&path, &review)?;
        Ok(Report::ok("external_candidate", review))
    }

    pub(super) fn accept_external_candidate(
        &self,
        id: &str,
        base: &str,
        identity: &str,
        request_id: String,
        capture: Option<&str>,
        operations: Vec<Value>,
    ) -> io::Result<Report> {
        let directory = self
            .external_reviews(false)?
            .ok_or_else(|| invalid("No external candidate was submitted"))?;
        let _guard = lock(&directory)?;
        let mut review = self
            .external_candidate(id)?
            .ok_or_else(|| invalid("No external candidate was submitted"))?;
        if review["candidate"] != identity
            || review["base"] != base
            || (review["state"] != "review" && review["applied_request"] != request_id)
        {
            return Err(invalid(
                "Reopen the current external proposal before applying it",
            ));
        }
        if review["state"] == "applied" {
            return self.edit(base, request_id, Edit::Operations(operations));
        }
        if review["state"] == "applying" {
            if review["applied_operations"] != json!(operations) {
                return Err(invalid("Retry using the exact reviewed operations"));
            }
            return self
                .finish_external_review(&directory, id, base, request_id, operations, review);
        }
        let storage = self.storage(false)?;
        let draft = self.load(storage.as_deref(), self.saved()?)?;
        if Self::revision(&draft) != base {
            return Ok(stale_proposal());
        }
        let checked = match capture {
            Some(capture) => self.task_candidate_checks(id, base, capture)?.data["checks"]
                .as_array()
                .and_then(|rows| {
                    rows.iter()
                        .rev()
                        .find(|row| row["operations"] == json!(operations))
                })
                .map(|row| row["report"]["status"].clone()),
            None => None,
        };
        let candidate = self.candidate(&draft.graph, &operations)?;
        if !candidate.success() {
            return Ok(candidate);
        }
        if review["decisions"].is_array() {
            let decisions: Vec<DecisionRef> = serde_json::from_value(review["decisions"].clone())?;
            let measured = self.external_decisions(id, base, &operations, &decisions)?;
            if !measured.success() {
                return Ok(measured);
            }
        }
        if review["comparisons"].is_array() {
            let gates: Vec<runtime::ComparisonGate> =
                serde_json::from_value(review["comparisons"].clone())?;
            let approved = self.approve_comparisons(base, &operations, &gates)?;
            if !approved.success() {
                return Ok(approved);
            }
        }
        let required = [&draft.graph, &candidate.data["graph"]]
            .into_iter()
            .flat_map(|graph| graph["contracts"].as_array().into_iter().flatten())
            .filter(|item| item["mode"] == "required")
            .collect::<Vec<_>>();
        let protected = !required.is_empty();
        if checked.as_ref().is_some_and(|status| status != "success")
            || (protected && checked.is_none())
        {
            return Ok(Report::error(
                "external_candidate",
                "WORKSPACE_CANDIDATE_CHECK_REQUIRED",
                "Verify the exact proposed operations on a captured input before applying.",
                "",
            ));
        }
        let mut checked_citations = Vec::new();
        for item in required {
            let citation = &item["evidence"]["citation"];
            if !citation.is_object() || checked_citations.contains(&citation) {
                continue;
            }
            checked_citations.push(citation);
            if self
                .knowledge_path()
                .is_none_or(|config| crate::ai::verify_citation(&config, citation).is_err())
            {
                return Ok(Report::error(
                    "external_candidate",
                    "WORKSPACE_CONTRACT_SOURCE_STALE",
                    "A required source for this proposal is no longer authorized.",
                    "Refresh the candidate's evidence and verify it again.",
                ));
            }
        }
        review["state"] = json!("applying");
        review["applied_request"] = json!(request_id);
        review["applied_operations"] = json!(operations);
        super::runtime::write_state(&directory.join(format!("{id}.json")), &review)?;
        self.finish_external_review(&directory, id, base, request_id, operations, review)
    }

    fn external_decisions(
        &self,
        task: &str,
        base: &str,
        operations: &[Value],
        selected: &[DecisionRef],
    ) -> io::Result<Report> {
        let ready = || Report::ok("external_decision_review", json!({"ready":true}));
        if selected.is_empty() {
            return Ok(ready());
        }
        use super::intelligence::DecisionOperation;
        let refreshed = self.decisions(task, base, DecisionOperation::Refresh)?;
        if !refreshed.success() {
            return Ok(refreshed);
        }
        let decisions = self.decisions(task, base, DecisionOperation::Read)?;
        if !decisions.success() {
            return Ok(decisions);
        }
        let evidence = decisions.data["decisions"].as_array();
        for reference in selected {
            let valid = evidence
                .and_then(|rows| rows.iter().find(|row| row["id"] == reference.id))
                .is_some_and(|row| {
                    row["version"] == reference.version
                        && row["stale"] != true
                        && row["measurement"]["passed"] == true
                        && !refreshed.data["pending"].as_array().is_some_and(|pending| {
                            pending.iter().any(|item| item["id"] == reference.id)
                        })
                        && row["candidate"].as_array().is_some_and(|changes| {
                            changes.iter().all(|change| operations.contains(change))
                        })
                });
            if !valid {
                return Ok(Report::error(
                    "external_decision_review",
                    "WORKSPACE_DECISION_RECHECK_REQUIRED",
                    format!(
                        "Decision {} needs current evidence and a passing measurement of these changes.",
                        reference.id
                    ),
                    "Open this decision and repeat its authorized check.",
                ));
            }
        }
        Ok(ready())
    }

    fn finish_external_review(
        &self,
        directory: &Path,
        id: &str,
        base: &str,
        request_id: String,
        operations: Vec<Value>,
        mut review: Value,
    ) -> io::Result<Report> {
        let outcome = self.edit(base, request_id, Edit::Operations(operations))?;
        if outcome.success() {
            review["state"] = json!("applied");
            review["applied_revision"] = outcome.data["view"]["revision"].clone();
        } else {
            review["state"] = json!("review");
        }
        super::runtime::write_state(&directory.join(format!("{id}.json")), &review)?;
        Ok(outcome)
    }
}
