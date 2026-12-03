//! Full CLI parity operations (Data Augmentation, Semantic Supervision, Environment/Wheelhouse,
//! Config History, Components, Assembly, Recipe Bundles) and One-Click Demo Playground setup.

use super::*;
use std::fs;

#[derive(Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub(crate) enum Operation {
    // Diagnostics & Project Discovery
    Doctor,
    DiscoverProject,
    // Environment & Wheelhouse lifecycle
    EnvCheck,
    EnvDevices,
    EnvLibraries,
    EnvLock {
        requirements: Option<String>,
        #[serde(default)]
        refresh: bool,
    },
    EnvSetup {
        requirements: Option<String>,
        venv: Option<String>,
        #[serde(default)]
        update_lock: bool,
    },
    EnvConfigure {
        system_site_packages: bool,
        venv: Option<String>,
    },
    WheelhouseCheck {
        path: Option<String>,
    },
    WheelhouseArchive {
        path: Option<String>,
    },
    // Config history & selective restore
    ConfigHistory,
    ConfigRestore {
        revision: String,
        fields: Vec<String>,
        #[serde(default)]
        apply: bool,
        if_current: Option<String>,
    },
    // Data augmentation pipeline (train / eval)
    AugmentList {
        split: String,
    },
    AugmentAdd {
        split: String,
        id: String,
        transform: String,
        target: Option<String>,
        scale: Option<String>,
        entrypoint: Option<String>,
        #[serde(default)]
        parameters: Vec<String>,
        #[serde(default)]
        dry_run: bool,
    },
    AugmentMove {
        split: String,
        id: String,
        before: Option<String>,
    },
    AugmentRemove {
        split: String,
        id: String,
    },
    // Semantic Marks & Supervision rules
    MarksList,
    MarkAdd {
        path: String,
        port: String,
        role: String,
        meaning: String,
        id: Option<String>,
    },
    MarkRemove {
        id: String,
    },
    SuperviseRules,
    SuperviseRuleAdd {
        mark: String,
        rule_kind: String,
        mode: String,
        min: Option<f64>,
        max: Option<f64>,
        weight: Option<f64>,
        target_path: Option<String>,
        axis: Option<u32>,
        plugin: Option<String>,
    },
    SuperviseRuleRemove {
        id: String,
    },
    SupervisePreview,
    // Component & Extension registry
    ComponentList {
        query: Option<String>,
    },
    ComponentDiscover {
        distribution: Option<String>,
    },
    ComponentShow {
        id: String,
    },
    ComponentCheck {
        id: String,
    },
    ComponentScaffold {
        id: String,
        component_kind: String,
        version: String,
        output: String,
    },
    // Assembly & Recipe Bundle
    AssemblyShow {
        #[serde(default)]
        config_only: bool,
    },
    AssemblySet {
        slot: String,
        factory: Option<String>,
        component: Option<String>,
        #[serde(default)]
        dry_run: bool,
    },
    AssemblyRemove {
        slot: String,
        #[serde(default)]
        dry_run: bool,
    },
    AssemblyGenerate {
        output: Option<String>,
    },
    RecipeBundle {
        #[serde(default)]
        graph: bool,
        #[serde(default)]
        scaffold: bool,
        output: String,
        #[serde(default)]
        apply: bool,
        if_plan: Option<String>,
    },
    // Re-sync workspace docs & playground files into built-in local RAG
    SyncLocalRag,
}

fn safe_arg<'a>(value: &'a str, label: &str) -> io::Result<&'a str> {
    let trimmed = value.trim();
    if trimmed.is_empty() || trimmed.len() > 256 || trimmed.chars().any(char::is_control) {
        return Err(invalid(format!("Invalid {label}")));
    }
    Ok(trimmed)
}

