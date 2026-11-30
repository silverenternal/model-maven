use super::{runtime::write_state, *};
use std::collections::{BTreeSet, HashSet};

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Inputs {
    factory: String,
    #[serde(default)]
    arguments: serde_json::Map<String, Value>,
    batch: String,
    #[serde(default)]
    batch_arguments: serde_json::Map<String, Value>,
}

fn parameter_args(output: &mut Vec<String>, flag: &str, values: &serde_json::Map<String, Value>) {
    for (key, value) in values {
        output.extend([flag.to_owned(), format!("{key}={value}")]);
    }
}

fn ports(tree: &Value) -> io::Result<Vec<String>> {
    let fields = tree["items"]
        .as_object()
        .filter(|_| {
            tree["kind"] == "dict"
                && tree["items_truncated"] == false
                && tree["keys_all_strings"] == true
        })
        .ok_or_else(|| {
            invalid("Use a representative batch with flat tensor inputs and outputs.")
        })?;
    if fields.is_empty()
        || fields.len() > 32
        || fields.values().any(|field| field["kind"] != "tensor")
    {
        return Err(invalid("Import needs one to 32 named, flat tensor ports."));
    }
    Ok(fields.keys().cloned().collect())
}

fn positional_ports(tree: &Value, prefix: &str) -> io::Result<Vec<String>> {
    let fields = tree["items"]
        .as_array()
        .filter(|_| tree["truncated"] == 0)
        .ok_or_else(|| invalid("The positional signature is incomplete."))?;
    if fields.is_empty()
        || fields.len() > 32
        || fields.iter().any(|field| field["kind"] != "tensor")
    {
        return Err(invalid(
            "Use one to 32 flat tensors; nested or non-tensor ports need an explicit Python adapter.",
        ));
    }
    Ok((1..=fields.len())
        .map(|slot| format!("{prefix}_{slot}"))
        .collect())
}

impl Workspace {
    pub(super) fn import_defaults(&self) -> io::Result<Report> {
        use crate::{adapters::project_config::FileProjectConfigStore, ports::ProjectConfigStore};
        let config = FileProjectConfigStore
            .load(&self.root)
            .map_err(invalid)?
            .unwrap_or(Value::Null);
        let storage = self.storage(false)?;
        let draft = self.load(storage.as_deref(), self.saved()?)?;
        Ok(Report::ok(
            "workspace_import_model",
            json!({
                "factory":config["model"], "arguments":config["model_params"], "batch":config["batch"].as_str().or(draft.graph["data"]["factory"].as_str()),
                "batch_arguments":config.get("batch_params").or_else(|| draft.graph["data"].get("params"))
            }),
        ))
    }

