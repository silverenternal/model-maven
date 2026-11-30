//! Runtime discovery and enforcement for the canvas's typed operations.
use super::Canvas;
use serde::Deserialize;
use serde_json::{Value, json};
use tokitai_core::{ToolCaller, ToolDefinition, ToolError, ToolProvider};

#[derive(Clone, Copy, Default, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub(super) struct Profile {
    task: bool,
    batch: bool,
    compare: bool,
    contract_review: bool,
    newera: bool,
    newera_design: bool,
    newera_project: bool,
    newera_experience: bool,
    task_evidence: bool,
    staged: bool,
    execution: bool,
    dispatch: bool,
    project_tools: bool,
}

impl Profile {
    pub(super) fn parse(input: &str) -> Option<Self> {
        serde_json::from_str(input).ok()
    }

    pub(super) fn legacy(newera: bool, staged: bool, execution: bool) -> Self {
        Self {
            task: true,
            batch: true,
            compare: true,
            contract_review: true,
            newera,
            newera_design: true,
            newera_project: true,
            newera_experience: true,
            task_evidence: true,
            staged,
            execution,
            dispatch: true,
            project_tools: false,
        }
    }

    pub(super) fn project_tools(self, active: bool) -> Self {
        Self { project_tools: self.task && active, ..self }
    }

    pub(super) fn bound(self, newera: bool, staged: bool, execution: bool) -> Self {
        Self {
            newera: self.newera && newera,
            staged: self.staged && staged,
            execution: self.execution && execution,
            ..self
        }
    }

    fn rule(self, name: &str) -> Option<(bool, &'static str, &'static str)> {
        let task_evidence = self.task && self.newera && self.task_evidence;
        let staged = self.task && self.newera && self.staged;
        let delegated = self.execution && self.dispatch;
        let rule = match name {
            "inspect_selection" => (true, "read", "canvas"),
            "inspect_task_tools" => (self.task, "read", "active_task"),
            "call_approved_project_tool" => (self.project_tools, "temporary_execution", "typed_user_approved_tool"),
            "propose_task_plan" => (self.task, "propose", "planning_turn"),
            "propose_change" => (true, "propose", "inspected_selection"),
            "propose_batch" => (self.batch, "propose", "inspected_topology"),
            "propose_alternatives" => (self.compare, "propose", "comparison_turn"),
            "propose_contracts" => (
                self.newera && self.contract_review,
                "propose",
                "approved_project_evidence",
            ),
            "lookup_repair_evidence" => (self.newera, "retrieve", "observed_failure"),
            "lookup_design_evidence" => (
                self.newera && self.newera_design,
                "retrieve",
                "approved_design_sources",
            ),
            "lookup_project_evidence" => (
                self.newera && self.newera_project,
                "retrieve",
                "approved_project_sources",
            ),
            "lookup_project_experience" => (
                self.newera && self.newera_experience,
                "retrieve",
                "approved_experience_scope",
            ),
            "lookup_task_evidence" => (task_evidence, "retrieve", "approved_project_sources"),
            "start_decision_evidence" | "retry_decision_evidence" => {
                (staged, "retrieve", "approved_project_sources")
            }
            "read_decision_evidence" => (staged, "read", "authorized_evidence_job"),
            "read_task_checks" => (self.execution, "read", "live_check_grant"),
            "run_task_check" => (self.execution, "temporary_execution", "live_check_grant"),
            "plan_task_experiment" => (delegated, "read", "matched_measurement_and_remaining_budget"),
            "verify_task_candidate" => (
                delegated,
                "temporary_execution",
                "live_check_grant_and_declared_batch",
            ),
            "lookup_runtime_components" => (
                delegated,
                "temporary_execution",
                "approved_module_and_runtime",
            ),
            "propose_source_review" => (delegated, "propose", "verified_source_job"),
            "propose_checked_result" => (delegated, "propose", "verified_candidate_job"),
            "compare_task_recipes" => (delegated, "read", "verified_trial_jobs"),
            "evaluate_task_experiment" => (delegated, "read", "verified_trial_jobs"),
            "propose_run_action" => (delegated, "propose", "verified_run_job"),
            _ => return None,
        };
        Some(rule)
    }

    pub(super) fn available(self, name: &str) -> bool {
        self.rule(name).is_some_and(|rule| rule.0)
    }

    pub(super) fn describe(self) -> Value {
        let tools: Vec<_> = Canvas::tool_definitions()
            .iter()
            .filter_map(|tool| {
                let (available, effect, requires) = self.rule(&tool.name)?;
                Some(json!({
                    "name": tool.name,
                    "available": available,
                    "effect": effect,
                    "requires": requires,
                    "input_schema": tool.input_schema_value().ok(),
                    "result": if effect == "propose" {"editor_review"} else {"observation_or_receipt"},
                    "identity": match tool.name.as_str() {
                        "run_task_check" | "lookup_runtime_components" | "verify_task_candidate" => "grant_and_check_request",
                        "start_decision_evidence" => "authorized_scope_and_decision_target",
                        _ if effect == "propose" => "inspected_turn",
                        _ => "current_scope",
                    }
                }))
            })
            .collect();
        json!({"schema":"model-maven-tool-catalog-v1","status":"ready","tools":tools})
    }
}

pub(super) struct Provider(pub(super) Canvas);

impl ToolProvider for Provider {
    fn tool_definitions() -> &'static [ToolDefinition] {
        Canvas::tool_definitions()
    }
}

impl ToolCaller for Provider {
    fn call_tool(&self, name: &str, args: &Value) -> Result<Value, ToolError> {
        if !self.0.tools.available(name) {
            return Ok(json!({"status":"tool_unavailable","tool":name}));
        }
        self.0.call_tool(name, args)
    }
}

pub(super) fn editable_parameters(signature: &Value) -> Option<serde_json::Map<String, Value>> {
    parameter_tail(signature, 0)
}

pub(super) fn parameter_tail(
    signature: &Value,
    consumed: usize,
) -> Option<serde_json::Map<String, Value>> {
    if signature["status"] != "observed" || signature["truncated"] == true {
        return None;
    }
    let mut parameters = serde_json::Map::new();
    let observed = signature["parameters"].as_array()?;
    if observed.get(..consumed)?.iter().any(|parameter| {
        !matches!(
            parameter["kind"].as_str(),
            Some("POSITIONAL_ONLY" | "POSITIONAL_OR_KEYWORD")
        )
    }) {
        return None;
    }
    for parameter in &observed[consumed..] {
        let name = parameter["name"].as_str()?;
        let required = parameter["required"].as_bool()?;
        match parameter["kind"].as_str()? {
            "POSITIONAL_ONLY" if required => return None,
            "POSITIONAL_OR_KEYWORD" | "KEYWORD_ONLY" => {
                parameters.insert(name.to_owned(), json!(required));
            }
            _ => {}
        }
    }
    Some(parameters)
}