fn starter_operator_graph(csv_factory: Option<&str>) -> Value {
    let mut graph = json!({
        "version": 1,
        "nodes": [
            {
                "id": "features",
                "kind": "input",
                "label": "Tabular Features",
                "inputs": [],
                "outputs": ["value"],
                "output_shapes": { "value": [null, 4] },
                "output_dtypes": { "value": "float32" }
            },
            {
                "id": "pad_mask",
                "kind": "input",
                "label": "Padding Mask",
                "inputs": [],
                "outputs": ["value"],
                "output_shapes": { "value": [null, 4] },
                "output_dtypes": { "value": "float32" }
            },
            {
                "id": "hidden_proj",
                "kind": "call",
                "label": "Hidden Linear (4->16)",
                "definition": "proj_in",
                "call_style": "positional",
                "inputs": ["value"],
                "outputs": ["value"]
            },
            {
                "id": "act",
                "kind": "call",
                "label": "GELU Activation",
                "definition": "gelu",
                "call_style": "positional",
                "inputs": ["value"],
                "outputs": ["value"]
            },
            {
                "id": "head_proj",
                "kind": "call",
                "label": "Classifier Head (16->2)",
                "definition": "proj_out",
                "call_style": "positional",
                "inputs": ["value"],
                "outputs": ["value"]
            },
            {
                "id": "logits",
                "kind": "output",
                "label": "Class Logits",
                "output_name": "logits",
                "inputs": ["value"],
                "outputs": [],
                "semantics": { "value": "logits" },
                "metrics": [
                    { "kind": "accuracy", "target": "label", "decision": "argmax" }
                ]
            }
        ],
        "edges": [
            { "from": { "node": "features", "port": "value" }, "to": { "node": "hidden_proj", "port": "value" } },
            { "from": { "node": "hidden_proj", "port": "value" }, "to": { "node": "act", "port": "value" } },
            { "from": { "node": "act", "port": "value" }, "to": { "node": "head_proj", "port": "value" } },
            { "from": { "node": "head_proj", "port": "value" }, "to": { "node": "logits", "port": "value" } }
        ],
        "definitions": [
            {
                "id": "proj_in",
                "factory": "torch.nn:Linear",
                "params": { "in_features": 4, "out_features": 16, "bias": true }
            },
            {
                "id": "gelu",
                "factory": "torch.nn:GELU",
                "params": {}
            },
            {
                "id": "proj_out",
                "factory": "torch.nn:Linear",
                "params": { "in_features": 16, "out_features": 2, "bias": true }
            }
        ],
        "objectives": [
            {
                "output": "logits",
                "target": "label",
                "loss": "cross_entropy",
                "weight": 1.0
            }
        ],
        "training": {
            "mode": "managed-step",
            "optimizer": {
                "factory": "torch.optim:AdamW",
                "params": { "lr": 0.005, "weight_decay": 0.01 }
            }
        }
    });
    if let Some(factory) = csv_factory {
        graph["data"] = json!({
            "factory": factory,
            "binding": "envelope",
            "params": {
                "path": "playground/tabular_demo.csv",
                "batch_size": 16,
                "split": "train",
                "split_weights": { "train": 70, "val": 15, "test": 15 },
                "split_seed": 42,
                "inputs": {
                    "features": ["f1", "f2", "f3", "f4"],
                    "pad_mask": ["m1", "m2", "m3", "m4"]
                },
                "targets": {
                    "label": { "columns": ["label"], "dtype": "int64", "shape": [] }
                }
            }
        });
    }
    graph
}

fn write_if_missing(path: &Path, content: &str, created: &mut Vec<String>, root: &Path) -> io::Result<()> {
    if path.exists() {
        return Ok(());
    }
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)?;
    }
    fs::write(path, content.as_bytes())?;
    if let Ok(rel) = path.strip_prefix(root) {
        created.push(rel.to_string_lossy().replace('\\', "/"));
    }
    Ok(())
}