    pub(super) fn preview_import(&self, base: &str, inputs: Inputs) -> io::Result<Report> {
        let storage = self.storage(true)?.expect("workspace storage initialized");
        let draft = self.load(Some(&storage), self.saved()?)?;
        if Self::revision(&draft) != base {
            return Err(invalid("The workspace changed before import."));
        }
        let environment = self.runtime_key()?;
        let dir = tempfile::tempdir_in(&storage)?;
        let batch_file = dir.path().join("batch.json");
        let batch_path = batch_file
            .to_str()
            .ok_or_else(|| invalid("Unsupported batch snapshot path"))?;
        let mut checker = self.clone();
        checker.seed = checker.seed.or(Some(0));
        let mut common = vec!["--model".into(), inputs.factory.clone()];
        parameter_args(&mut common, "--model-param", &inputs.arguments);
        let mut probe = vec![
            "probe".into(),
            "--batch".into(),
            inputs.batch.clone(),
            "--batch-binding".into(),
            "envelope".into(),
        ];
        probe.extend(common);
        parameter_args(&mut probe, "--batch-param", &inputs.batch_arguments);
        probe.extend(["--capture-input-to".into(), batch_path.into()]);
        let original = checker.execute(
            "model",
            &probe.iter().map(String::as_str).collect::<Vec<_>>(),
        )?;
        if !original.success() {
            return Ok(original);
        }
        let observed_inputs = &original.data["inputs"]["items"];
        let args = &observed_inputs["args"];
        let positional = args["items"]
            .as_array()
            .is_some_and(|items| !items.is_empty());
        let input_names = if positional {
            if observed_inputs["kwargs"]["items"]
                .as_object()
                .is_none_or(|fields| !fields.is_empty())
            {
                return Err(invalid(
                    "Mixed positional and keyword batches need an explicit Python adapter.",
                ));
            }
            positional_ports(args, "input")?
        } else {
            ports(&observed_inputs["kwargs"])?
        };
        let output_fields = &original.data["outputs"];
        let (output_names, output_style) = match output_fields["kind"].as_str() {
            Some("tensor") => (vec!["output".into()], None),
            Some("tuple" | "list") => {
                (positional_ports(output_fields, "output")?, Some("sequence"))
            }
            Some("dict") => (ports(output_fields)?, Some("mapping")),
            _ => {
                return Err(invalid(
                    "Use a tensor, tuple, list or dictionary of flat tensors for the output.",
                ));
            }
        };
        let observed_digest = original.data["batch_content"]["digest"]
            .as_str()
            .ok_or_else(|| invalid("The batch does not support reproducible input capture."))?;
        let calls = original.data["calls"]
            .as_array()
            .ok_or_else(|| invalid("The forward call graph is unavailable."))?;
        let mut inspect_args_owned = Vec::from([
            "inspect".to_owned(),
            "--model".to_owned(),
            inputs.factory.clone(),
        ]);
        parameter_args(&mut inspect_args_owned, "--model-param", &inputs.arguments);
        let inspected = checker.execute(
            "model",
            &inspect_args_owned
                .iter()
                .map(String::as_str)
                .collect::<Vec<_>>(),
        )?;
        if !inspected.success() {
            return Ok(inspected);
        }
        let seen: HashSet<_> = calls
            .iter()
            .flat_map(|call| call["paths"].as_array().into_iter().flatten())
            .filter_map(Value::as_str)
            .collect();
        let mut replacements = Vec::new();
        let mut sources = serde_json::Map::new();
        for module in inspected.data["modules"].as_array().into_iter().flatten() {
            let Some(path) = module["path"].as_str() else {
                continue;
            };
            let site = &module["construction_site"];
            let file = site["file"]
                .as_str()
                .and_then(|file| Path::new(file).strip_prefix(&self.root).ok())
                .and_then(Path::to_str)
                .map(|file| file.replace('\\', "/"));
            if let Some(file) = file.as_deref()
                && !sources.contains_key(file)
                && let Ok(source) = self.open_source(file)
                && source.success()
            {
                sources.insert(
                    file.into(),
                    json!({"path":file,"sha256":source.data["revision"]}),
                );
            }
            let paths: Vec<_> = module["aliases"]
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(Value::as_str)
                .filter_map(|alias| alias.strip_prefix("model."))
                .collect();
            let built_in = calls.iter().any(|call| {
                call["paths"]
                    .as_array()
                    .is_some_and(|paths| paths.iter().any(|part| part == path))
                    && call["implementation"]["qualified_type"]
                        .as_str()
                        .is_some_and(|class| class.starts_with("torch.nn."))
            });
            if seen.contains(path)
                && built_in
                && !paths.is_empty()
                && let Some(params) = module["editable_params"].as_object()
            {
                replacements.push(json!({
                    "paths":paths, "factory":format!("torch.nn:{}", module["type"].as_str().unwrap_or_default()),
                    "params":params,"observed_params":params,"file":file,"line":site["line"]
                }));
            }
        }
        let mut used: BTreeSet<_> = input_names.iter().chain(&output_names).cloned().collect();
        let fresh = |label: &str, used: &mut BTreeSet<String>| {
            let mut id = label.to_owned();
            let mut i = 2;
            while !used.insert(id.clone()) {
                id = format!("{label}_{i}");
                i += 1;
            }
            id
        };
        let wrapper = fresh("imported_model", &mut used);
        let observed: Vec<_> = calls.iter().take(160).map(|call| json!({
            "path":call["paths"].get(0), "aliases":call["alias_paths"], "index":call["invocation_index"],
            "id":call["invocation_id"], "links":call["input_tensor_matches"],
            "file":call["implementation"]["source_file"], "line":call["implementation"]["declaration_line"],
        })).collect();
        let mut nodes: Vec<_> = input_names
            .iter()
            .map(|name| json!({"id":name,"kind":"input","outputs":["value"]}))
            .collect();
        let mut call = json!({"id":wrapper,"kind":"call","label":inputs.factory,"definition":"original",
            "inputs":input_names,"outputs":output_names,"call_style":if positional {"positional"} else {"keyword"}});
        if let Some(style) = output_style {
            call["output_style"] = json!(style);
        }
        nodes.push(call);
        let mut edges: Vec<_> = input_names.iter().map(|port| json!({"from":{"node":port,"port":"value"},"to":{"node":wrapper,"port":port}})).collect();
        for output in &output_names {
            let id = if input_names.contains(output) {
                fresh("output", &mut used)
            } else {
                output.clone()
            };
            nodes.push(json!({"id":id,"kind":"output","inputs":["value"],"output_name":output}));
            edges.push(
                json!({"from":{"node":wrapper,"port":output},"to":{"node":id,"port":"value"}}),
            );
        }
        let mut graph = json!({"version":1,"nodes":nodes,"edges":edges,"definitions":[{"id":"original",
            "factory":"model_maven:imported_model","params":{"original":inputs.factory,"arguments":inputs.arguments,"replacements":replacements,
                "observed":{"calls":observed,"truncated":original.data["trace_truncated"] == true || calls.len() > 160}
            }}],"data":{"factory":inputs.batch,"params":inputs.batch_arguments,"binding":"envelope"}});
        if positional {
            graph["positional_inputs"] = json!(input_names);
        }
        if serde_json::to_vec(&graph)?.len() > GRAPH_LIMIT {
            return Err(invalid(
                "This observed graph exceeds the import size limit.",
            ));
        }
        let (file, digest) = scratch(&graph)?;
        let config = self.config_revision()?;
        let candidate = checker.execute(
            "graph-draft-probe",
            &[
                "--graph",
                file.path()
                    .to_str()
                    .ok_or_else(|| invalid("Invalid import path"))?,
                "--if-graph",
                &digest,
                "--if-config",
                &config,
                "--snapshot",
                batch_path,
                "--input-sha256",
                observed_digest,
            ],
        )?;
        let a = &original.data["named_output_observations"];
        let b = &candidate.data["named_output_observations"];
        let same_input =
            candidate.data["batch_content"]["digest"].as_str() == Some(observed_digest);
        let matched = candidate.success()
            && same_input
            && output_names.iter().all(|name| {
                a[name]["bytes_sha256"].is_string()
                    && a[name]["bytes_sha256"] == b[name]["bytes_sha256"]
                    && a[name]["shape"] == b[name]["shape"]
                    && a[name]["dtype"] == b[name]["dtype"]
            });
        let proof = json!({"same_input":same_input,"output_values_match":matched,"inputs":input_names,"positional":positional,
            "outputs":output_names,"output_style":output_style.unwrap_or("tensor"),
            "diagnostics":candidate.diagnostics});
        let plan = json!({"base":base,"environment":environment,"graph":graph,"sources":sources,"proof":proof});
        let id = Self::graph_identity(&plan);
        if matched {
            let _guard = lock(&storage)?;
            write_state(
                &storage.join("model-import.json"),
                &json!({"id":id,"plan":plan}),
            )?;
        }
        Ok(Report::ok(
            "workspace_import_model",
            json!({"id":id,"graph":graph,"proof":proof,"eligible":matched}),
        ))
    }

