use serde_json::{Value, json};

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Access {
    Read,
    Draft,
    Runtime,
    Knowledge,
    Delivery,
    Training,
    Publication,
}

impl Access {
    pub(super) fn label(self) -> &'static str {
        match self {
            Self::Read => "read",
            Self::Draft => "draft",
            Self::Runtime => "runtime",
            Self::Knowledge => "knowledge",
            Self::Delivery => "delivery",
            Self::Training => "training",
            Self::Publication => "publication",
        }
    }
}

#[derive(Clone, Copy)]
enum Kind {
    Text,
    Bool,
    Number,
    Integer,
    RunSettings,
    Contract,
    Object,
    TextList,
    Objects,
}

#[derive(Clone, Copy)]
struct Field(&'static str, Kind, bool);

pub(super) struct Tool {
    pub(super) name: &'static str,
    pub(super) action: &'static str,
    pub(super) description: &'static str,
    pub(super) access: Access,
    fields: &'static [Field],
}

use Access::*;
use Kind::*;
const BASE: Field = Field("base", Text, true);
const ID: Field = Field("id", Text, true);
const CAPTURE: Field = Field("capture", Text, true);
const OPERATIONS: Field = Field("operations", Objects, true);
const REQUEST_ID: Field = Field("request_id", Text, true);
const TRIAL: Field = Field("trial", Bool, true);
const RUN: Field = Field("run", Text, true);
const CHECKPOINT: Field = Field("checkpoint", Text, true);
const SETTINGS: Field = Field("settings", RunSettings, true);

const fn tool(
    name: &'static str,
    action: &'static str,
    description: &'static str,
    access: Access,
    fields: &'static [Field],
) -> Tool {
    Tool {
        name,
        action,
        description,
        access,
        fields,
    }
}

pub(super) const TOOLS: &[Tool] = &[
    tool(
        "maven_capabilities",
        "capabilities",
        "Discover the API version, all tool schemas and required grants for this project.",
        Read,
        &[],
    ),
    tool(
        "maven_invocation_status",
        "invocation_status",
        "Read a persisted invocation receipt from the connected grant after reconnecting.",
        Read,
        &[Field("invocation_id", Text, true)],
    ),
    tool(
        "maven_snapshot",
        "snapshot",
        "Read the current editable graph, definitions, port bindings and revision. Use this revision as base for edits.",
        Read,
        &[],
    ),
    tool(
        "maven_graph_contract",
        "graph_contract",
        "Read the syntax and examples for Model Maven graph operations, data bindings, objectives and training declarations.",
        Read,
        &[],
    ),
    tool(
        "maven_events",
        "events",
        "Read workspace edits strictly after a sequence cursor. Refresh the snapshot when reset is true.",
        Read,
        &[Field("after", Number, true)],
    ),
    tool(
        "maven_inspect_node",
        "inspect_node",
        "Inspect affected graph nodes, ports and any observed runtime implementation for a selected block.",
        Read,
        &[BASE, Field("node", Text, true)],
    ),
    tool(
        "maven_preview_edit",
        "preview_edit",
        "Validate typed graph operations and preview their effects on the graph.",
        Read,
        &[BASE, OPERATIONS],
    ),
    tool(
        "maven_generate",
        "generate",
        "Preview generated Python and source mappings for the specified draft revision.",
        Read,
        &[BASE],
    ),
    tool(
        "maven_conflict",
        "conflict",
        "Read the rejected draft and current revision for a specific edit request.",
        Read,
        &[REQUEST_ID],
    ),
    tool(
        "maven_task_list",
        "ai_tasks",
        "Find saved modeling tasks, including tasks already open in the workbench.",
        Read,
        &[],
    ),
    tool(
        "maven_task_status",
        "task_status",
        "Read a saved task by ID to continue it in another client.",
        Read,
        &[ID],
    ),
    tool(
        "maven_experiment_history",
        "experiment_history",
        "Read completed experiment summaries and identifiers for comparisons.",
        Read,
        &[],
    ),
    tool(
        "maven_delivery_status",
        "delivery_status",
        "Read project delivery state and its recovery options.",
        Read,
        &[],
    ),
    tool(
        "maven_edit",
        "edit",
        "Apply typed graph operations to the shared draft with an idempotent request_id. Graph operations include add_node, add_definition, connect, set_parameter and update_graph.",
        Draft,
        &[BASE, REQUEST_ID, OPERATIONS],
    ),
    tool(
        "maven_undo",
        "undo",
        "Undo the latest draft edit at the supplied base revision.",
        Draft,
        &[BASE, REQUEST_ID],
    ),
    tool(
        "maven_redo",
        "redo",
        "Redo the latest undone draft edit at the supplied base revision.",
        Draft,
        &[BASE, REQUEST_ID],
    ),
    tool(
        "maven_save_task",
        "save_modeling_task",
        "Save an intent and optional graph selection for handoff. This does not invoke a model.",
        Draft,
        &[
            BASE,
            Field("intent", Text, true),
            Field("node", Text, false),
        ],
    ),
    tool(
        "maven_propose",
        "stage_external_candidate",
        "Save a typed proposal on a modeling task for a human to inspect. Return its ID and workbench task link.",
        Draft,
        &[
            ID,
            BASE,
            Field("label", Text, true),
            Field("reason", Text, true),
            OPERATIONS,
            Field("decisions", Objects, false),
            Field("comparisons", Objects, false),
        ],
    ),
    tool(
        "maven_catalog",
        "catalog",
        "Discover callable constructors from the selected Python interpreter. Choose a library and one category: operator, optimizer or scheduler.",
        Runtime,
        &[Field("library", Text, true), Field("category", Text, true)],
    ),
    tool(
        "maven_preview_data",
        "preview_data",
        "Read field names, targets, types and shapes using the declared batch factory.",
        Runtime,
        &[BASE],
    ),
    tool(
        "maven_capture_batch",
        "capture_batch",
        "Execute the declared batch and capture a private input for checks. Use the returned capture ID for comparisons.",
        Runtime,
        &[BASE],
    ),
    tool(
        "maven_latest_capture",
        "latest_capture",
        "Find the last captured batch applicable to this draft.",
        Runtime,
        &[],
    ),
    tool(
        "maven_verify_batch",
        "verify_batch",
        "Replay a capture on this graph, optionally using the declared single-update trial.",
        Runtime,
        &[BASE, CAPTURE, TRIAL],
    ),
    tool(
        "maven_verify_candidate",
        "verify_candidate",
        "Apply candidate operations temporarily and compare on the same capture. Formal project files stay outside this check.",
        Runtime,
        &[BASE, CAPTURE, OPERATIONS, TRIAL],
    ),
    tool(
        "maven_check_task_candidate",
        "check_task_candidate",
        "Measure a candidate on the original capture and associate its receipt with the saved task.",
        Runtime,
        &[ID, BASE, CAPTURE, OPERATIONS, TRIAL],
    ),
    tool(
        "maven_task_candidate_checks",
        "task_candidate_checks",
        "Recover candidate checks for a task and capture.",
        Runtime,
        &[ID, BASE, CAPTURE],
    ),
    tool(
        "maven_measure_experiment",
        "measure_experiment",
        "Measure a typed check such as holdout, mechanism or padding_contract on a captured batch.",
        Runtime,
        &[
            BASE,
            CAPTURE,
            Field("operations", Objects, false),
            Field("check", Object, true),
            Field("plan", Object, false),
        ],
    ),
    tool(
        "maven_compare_experiments",
        "compare_experiments",
        "Compare two experiment receipts using a specified metric, direction and minimum gain.",
        Read,
        &[
            Field("baseline", Text, true),
            Field("candidate", Text, true),
            Field("metric", Text, true),
            Field("direction", Text, true),
            Field("minimum_gain", Number, true),
        ],
    ),
    tool(
        "maven_start_evidence",
        "start_evidence",
        "Start a scoped NewEra search for a decision on a saved task.",
        Knowledge,
        &[
            BASE,
            ID,
            Field("node", Text, false),
            Field("question", Text, true),
            Field("quotes_only", Bool, true),
            Field("sources", TextList, true),
            Field("implementation", Bool, false),
            Field("history", Bool, false),
            Field("observation", Text, false),
            Field("candidate", Objects, false),
        ],
    ),
    tool(
        "maven_knowledge_scope",
        "knowledge_scope",
        "List currently available granted NewEra source labels and their active snapshot.",
        Knowledge,
        &[],
    ),
    tool(
        "maven_task_evidence",
        "task_evidence",
        "List or read revalidated NewEra evidence results for a task.",
        Knowledge,
        &[ID, Field("job", Text, false)],
    ),
    tool(
        "maven_control_evidence",
        "control_evidence",
        "Cancel a scoped NewEra job or retry a transient failure without discarding its verified progress.",
        Knowledge,
        &[ID, Field("job", Text, true), Field("cancel", Bool, true)],
    ),
    tool(
        "maven_cite_contract",
        "cite_contract",
        "Prepare a contract declaration tied to an exact currently authorized NewEra citation.",
        Knowledge,
        &[
            ID,
            Field("job", Text, true),
            Field("evidence", Text, true),
            Field("declaration", Contract, true),
        ],
    ),
    tool(
        "maven_review_delivery",
        "review_delivery",
        "Preview formal delivery for the current graph revision and project-relative source path.",
        Read,
        &[BASE, Field("source", Text, true)],
    ),
    tool(
        "maven_confirm_delivery",
        "confirm_delivery",
        "Commit a verified delivery using the exact reviewed plan and approved scope.",
        Delivery,
        &[
            BASE,
            Field("source", Text, true),
            Field("plan", Text, true),
            Field("capture", Text, false),
        ],
    ),
    tool(
        "maven_training_prepare",
        "training.prepare",
        "Preview a formal training run on the delivered graph and return the exact plan revision.",
        Read,
        &[SETTINGS],
    ),
    tool(
        "maven_training_review",
        "training_review",
        "Compute the exact approval digest for a training resume, evaluation or export without executing.",
        Read,
        &[Field("tool", Text, true), Field("parameters", Object, true)],
    ),
    tool(
        "maven_training_start",
        "training.start",
        "Start the approved formal training plan in the background.",
        Training,
        &[SETTINGS, Field("revision", Text, true)],
    ),
    tool(
        "maven_training_inspect",
        "training.inspect",
        "Inspect a scoped run, its input identity and checkpoints.",
        Training,
        &[RUN],
    ),
    tool(
        "maven_training_poll",
        "training.poll",
        "Read a run's progress and latest recorded state.",
        Training,
        &[RUN],
    ),
    tool(
        "maven_training_stop",
        "training.stop",
        "Request a graceful stop on a scoped run.",
        Training,
        &[RUN],
    ),
    tool(
        "maven_training_resume",
        "training.resume",
        "Resume a scoped run from the approved checkpoint with an exact number of additional steps.",
        Training,
        &[
            RUN,
            CHECKPOINT,
            Field("additional_steps", Integer, true),
            REQUEST_ID,
        ],
    ),
    tool(
        "maven_training_compare",
        "training.compare",
        "Compare two scoped experiment runs.",
        Training,
        &[Field("left", Text, true), Field("right", Text, true)],
    ),
    tool(
        "maven_training_evaluate",
        "training.evaluate",
        "Evaluate the exact scoped checkpoint on an approved dataset with a checked sample budget.",
        Training,
        &[
            RUN,
            CHECKPOINT,
            Field("evaluator", Text, true),
            Field("data", Text, true),
            Field("split", Text, true),
            Field("samples", Integer, true),
        ],
    ),
    tool(
        "maven_training_export",
        "training.export",
        "Export an approved checkpoint into the configured export area. Supply an artifact name.",
        Training,
        &[RUN, CHECKPOINT, Field("destination", Text, true)],
    ),
    tool(
        "maven_decision_list",
        "decisions.read",
        "Read decisions, typed checks and measurements in the authorized task and source scope.",
        Knowledge,
        &[BASE, ID],
    ),
    tool(
        "maven_decision_save",
        "decisions.save",
        "Bind a field, hypothesis, source receipts, protected facts and a typed check to a task.",
        Knowledge,
        &[BASE, ID, Field("specification", Object, true)],
    ),
    tool(
        "maven_decision_run",
        "decisions.run",
        "Start the selected decision's approved check. A workbench execution authorization is required.",
        Knowledge,
        &[
            BASE,
            ID,
            Field("decision", Text, true),
            Field("version", Integer, true),
        ],
    ),
    tool(
        "maven_decision_collect",
        "decisions.collect",
        "Read a completed decision check and associate its verified receipt with the decision.",
        Knowledge,
        &[
            BASE,
            ID,
            Field("decision", Text, true),
            Field("version", Integer, true),
            Field("job", Text, true),
        ],
    ),
    tool(
        "maven_experience_search",
        "experiences.search",
        "Search approved NewEra experience groups using the current project and selected runtime.",
        Knowledge,
        &[
            BASE,
            Field("intent", Text, true),
            Field("anchor", Text, false),
            Field("subgraph", Bool, true),
        ],
    ),
    tool(
        "maven_experience_resolve",
        "experiences.resolve",
        "Reopen a published NewEra experience with its record ID and exact reviewed document bytes.",
        Knowledge,
        &[
            BASE,
            Field("record", Text, true),
            Field("document", Text, true),
        ],
    ),
    tool(
        "maven_experience_inspect",
        "experiences.inspect",
        "Inspect the reusable graph fragment and conditions attached to a verified experience.",
        Knowledge,
        &[
            BASE,
            Field("evidence", Object, true),
            Field("citation", Text, true),
        ],
    ),
    tool(
        "maven_experience_adapt",
        "experiences.adapt",
        "Preview a transfer with an explicit destination port mapping and replacement factories.",
        Knowledge,
        &[
            BASE,
            Field("evidence", Object, true),
            Field("citation", Text, true),
            Field("prefix", Text, true),
            Field("mapping", Object, true),
            Field("factories", Object, true),
        ],
    ),
    tool(
        "maven_experience_review",
        "experiences.preview_share",
        "Review the minimal artifact and validation receipt proposed for local NewEra publication.",
        Knowledge,
        &[
            BASE,
            Field("task", Text, true),
            Field("check", Text, true),
            Field("title", Text, true),
            Field("anchor", Text, false),
            Field("nodes", TextList, true),
        ],
    ),
    tool(
        "maven_experience_publish",
        "experiences.share",
        "Publish the exact approved subgraph and runtime receipt into the configured local knowledge store.",
        Publication,
        &[
            BASE,
            Field("task", Text, true),
            Field("check", Text, true),
            Field("title", Text, true),
            Field("anchor", Text, false),
            Field("nodes", TextList, true),
            Field("confirmation", Text, true),
        ],
    ),
];

impl Tool {
    pub(super) fn spends_check(&self) -> bool {
        (self.access == Runtime
            && !matches!(self.action, "latest_capture" | "task_candidate_checks"))
            || matches!(
                self.action,
                "training.evaluate" | "experiences.search" | "experiences.adapt"
            )
    }

    pub(super) fn requires_invocation(&self) -> bool {
        self.spends_check()
            || matches!(
                self.action,
                "edit"
                    | "undo"
                    | "redo"
                    | "save_modeling_task"
                    | "stage_external_candidate"
                    | "start_evidence"
                    | "control_evidence"
                    | "confirm_delivery"
                    | "training.start"
                    | "training.resume"
                    | "training.stop"
                    | "training.export"
                    | "decisions.save"
                    | "decisions.run"
                    | "decisions.collect"
                    | "experiences.share"
            )
    }

    fn schema(&self) -> Value {
        let mut properties = serde_json::Map::new();
        let mut required = Vec::new();
        for Field(name, kind, needed) in self.fields {
            let property = match kind {
                Text => json!({"type":"string"}),
                Bool => json!({"type":"boolean"}),
                Number if *name == "after" => json!({"type":"integer","minimum":0}),
                Number => json!({"type":"number"}),
                Integer => json!({"type":"integer","minimum":1,"maximum":1000000}),
                RunSettings => json!({"type":"object","additionalProperties":false,
                    "required":["steps","checkpoint_every","request_id"],
                    "properties":{"steps":{"type":"integer","minimum":1,"maximum":1000000},
                        "checkpoint_every":{"type":"integer","minimum":1,"maximum":1000000},
                        "request_id":{"type":"string"},"name":{"type":"string"},"supervision":{"type":"boolean"}}}),
                Contract => json!({"type":"object","additionalProperties":false,
                    "required":["id","mode","rule"],"properties":{
                        "id":{"type":"string"},"mode":{"type":"string","enum":["required","advisory"]},
                        "rule":{"type":"object","additionalProperties":false,
                            "required":["kind"],
                            "properties":{"kind":{"enum":["shared_definition","axis_size","equal_axis","target_dtype","supervision","masked_padding"]},
                                "padding":{"type":"object","additionalProperties":{"type":"string"}},
                                "outputs":{"type":"array","items":{"type":"string"}},
                                "fill":{"type":"number"},"atol":{"type":"number","minimum":0},
                                "nodes":{"type":"array","items":{"type":"string"}},
                                "port":{"type":"object"},"axis":{"type":"integer"},"size":{"type":"integer"},
                                "left":{"type":"object"},"right":{"type":"object"},
                                "left_axis":{"type":"integer"},"right_axis":{"type":"integer"},
                                "output":{"type":"string"},"target":{"type":"string"},"dtype":{"type":"string"},
                                "rule_kind":{"type":"string"},"rule_mode":{"type":"string"}},
                            "if":{"properties":{"kind":{"const":"masked_padding"}}},
                            "then":{"required":["padding","outputs","fill","atol"]}}}}),
                Object => json!({"type":"object"}),
                TextList => json!({"type":"array","items":{"type":"string"}}),
                Objects => json!({"type":"array","items":{"type":"object"}}),
            };
            properties.insert((*name).into(), property);
            if *needed {
                required.push(*name);
            }
        }
        if self.requires_invocation() {
            properties.insert("invocation_id".into(), json!({"type":"string","maxLength":96,
                "description":"Unique request identity within the grant. Reuse it for retrying the exact same call."}));
            required.push("invocation_id");
        }
        json!({"type":"object","additionalProperties":false,"properties":properties,"required":required})
    }

    pub(super) fn definition(&self) -> Value {
        json!({
            "name": self.name,
            "description": self.description,
            "inputSchema": self.schema(),
            "outputSchema": {"type":"object",
                "required":["api_version","operation","status","data","diagnostics"],
                "properties":{"api_version":{"type":"integer"},"operation":{"type":"string"},
                    "status":{"type":"string"},"data":{},"diagnostics":{"type":"array"}}},
            "annotations":{"readOnlyHint":self.access == Read,"openWorldHint": false},
            "_meta":{"model-maven/access":self.access.label(),
                "model-maven/execution": if matches!(self.action,"training.start"|"training.resume"|"start_evidence"|"decisions.run") {"background"} else {"immediate"},
                "model-maven/spends_check":self.spends_check(),
                "model-maven/exact_approval":matches!(self.access, Delivery | Publication) || self.requires_execution_plan()},
        })
    }

    pub(super) fn requires_execution_plan(&self) -> bool {
        matches!(
            self.action,
            "training.start" | "training.resume" | "training.evaluate" | "training.export"
        )
    }
}