impl Workspace {
    pub(super) fn cli_toolbox(&self, operation: Operation) -> io::Result<Report> {
        match operation {
            Operation::Doctor => self.execute("doctor", &[]),
            Operation::DiscoverProject => self.execute("discover", &[]),
            Operation::EnvCheck => self.execute("env", &["check"]),
            Operation::EnvDevices => self.execute("env", &["devices"]),
            Operation::EnvLibraries => self.execute("env", &["libraries"]),
            Operation::EnvLock { requirements, refresh } => {
                let mut args = vec!["lock"];
                let req_val;
                if let Some(ref req) = requirements
                    && !req.trim().is_empty()
                {
                    req_val = safe_arg(req, "requirements path")?.to_owned();
                    args.extend(["--requirements", req_val.as_str()]);
                }
                if refresh {
                    args.push("--refresh");
                }
                self.execute("env", &args)
            }
            Operation::EnvSetup { requirements, venv, update_lock } => {
                let mut args = vec!["setup"];
                let req_val;
                let venv_val;
                if let Some(ref req) = requirements
                    && !req.trim().is_empty()
                {
                    req_val = safe_arg(req, "requirements path")?.to_owned();
                    args.extend(["--requirements", req_val.as_str()]);
                }
                if let Some(ref v) = venv
                    && !v.trim().is_empty()
                {
                    venv_val = safe_arg(v, "venv path")?.to_owned();
                    args.extend(["--venv", venv_val.as_str()]);
                }
                if update_lock {
                    args.push("--update-lock");
                }
                self.execute("env", &args)
            }
            Operation::EnvConfigure { system_site_packages, venv } => {
                let mut args = vec![
                    "configure",
                    if system_site_packages {
                        "--system-site-packages"
                    } else {
                        "--isolate-system-site-packages"
                    },
                ];
                let venv_val;
                if let Some(ref v) = venv
                    && !v.trim().is_empty()
                {
                    venv_val = safe_arg(v, "venv path")?.to_owned();
                    args.extend(["--venv", venv_val.as_str()]);
                }
                self.execute("env", &args)
            }
            Operation::WheelhouseCheck { path } => {
                let mut args = vec!["wheelhouse", "check"];
                let p_val;
                if let Some(ref p) = path
                    && !p.trim().is_empty()
                {
                    p_val = safe_arg(p, "wheelhouse path")?.to_owned();
                    args.extend(["--path", p_val.as_str()]);
                }
                self.execute("env", &args)
            }
            Operation::WheelhouseArchive { path } => {
                let mut args = vec!["wheelhouse", "archive"];
                let p_val;
                if let Some(ref p) = path
                    && !p.trim().is_empty()
                {
                    p_val = safe_arg(p, "wheelhouse path")?.to_owned();
                    args.extend(["--path", p_val.as_str()]);
                }
                self.execute("env", &args)
            }
            Operation::ConfigHistory => {
                let report = self.execute("config", &["history"])?;
                if !report.success()
                    && report
                        .diagnostics
                        .iter()
                        .any(|d| d.code == "PROJECT_NOT_INITIALIZED")
                {
                    return Ok(Report::ok(
                        "config_history",
                        json!({"history": [], "uninitialized": true}),
                    ));
                }
                Ok(report)
            }
            Operation::ConfigRestore {
                revision,
                fields,
                apply,
                if_current,
            } => {
                let rev = safe_arg(&revision, "revision")?;
                if fields.is_empty() {
                    return Err(invalid("Select at least one configuration field to restore"));
                }
                let mut owned_args = vec!["restore".to_owned(), rev.to_owned()];
                for field in &fields {
                    owned_args.push("--field".to_owned());
                    owned_args.push(safe_arg(field, "field")?.to_owned());
                }
                if apply {
                    let current = if_current
                        .as_deref()
                        .ok_or_else(|| invalid("Preview config restore first to obtain if_current"))?;
                    owned_args.push("--apply".to_owned());
                    owned_args.push("--if-current".to_owned());
                    owned_args.push(safe_arg(current, "if_current")?.to_owned());
                }
                let refs: Vec<&str> = owned_args.iter().map(String::as_str).collect();
                self.execute("config", &refs)
            }
            Operation::AugmentList { split } => {
                let sp = if split == "eval" { "eval" } else { "train" };
                let report = self.execute("augment", &["list", "--split", sp])?;
                if !report.success()
                    && report
                        .diagnostics
                        .iter()
                        .any(|d| d.code == "PROJECT_NOT_INITIALIZED")
                {
                    return Ok(Report::ok(
                        "augment_list",
                        json!({"split": sp, "steps": [], "uninitialized": true}),
                    ));
                }
                Ok(report)
            }
            Operation::AugmentAdd {
                split,
                id,
                transform,
                target,
                scale,
                entrypoint,
                parameters,
                dry_run,
            } => {
                let sp = if split == "eval" { "eval" } else { "train" };
                let mut owned = vec![
                    "add".to_owned(),
                    safe_arg(&transform, "transform")?.to_owned(),
                    "--split".to_owned(),
                    sp.to_owned(),
                    "--id".to_owned(),
                    safe_arg(&id, "step id")?.to_owned(),
                ];
                if let Some(ref t) = target
                    && !t.trim().is_empty()
                {
                    owned.push("--target".into());
                    owned.push(safe_arg(t, "target")?.into());
                }
                if let Some(ref s) = scale
                    && !s.trim().is_empty()
                {
                    owned.push("--scale".into());
                    owned.push(safe_arg(s, "scale")?.into());
                }
                if let Some(ref ep) = entrypoint
                    && !ep.trim().is_empty()
                {
                    owned.push("--entrypoint".into());
                    owned.push(safe_arg(ep, "entrypoint")?.into());
                }
                for param in &parameters {
                    if !param.trim().is_empty() {
                        owned.push("--param".into());
                        owned.push(safe_arg(param, "parameter")?.into());
                    }
                }
                if dry_run {
                    owned.push("--dry-run".into());
                }
                let refs: Vec<&str> = owned.iter().map(String::as_str).collect();
                self.execute("augment", &refs)
            }
            Operation::AugmentMove { split, id, before } => {
                let sp = if split == "eval" { "eval" } else { "train" };
                let mut owned = vec![
                    "move".to_owned(),
                    safe_arg(&id, "step id")?.to_owned(),
                    "--split".to_owned(),
                    sp.to_owned(),
                ];
                if let Some(ref b) = before
                    && !b.trim().is_empty()
                {
                    owned.push("--before".into());
                    owned.push(safe_arg(b, "before")?.into());
                }
                let refs: Vec<&str> = owned.iter().map(String::as_str).collect();
                self.execute("augment", &refs)
            }
            Operation::AugmentRemove { split, id } => {
                let sp = if split == "eval" { "eval" } else { "train" };
                self.execute("augment", &["remove", safe_arg(&id, "step id")?, "--split", sp])
            }
            Operation::MarksList => {
                let report = self.execute("model", &["marks"])?;
                if !report.success()
                    && report
                        .diagnostics
                        .iter()
                        .any(|d| d.code == "PROJECT_NOT_INITIALIZED")
                {
                    return Ok(Report::ok(
                        "model_marks",
                        json!({"marks": [], "uninitialized": true}),
                    ));
                }
                Ok(report)
            }
            Operation::MarkAdd {
                path,
                port,
                role,
                meaning,
                id,
            } => {
                let mut owned = vec![
                    "mark".to_owned(),
                    "--path".to_owned(),
                    safe_arg(&path, "module path")?.to_owned(),
                    "--port".to_owned(),
                    safe_arg(&port, "port")?.to_owned(),
                    "--role".to_owned(),
                    safe_arg(&role, "role")?.to_owned(),
                    "--meaning".to_owned(),
                    safe_arg(&meaning, "meaning")?.to_owned(),
                ];
                if let Some(ref custom_id) = id
                    && !custom_id.trim().is_empty()
                {
                    owned.push("--id".into());
                    owned.push(safe_arg(custom_id, "mark id")?.into());
                }
                let refs: Vec<&str> = owned.iter().map(String::as_str).collect();
                self.execute("model", &refs)
            }
            Operation::MarkRemove { id } => {
                self.execute("model", &["unmark", "--id", safe_arg(&id, "mark id")?])
            }
            Operation::SuperviseRules => {
                let report = self.execute("model", &["supervise", "rule", "list"])?;
                if !report.success()
                    && report
                        .diagnostics
                        .iter()
                        .any(|d| d.code == "PROJECT_NOT_INITIALIZED")
                {
                    return Ok(Report::ok(
                        "supervise_rule_list",
                        json!({"rules": [], "uninitialized": true}),
                    ));
                }
                Ok(report)
            }
            Operation::SuperviseRuleAdd {
                mark,
                rule_kind,
                mode,
                min,
                max,
                weight,
                target_path,
                axis,
                plugin,
            } => {
                let mut owned = vec![
                    "supervise".to_owned(),
                    "rule".to_owned(),
                    "add".to_owned(),
                    "--mark".to_owned(),
                    safe_arg(&mark, "mark")?.to_owned(),
                    "--kind".to_owned(),
                    safe_arg(&rule_kind, "rule kind")?.to_owned(),
                    "--mode".to_owned(),
                    safe_arg(&mode, "mode")?.to_owned(),
                ];
                if let Some(v) = min {
                    owned.push("--min".into());
                    owned.push(v.to_string());
                }
                if let Some(v) = max {
                    owned.push("--max".into());
                    owned.push(v.to_string());
                }
                if let Some(v) = weight {
                    owned.push("--weight".into());
                    owned.push(v.to_string());
                }
                if let Some(ref tp) = target_path
                    && !tp.trim().is_empty()
                {
                    owned.push("--target-path".into());
                    owned.push(safe_arg(tp, "target_path")?.into());
                }
                if let Some(ax) = axis {
                    owned.push("--axis".into());
                    owned.push(ax.to_string());
                }
                if let Some(ref pl) = plugin
                    && !pl.trim().is_empty()
                {
                    owned.push("--plugin".into());
                    owned.push(safe_arg(pl, "plugin")?.into());
                }
                let refs: Vec<&str> = owned.iter().map(String::as_str).collect();
                self.execute("model", &refs)
            }
            Operation::SuperviseRuleRemove { id } => self.execute(
                "model",
                &["supervise", "rule", "remove", "--id", safe_arg(&id, "rule id")?],
            ),
            Operation::SupervisePreview => self.execute("model", &["supervise", "preview"]),
            Operation::ComponentList { query } => match query {
                Some(ref q) if !q.trim().is_empty() => {
                    self.execute("component", &["list", "--query", safe_arg(q, "query")?])
                }
                _ => self.execute("component", &["list"]),
            },
            Operation::ComponentDiscover { distribution } => match distribution {
                Some(ref dist) if !dist.trim().is_empty() => self.execute(
                    "component",
                    &["discover", "--distribution", safe_arg(dist, "distribution")?],
                ),
                _ => self.execute("component", &["discover"]),
            },
            Operation::ComponentShow { id } => {
                self.execute("component", &["show", safe_arg(&id, "component id")?])
            }
            Operation::ComponentCheck { id } => {
                self.execute("component", &["check", safe_arg(&id, "component id")?])
            }
            Operation::ComponentScaffold {
                id,
                component_kind,
                version,
                output,
            } => self.execute(
                "component",
                &[
                    "scaffold",
                    safe_arg(&id, "component id")?,
                    "--kind",
                    safe_arg(&component_kind, "component kind")?,
                    "--version",
                    safe_arg(&version, "version")?,
                    "--output",
                    safe_arg(&output, "output directory")?,
                ],
            ),
            Operation::AssemblyShow { config_only } => {
                if config_only {
                    self.execute("assembly", &["show", "--config-only"])
                } else {
                    self.execute("assembly", &["show"])
                }
            }
            Operation::AssemblySet {
                slot,
                factory,
                component,
                dry_run,
            } => {
                let mut owned = vec!["set".to_owned(), safe_arg(&slot, "slot")?.to_owned()];
                if let Some(ref f) = factory
                    && !f.trim().is_empty()
                {
                    owned.push("--factory".into());
                    owned.push(safe_arg(f, "factory")?.into());
                } else if let Some(ref c) = component
                    && !c.trim().is_empty()
                {
                    owned.push("--component".into());
                    owned.push(safe_arg(c, "component")?.into());
                } else {
                    return Err(invalid("Specify either a Python factory or a registered component"));
                }
                if dry_run {
                    owned.push("--dry-run".into());
                }
                let refs: Vec<&str> = owned.iter().map(String::as_str).collect();
                self.execute("assembly", &refs)
            }
            Operation::AssemblyRemove { slot, dry_run } => {
                let s = safe_arg(&slot, "slot")?;
                if dry_run {
                    self.execute("assembly", &["remove", s, "--dry-run"])
                } else {
                    self.execute("assembly", &["remove", s])
                }
            }
            Operation::AssemblyGenerate { output } => match output {
                Some(ref out) if !out.trim().is_empty() => {
                    self.execute("assembly", &["generate", "--output", safe_arg(out, "output")?])
                }
                _ => self.execute("assembly", &["generate"]),
            },
            Operation::RecipeBundle {
                graph,
                scaffold,
                output,
                apply,
                if_plan,
            } => {
                let mut owned = vec![
                    "--output".to_owned(),
                    safe_arg(&output, "bundle output")?.to_owned(),
                ];
                if scaffold {
                    owned.push("--scaffold".into());
                } else if graph {
                    owned.push("--graph".into());
                } else {
                    owned.push("--graph".into());
                }
                if apply {
                    let plan_rev = if_plan
                        .as_deref()
                        .ok_or_else(|| invalid("Preview recipe-bundle first to obtain plan revision"))?;
                    owned.push("--apply".into());
                    owned.push("--if-plan".into());
                    owned.push(safe_arg(plan_rev, "if_plan")?.into());
                }
                let refs: Vec<&str> = owned.iter().map(String::as_str).collect();
                self.execute("recipe-bundle", &refs)
            }
            Operation::SyncLocalRag => {
                let synced = self.sync_local_knowledge()?;
                Ok(Report::ok("workspace_knowledge", synced))
            }
        }
    }