    pub(super) fn compare_import(
        &self,
        base: &str,
        node: &str,
        capture: &str,
    ) -> io::Result<Report> {
        let storage = self.storage(false)?;
        let draft = self.load(storage.as_deref(), self.saved()?)?;
        if Self::revision(&draft) != base {
            return Err(invalid(
                "The model changed. Open the current draft to compare.",
            ));
        }
        let definition = draft.graph["nodes"]
            .as_array()
            .into_iter()
            .flatten()
            .find(|row| row["id"] == node)
            .and_then(|row| row["definition"].as_str());
        let parameters = draft.graph["definitions"]
            .as_array()
            .into_iter()
            .flatten()
            .find(|row| {
                row["id"].as_str() == definition && row["factory"] == "model_maven:imported_model"
            })
            .map(|row| &row["params"])
            .ok_or_else(|| invalid("Select the imported model in the current draft."))?;
        let (snapshot, receipt) = self.capture(capture)?;
        let mut checker = self.clone();
        checker.seed = receipt.seed.or(self.seed).or(Some(0));
        let factory = parameters["original"]
            .as_str()
            .ok_or_else(|| invalid("The original model factory is missing."))?;
        let mut arguments = vec![
            "probe".into(),
            "--model".into(),
            factory.into(),
            "--replay-input-from".into(),
            snapshot
                .to_str()
                .ok_or_else(|| invalid("Invalid snapshot path"))?
                .into(),
            "--if-input-content".into(),
            receipt.input.clone(),
        ];
        let data = &draft.graph["data"];
        let batch = data["factory"]
            .as_str()
            .ok_or_else(|| invalid("Bind a batch source before comparing the import."))?;
        arguments.extend([
            "--batch".into(),
            batch.into(),
            "--batch-binding".into(),
            data["binding"].as_str().unwrap_or("envelope").into(),
        ]);
        if let Some(params) = data["params"].as_object() {
            parameter_args(&mut arguments, "--batch-param", params);
        }
        if let Some(params) = parameters["arguments"].as_object() {
            parameter_args(&mut arguments, "--model-param", params);
        }
        let baseline = checker.execute(
            "model",
            &arguments.iter().map(String::as_str).collect::<Vec<_>>(),
        )?;
        let candidate = checker.measure_saved_graph(&draft.graph, capture)?;
        let current = self.load(storage.as_deref(), self.saved()?)?;
        if Self::revision(&current) != base {
            return Err(invalid(
                "The model changed while the comparison was running.",
            ));
        }
        let matched = baseline.success()
            && candidate.success()
            && baseline.data["batch_content"]["digest"] == receipt.input
            && candidate.data["batch_content"]["digest"] == receipt.input;
        let original = &baseline.data["named_output_observations"];
        let modified = &candidate.data["named_output_observations"];
        let measurements: Vec<_> = original.as_object().into_iter().flatten().map(|(port, output)| {
            let current = &modified[port];
            json!({"port":port,"original_mean":output["mean"],"candidate_mean":current["mean"],
                "same_values":current["bytes_sha256"].as_str().map(|hash| output["bytes_sha256"] == hash)})
        }).collect();
        Ok(Report::ok(
            "workspace_import_model",
            json!({"matched":matched,
            "measurements":measurements,"input_digest":receipt.input,
            "diagnostics":[baseline.diagnostics,candidate.diagnostics]}),
        ))
    }

    pub(super) fn import_model(
        &self,
        base: &str,
        plan: &str,
        request_id: String,
    ) -> io::Result<Report> {
        let storage = self
            .storage(false)?
            .ok_or_else(|| invalid("Review an import first."))?;
        let doc: Value = serde_json::from_slice(
            &read(&storage.join("model-import.json"), STATE_LIMIT)?
                .ok_or_else(|| invalid("Review an import first."))?,
        )?;
        let checked = &doc["plan"];
        if doc["id"] != plan
            || Self::graph_identity(checked) != plan
            || checked["base"] != base
            || checked["environment"] != self.runtime_key()?
            || !self.observed_factories_current(&checked["sources"])
        {
            return Err(invalid(
                "The import preview or its original source changed. Preview the import again.",
            ));
        }
        self.edit(base, request_id, Edit::Replace(checked["graph"].clone()))
    }
}
