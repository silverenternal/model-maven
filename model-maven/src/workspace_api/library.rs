use super::{runtime::write_state, *};

const FORMAT: &str = "model-maven-local-subgraph-v1";
const LIBRARY_LIMIT: usize = 32;

#[derive(Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub(crate) enum Operation {
    List,
    Save {
        base: String,
        title: String,
        nodes: Vec<String>,
        capture: String,
    },
    Import {
        card: Value,
    },
    Insert {
        base: String,
        id: String,
        prefix: String,
        mapping: Value,
        factories: Value,
        review: Option<String>,
        capture: Option<String>,
        request_id: Option<String>,
    },
}

fn cards(path: &Path) -> io::Result<Vec<Value>> {
    read(path, STATE_LIMIT)?
        .map(|bytes| serde_json::from_slice(&bytes).map_err(invalid))
        .transpose()
        .map(Option::unwrap_or_default)
}

fn ok(data: Value) -> Report {
    Report::ok("workspace_subgraphs", data)
}

impl Workspace {
    fn save_library_card(&self, storage: &Path, card: Value) -> io::Result<Report> {
        let content = &card["content"];
        if content["format"] != FORMAT
            || content["subgraph"]["version"] != 1
            || content["title"]
                .as_str()
                .is_none_or(|title| title.is_empty() || title.len() > 160)
            || card["id"] != sha(&serde_json::to_vec(content)?)
            || serde_json::to_vec(&card)?.len() > GRAPH_LIMIT
        {
            return Err(invalid("The subgraph card has an invalid type or identity"));
        }
        let _guard = lock(storage)?;
        let path = storage.join("subgraphs.json");
        let mut current = cards(&path)?;
        if let Some(previous) = current.iter().find(|row| row["id"] == card["id"]) {
            return Ok(ok(json!({"card":previous})));
        }
        if current.len() >= LIBRARY_LIMIT {
            return Err(invalid("The local subgraph library reached its card limit"));
        }
        current.push(card.clone());
        write_state(&path, &json!(current))?;
        Ok(ok(json!({"card":card})))
    }

    fn library_sources(&self, content: &Value) -> io::Result<()> {
        for citation in content["sources"].as_array().into_iter().flatten() {
            if self
                .knowledge_path()
                .is_none_or(|config| crate::ai::verify_citation(&config, citation).is_err())
            {
                return Err(invalid(
                    "A linked NewEra source is unavailable or has been withdrawn",
                ));
            }
        }
        Ok(())
    }

    pub(super) fn subgraph_library(&self, operation: Operation) -> io::Result<Report> {
        if matches!(&operation, Operation::List) {
            let rows = self
                .storage(false)?
                .map(|path| cards(&path.join("subgraphs.json")))
                .transpose()?
                .unwrap_or_default();
            return Ok(ok(json!({"cards":rows})));
        }
        let storage = self.storage(true)?.expect("workspace storage initialized");
        match operation {
            Operation::List => unreachable!(),
            Operation::Import { card } => self.save_library_card(&storage, card),
            Operation::Save {
                base,
                title,
                nodes,
                capture,
            } => {
                let draft = self.load(Some(&storage), self.saved()?)?;
                if Self::revision(&draft) != base {
                    return Err(invalid("The draft changed before preparing the subgraph"));
                }
                let trial = draft.graph["training"].is_object()
                    && draft.graph["objectives"]
                        .as_array()
                        .is_some_and(|rows| !rows.is_empty());
                let measured = self.probe(&base, Some(&capture), trial, None, None)?;
                if !measured.success() {
                    return Ok(measured);
                }
                let portable = crate::ai::extract_local_subgraph(
                    &draft.graph,
                    &json!(nodes),
                    &measured.data,
                )
                .ok_or_else(|| {
                    invalid(
                        "Select two to twelve verified internal blocks with compatible boundaries",
                    )
                })?;
                let sources = draft.graph["contracts"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .filter_map(|item| {
                        item["evidence"]["citation"]
                            .as_object()
                            .map(|citation| json!(citation))
                    })
                    .collect::<Vec<_>>();
                let content = json!({"format":FORMAT,"title":title.trim(),"subgraph":portable,
                    "sources":sources,"observed_outputs":measured.data["named_output_observations"],
                    "verification":{"graph":measured.data["draft_graph_content_sha256"],
                    "capture":measured.data["input_digest"],"updates":measured.data["optimizer_updates"]}});
                self.library_sources(&content)?;
                self.save_library_card(
                    &storage,
                    json!({"id":sha(&serde_json::to_vec(&content)?),"content":content}),
                )
            }
            Operation::Insert {
                base,
                id,
                prefix,
                mapping,
                mut factories,
                review,
                capture,
                request_id,
            } => {
                let card = cards(&storage.join("subgraphs.json"))?
                    .into_iter()
                    .find(|row| row["id"] == id)
                    .ok_or_else(|| invalid("Select a saved subgraph card"))?;
                let content = &card["content"];
                self.library_sources(content)?;
                let draft = self.load(Some(&storage), self.saved()?)?;
                if Self::revision(&draft) != base {
                    return Err(invalid("The draft changed before mapping the subgraph"));
                }
                let runtime = self.experience_runtime(&draft.graph)?;
                for factory in factories
                    .as_object_mut()
                    .into_iter()
                    .flatten()
                    .filter_map(|(_, entry)| entry.as_object_mut())
                {
                    factory.insert("runtime_version".into(), runtime["pytorch_version"].clone());
                }
                let plan = crate::ai::adapt_local_subgraph(&content["subgraph"], &json!({
                    "graph":draft.graph,"prefix":prefix,"mapping":mapping,"factories":factories,"runtime":runtime,
                })).map_err(invalid)?;
                let operations = plan["operations"]
                    .as_array()
                    .ok_or_else(|| invalid("Subgraph operations are unavailable"))?;
                let preview = self.candidate(&draft.graph, operations)?;
                if !preview.success() {
                    return Ok(preview);
                }
                let key = sha(&serde_json::to_vec(&json!([
                    id,
                    base,
                    plan,
                    self.runtime_key()?
                ]))?);
                let Some(review) = review else {
                    return Ok(ok(
                        json!({"confirmation":key,"plan":plan,"graph":preview.data["graph"]}),
                    ));
                };
                if review != key {
                    return Err(invalid("Review the current subgraph mapping again"));
                }
                let capture = capture
                    .as_deref()
                    .ok_or_else(|| invalid("Capture a real destination batch before inserting"))?;
                let trial = plan["minimum_retest"] == "one_update";
                let check = self.probe(&base, Some(capture), trial, Some(operations), None)?;
                if !check.success() {
                    return Ok(check);
                }
                self.library_sources(content)?;
                let request_id = request_id
                    .ok_or_else(|| invalid("The insertion is missing its operation ID"))?;
                let mut report =
                    self.edit(&base, request_id, Edit::Operations(operations.clone()))?;
                if report.success() {
                    report.data["check"] = check.data;
                    report.data["source_card"] = json!(id);
                }
                Ok(report)
            }
        }
    }
}