    pub(super) fn setup_playground(
        &self,
        load_starter_graph: bool,
        base: Option<&str>,
    ) -> io::Result<Report> {
        let mut created = Vec::new();
        let playground = self.root.join("playground");
        fs::create_dir_all(playground.join("knowledge"))?;

        // 1. Deterministic 64-row tabular CSV dataset (with train/val/test separable signal + padding mask)
        let mut csv = String::from("f1,f2,f3,f4,m1,m2,m3,m4,label,score\n");
        for idx in 0..64 {
            let class = if idx % 2 == 0 { 0 } else { 1 };
            let sign = if class == 1 { 1.0 } else { -1.0 };
            let phase = (idx as f64) * 0.13;
            let f1 = sign * (0.85 + 0.25 * phase.sin());
            let f2 = sign * (0.65 + 0.20 * phase.cos());
            let f3 = 0.30 * (phase * 1.7).sin();
            let f4 = if idx % 5 == 0 { 0.0 } else { sign * 0.45 };
            let m4 = if idx % 5 == 0 { 0 } else { 1 };
            let score = 0.5 * f1 + 0.35 * f2 + 0.15 * f4;
            csv.push_str(&format!(
                "{f1:.4},{f2:.4},{f3:.4},{f4:.4},1,1,1,{m4},{class},{score:.4}\n"
            ));
        }
        write_if_missing(&playground.join("tabular_demo.csv"), &csv, &mut created, &self.root)?;

        // 2. Ready-to-import PyTorch model for testing Forward-Observation Model Import (`ImportModel`)
        let legacy_py = "\
\"\"\"Sample native PyTorch module for testing Model-Maven forward-observation import.\"\"\"
import torch
from torch import nn


class LegacyResidualEncoder(nn.Module):
    def __init__(self, in_dim: int = 4, hidden: int = 16, num_classes: int = 2):
        super().__init__()
        self.stem = nn.Linear(in_dim, hidden)
        self.norm = nn.LayerNorm(hidden)
        self.act = nn.GELU()
        self.head = nn.Linear(hidden, num_classes)

    def forward(self, features):
        h = self.act(self.norm(self.stem(features)))
        return self.head(h)


def build_legacy_encoder():
    return LegacyResidualEncoder()


def example_features():
    torch.manual_seed(7)
    return {\"args\": (), \"kwargs\": {\"features\": torch.randn(8, 4, dtype=torch.float32)}}
";
        write_if_missing(&playground.join("legacy_mlp.py"), legacy_py, &mut created, &self.root)?;

        // 3. Ensure CSV batch adapter exists if user wants immediate CSV binding execution
        let mut csv_factory = Some("model_csv:batch".to_owned());
        if let Ok(preview) = self.csv_template(None)
            && preview.success()
        {
            if let Some(factory) = preview.data["factory"].as_str() {
                csv_factory = Some(factory.to_owned());
            }
            if preview.data["existing"] != true
                && let Some(plan) = preview.data["plan_revision"].as_str()
                && let Ok(applied) = self.csv_template(Some(plan))
                && applied.success()
            {
                let file = applied.data["path"]
                    .as_str()
                    .unwrap_or("model_csv.py")
                    .to_owned();
                created.push(file);
            }
        }

        // 4. Domain RAG notes for immediate Evidence Citation & Contract Binding
        let note_contracts = "\
# Tabular Classifier & Padding Contract Specification

## Input & Output Contracts
- `features`: shape `[null, 4]`, dtype `float32`, normalized sensor measurements (`f1..f4`).
- `pad_mask`: shape `[null, 4]`, dtype `float32`, binary validity mask (`1` = valid, `0` = padded).
- `logits`: shape `[null, 2]`, semantic role `logits`, supervised with `cross_entropy` against `label` (`int64`).

## Masked Padding Invariance Rule
When `f4` is masked (`m4 == 0`), altering padded values (`fill = 9.0`) MUST NOT change `logits` beyond `atol = 1e-5`.
Declare a `masked_padding` contract citing this specification before formal Python delivery.
";
        write_if_missing(
            &playground.join("knowledge/padding_contract_spec.md"),
            note_contracts,
            &mut created,
            &self.root,
        )?;

        let note_experiments = "\
# Controlled Experiment & Scheduler Playbook

## Hypothesis Verification Protocol
1. Capture a deterministic batch (`capture_batch`) on `playground/tabular_demo.csv`.
2. Run a `single_update` check (`--trial-one`) to confirm loss decreases on step 1 without NaN gradients.
3. Run a `mechanism` check (`3` updates) observing `proj_in` and `proj_out` gradient norms and activation shifts.
4. Compare `GELU` vs `ReLU` or `LayerNorm` variants on the `val` holdout split (`minimum_gain >= 0.01` on `accuracy`).
5. Preview `CosineAnnealingLR` (`T_max = 50`, `lr = 0.005`) before launching background supervised training.
";
        write_if_missing(
            &playground.join("knowledge/experiment_playbook.md"),
            note_experiments,
            &mut created,
            &self.root,
        )?;

        let rag = self
            .sync_local_knowledge()
            .unwrap_or_else(|e| json!({"status": "skipped", "reason": e.to_string()}));

        let mut view = None;
        if load_starter_graph {
            let current_base = match base {
                Some(b) => b.to_owned(),
                None => {
                    let saved = self.saved()?;
                    let storage = self.storage(false)?;
                    let draft = self.load(storage.as_deref(), saved)?;
                    Self::revision(&draft)
                }
            };
            let graph = starter_operator_graph(csv_factory.as_deref());
            let req_id = format!("playground-init-{}", &sha(current_base.as_bytes())[..16]);
            let edited = self.edit(&current_base, req_id, Edit::Replace(graph))?;
            if !edited.success() {
                return Ok(edited);
            }
            view = Some(edited.data["view"].clone());
        }

        Ok(Report::ok(
            "workspace_playground",
            json!({
                "created_files": created,
                "csv_path": "playground/tabular_demo.csv",
                "import_module": "playground.legacy_mlp",
                "import_callable": "build_legacy_encoder",
                "knowledge_sync": rag,
                "view": view,
            }),
        ))
    }
}
