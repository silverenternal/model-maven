//! Typed local client for NewEra's reviewed import and index-publication workflow.
use super::{Failure, QueryClient, clean, identifier, lower_hex};
use fs2::FileExt;
use serde_json::{Value, json};
use std::collections::BTreeSet;
use std::fs::{self, File, OpenOptions};
use std::io::{self, Read, Write};
use std::path::Path;

fn hex(input: &Value, field: &str) -> Result<String, Failure> {
    input[field]
        .as_str()
        .filter(|id| identifier(id))
        .map(str::to_owned)
        .ok_or(Failure::InvalidResponse)
}

fn digest(input: &Value, field: &str) -> Result<String, Failure> {
    input[field]
        .as_str()
        .filter(|id| id.len() == 64 && id.bytes().all(lower_hex))
        .map(str::to_owned)
        .ok_or(Failure::InvalidResponse)
}

fn records(input: &Value) -> Result<Vec<&str>, Failure> {
    let entries = input["record_ids"]
        .as_array()
        .ok_or(Failure::InvalidResponse)?;
    let ids: Vec<_> = entries
        .iter()
        .filter_map(|value| {
            let id = value.as_str()?;
            let digest = id.strip_prefix("urn:newera:record:")?;
            (digest.len() == 64 && digest.bytes().all(lower_hex)).then_some(id)
        })
        .collect();
    if ids.len() != entries.len()
        || !(1..=16).contains(&ids.len())
        || ids.iter().collect::<std::collections::HashSet<_>>().len() != ids.len()
    {
        return Err(Failure::InvalidResponse);
    }
    Ok(ids)
}

fn read_publication(path: &Path, limit: u64) -> Result<Value, Failure> {
    if !fs::symlink_metadata(path)
        .is_ok_and(|metadata| metadata.is_file() && metadata.len() <= limit)
    {
        return Err(Failure::InvalidConfig);
    }
    let mut options = OpenOptions::new();
    options.read(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.custom_flags(libc::O_NOFOLLOW);
    }
    let file: File = options.open(path).map_err(|_| Failure::Unavailable)?;
    let mut bytes = Vec::new();
    file.take(limit + 1)
        .read_to_end(&mut bytes)
        .map_err(|_| Failure::Unavailable)?;
    if bytes.len() as u64 > limit {
        return Err(Failure::InvalidResponse);
    }
    serde_json::from_slice(&bytes).map_err(|_| Failure::InvalidResponse)
}

fn prepare_file(path: &Path, body: &[u8]) -> Result<tempfile::NamedTempFile, Failure> {
    let parent = path.parent().ok_or(Failure::InvalidConfig)?;
    let mut file = tempfile::NamedTempFile::new_in(parent).map_err(|_| Failure::Unavailable)?;
    file.write_all(body)
        .and_then(|_| file.as_file().sync_all())
        .map_err(|_| Failure::Unavailable)?;
    Ok(file)
}

fn lock_config(path: &Path) -> Result<File, Failure> {
    let parent = path.parent().ok_or(Failure::InvalidConfig)?;
    let lock_name = format!(
        "{}.lock",
        path.file_name()
            .and_then(|name| name.to_str())
            .ok_or(Failure::InvalidConfig)?
    );
    let mut options = OpenOptions::new();
    options.create(true).truncate(false).read(true).write(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600).custom_flags(libc::O_NOFOLLOW);
    }
    let lock = options
        .open(parent.join(lock_name))
        .map_err(|_| Failure::InvalidConfig)?;
    lock.try_lock_exclusive().map_err(|_| Failure::Busy)?;
    Ok(lock)
}

fn update_local_scope(path: &Path, action: &str, input: &Value) -> Result<Value, Failure> {
    let _lock = lock_config(path)?;
    let config = super::read_config(path)?;
    if input["if_snapshot"] != config.expected_snapshot_id {
        return Err(Failure::SnapshotMismatch);
    }
    let workspace = config.workspace.as_ref().ok_or(Failure::InvalidConfig)?;
    let selected = input["path"]
        .as_str()
        .filter(|value| !value.chars().any(char::is_control))
        .map(Path::new)
        .filter(|value| super::workspace::relative_file(value))
        .ok_or(Failure::InvalidResponse)?;
    let mut raw = read_publication(path, 8192)?;
    let mut retired = raw["workspace"]["retired_records"]
        .as_array()
        .cloned()
        .unwrap_or_default();
    let sources = raw["workspace"]["sources"]
        .as_array_mut()
        .ok_or(Failure::InvalidConfig)?;
    let index = sources.iter().position(|row| row["path"] == input["path"]);
    let mut previous = Value::Null;
    let next = match action {
        "register" if index.is_none() => {
            workspace.candidate_digest(selected).ok_or(Failure::Authorization)?;
            sources.push(json!({"path":selected,"record":null,"content_sha256":null}));
            json!(selected)
        }
        "withdraw" | "rename" => {
            let index = index.ok_or(Failure::Authorization)?;
            let source = &sources[index];
            if source["record"] != input["if_record"] {
                return Err(Failure::SnapshotMismatch);
            }
            previous = source["record"].clone();
            if previous.is_string() && !retired.contains(&previous) {
                retired.push(previous.clone());
            }
            if action == "rename" {
                let destination = input["new_path"].as_str()
                    .filter(|value| !value.chars().any(char::is_control))
                    .map(Path::new)
                    .filter(|value| *value != selected && super::workspace::relative_file(value))
                    .ok_or(Failure::InvalidResponse)?;
                if sources.iter().any(|row| row["path"] == input["new_path"]) {
                    return Err(Failure::Authorization);
                }
                let digest = workspace.candidate_digest(destination).ok_or(Failure::Authorization)?;
                if source["content_sha256"].as_str().is_some_and(|value| value != digest) {
                    return Err(Failure::SnapshotMismatch);
                }
                sources[index] = json!({"path":destination,"record":null,"content_sha256":null});
                json!(destination)
            } else {
                sources.remove(index);
                Value::Null
            }
        }
        _ => return Err(Failure::InvalidResponse),
    };
    raw["workspace"]["retired_records"] = json!(retired);
    let body = serde_json::to_vec(&raw).map_err(|_| Failure::InvalidConfig)?;
    let update = prepare_file(path, &body)?;
    super::read_config(update.path())?;
    update.persist(path).map_err(|_| Failure::Unavailable)?;
    crate::adapters::sync_directory(path.parent().ok_or(Failure::InvalidConfig)?)
        .map_err(|_| Failure::Unavailable)?;
    Ok(json!({"status":if next.is_null() {"withdrawn"} else {"pending_index"},
        "path":next,"retired_record":previous,"snapshot_id":config.expected_snapshot_id}))
}

fn track(path: &Path, client: &QueryClient, input: &Value) -> Result<Value, Failure> {
    if input["if_snapshot"] != client.config.expected_snapshot_id {
        return Err(Failure::SnapshotMismatch);
    }
    let record = input["record_id"]
        .as_str()
        .filter(|record| {
            client
                .config
                .design_sources
                .iter()
                .any(|source| source.record_ids.iter().any(|id| id == record))
        })
        .ok_or(Failure::Authorization)?;
    let file = input["path"]
        .as_str()
        .map(Path::new)
        .ok_or(Failure::InvalidResponse)?;
    let digest = client
        .config
        .workspace
        .as_ref()
        .filter(|scope| !scope.retired(record))
        .and_then(|scope| scope.reviewed_digest(file))
        .ok_or(Failure::Authorization)?;
    let original = read_publication(path, 8192)?;
    let mut query = super::project_query("Verify the reviewed workspace source revision", None);
    query["include_record_ids"] = json!([record]);
    let publication = client.query(query)?;
    let matched = publication.result["hits"]
        .as_array()
        .into_iter()
        .flatten()
        .any(|hit| hit["record_stable_id"] == record && hit["citation"]["record_sha256"] == digest);
    if !matched {
        return Err(Failure::SnapshotMismatch);
    }
    client.confirm_live(&publication)?;
    let _lock = lock_config(path)?;
    let config = super::read_config(path)?;
    let mut updated = read_publication(path, 8192)?;
    if original != updated
        || config.expected_snapshot_id != client.config.expected_snapshot_id
        || config
            .workspace
            .as_ref()
            .and_then(|scope| scope.reviewed_digest(file))
            .as_ref()
            != Some(&digest)
    {
        return Err(Failure::SnapshotMismatch);
    }
    let source = updated["workspace"]["sources"]
        .as_array_mut()
        .and_then(|sources| {
            sources
                .iter_mut()
                .find(|source| source["path"] == input["path"])
        })
        .ok_or(Failure::Authorization)?;
    let previous = source["record"].clone();
    source["record"] = json!(record);
    source["content_sha256"] = json!(digest);
    let mut retired = updated["workspace"]["retired_records"]
        .as_array()
        .cloned()
        .unwrap_or_default();
    if previous.is_string() && previous != record {
        retired.push(previous);
    }
    updated["workspace"]["retired_records"] = json!(retired);
    let body = serde_json::to_vec(&updated).map_err(|_| Failure::InvalidConfig)?;
    let update = prepare_file(path, &body)?;
    super::read_config(update.path())?;
    update.persist(path).map_err(|_| Failure::Unavailable)?;
    Ok(
        json!({"path":file,"record":record,"status":"verified","snapshot_id":config.expected_snapshot_id}),
    )
}

fn publication_work(work: &Value, scope: &[&str]) -> Result<Value, Failure> {
    if work.is_null() {
        return Ok(Value::Null);
    }
    let expected: BTreeSet<_> = scope.iter().copied().collect();
    let mut counts = serde_json::Map::new();
    for index in ["lexical", "dense"] {
        let reused = format!("reused_{index}");
        let rebuilt = format!("rebuilt_{index}");
        let mut seen = BTreeSet::new();
        for field in [reused, rebuilt] {
            let rows = work[&field].as_array().ok_or(Failure::InvalidResponse)?;
            for row in rows {
                let id = row.as_str().ok_or(Failure::InvalidResponse)?;
                if !expected.contains(id) || !seen.insert(id) {
                    return Err(Failure::InvalidResponse);
                }
            }
            counts.insert(field, json!(rows.len()));
        }
        if seen != expected {
            return Err(Failure::InvalidResponse);
        }
    }
    Ok(Value::Object(counts))
}

fn activate(
    path: &Path,
    client: &QueryClient,
    dataset: &str,
    input: &Value,
) -> Result<Value, Failure> {
    let stage = hex(input, "stage")?;
    let published = hex(input, "publication")?;
    let base = clean(&input["if_snapshot"], 512).ok_or(Failure::InvalidResponse)?;
    let scope = client.get(&format!("/v1/index/publication/{published}/scope"))?;
    let staged = client.get(&format!("/v1/snapshots/status/{stage}"))?;
    let observed = client.get(&format!("/v1/index/publication/{published}"))?;
    let source_snapshot = clean(&staged["snapshot_id"], 512).ok_or(Failure::InvalidResponse)?;
    let requested = records(input)?;
    let active = records(&scope)?;
    if staged["state"] != "succeeded"
        || scope["status"] != "active_at_check"
        || scope["dataset_id"] != dataset
        || observed["receipt_observation"] != "job_binding_matched"
        || observed["scope_publication_observation"]["source_snapshot_id"] != source_snapshot
        || !requested.iter().all(|record| active.contains(record))
    {
        return Err(Failure::SnapshotMismatch);
    }
    // The staged input ceases to be queryable after publication advances the
    // catalog generation. Adopt the published output through the service's pin.
    let artifacts = client
        .config
        .knowledge_artifacts
        .as_deref()
        .ok_or(Failure::InvalidConfig)?;
    let pin = client
        .config
        .knowledge_snapshot
        .as_deref()
        .ok_or(Failure::InvalidConfig)?;
    if pin == path || !fs::symlink_metadata(artifacts).is_ok_and(|metadata| metadata.is_dir()) {
        return Err(Failure::InvalidConfig);
    }
    let publication = read_publication(
        &artifacts.join(format!("{published}.index-publication.json")),
        4 * 1024 * 1024,
    )?;
    let next = &publication["published_snapshot"];
    let snapshot = clean(&next["snapshot_id"], 512).ok_or(Failure::InvalidResponse)?;
    let pinned_records = records(&next["scope"])?;
    if publication["status"] != "pass"
        || publication["committed"] != true
        || publication["publication_id"] != scope["publication_id"]
        || publication["source_snapshot_id"] != source_snapshot
        || next["scope"]["dataset_ids"] != json!([dataset])
        || pinned_records.len() != active.len()
        || !pinned_records.iter().all(|id| active.contains(id))
    {
        return Err(Failure::SnapshotMismatch);
    }
    let index_work = publication_work(&publication["index_work"], &active)?;
    let _lock = lock_config(path)?;
    if !fs::symlink_metadata(path)
        .is_ok_and(|metadata| metadata.is_file() && metadata.len() <= 8192)
    {
        return Err(Failure::InvalidConfig);
    }
    let mut config: Value =
        serde_json::from_slice(&fs::read(path).map_err(|_| Failure::InvalidConfig)?)
            .map_err(|_| Failure::InvalidConfig)?;
    if config["expected_snapshot_id"] != base
        || config["knowledge_dataset"] != dataset
        || config["endpoint"] != client.config.endpoint
    {
        return Err(Failure::SnapshotMismatch);
    }
    let old_sources = config["design_sources"]
        .as_array()
        .cloned()
        .unwrap_or_default();
    let remaining: Vec<_> = old_sources
        .into_iter()
        .filter_map(|mut source| {
            let ids: Vec<_> = source["record_ids"]
                .as_array()?
                .iter()
                .filter(|id| id.as_str().is_some_and(|id| requested.contains(&id)))
                .cloned()
                .collect();
            if ids.is_empty() {
                return None;
            }
            source["record_ids"] = json!(ids);
            Some(source)
        })
        .collect();
    let mut updated_sources = remaining;
    let missing: Vec<_> = requested
        .iter()
        .filter(|id| {
            !updated_sources.iter().any(|source| {
                source["record_ids"]
                    .as_array()
                    .is_some_and(|entries| entries.contains(&json!(id)))
            })
        })
        .collect();
    if !missing.is_empty() {
        let label = clean(&input["label"], 80).ok_or(Failure::InvalidResponse)?;
        let topic = input["topic"]
            .as_str()
            .filter(|topic| {
                matches!(
                    *topic,
                    "project" | "inputs" | "components" | "training" | "method"
                )
            })
            .ok_or(Failure::InvalidResponse)?;
        if let Some(existing) = updated_sources.iter_mut().find(|row| row["label"] == label) {
            if existing["topic"] != topic
                || existing["source_family"].is_string()
                || existing["source_revisions"]
                    .as_array()
                    .is_some_and(|rows| !rows.is_empty())
            {
                return Err(Failure::InvalidConfig);
            }
            existing["record_ids"]
                .as_array_mut()
                .ok_or(Failure::InvalidConfig)?
                .extend(missing.into_iter().map(|id| json!(id)));
        } else {
            if updated_sources
                .iter()
                .filter(|row| row["topic"] != "experience")
                .count()
                >= 4
            {
                return Err(Failure::InvalidConfig);
            }
            updated_sources.push(json!({"label":label,"topic":topic,"record_ids":missing}));
        }
    }
    config["design_sources"] = json!(updated_sources);
    if let Some(object) = config.as_object_mut() {
        object.remove("snapshot_run_id");
    }
    config["expected_snapshot_id"] = json!(snapshot);
    let body = serde_json::to_vec(&config).map_err(|_| Failure::InvalidConfig)?;
    if body.len() > 8192 {
        return Err(Failure::InvalidConfig);
    }
    let config_update = prepare_file(path, &body)?;
    super::read_config(config_update.path())?;
    let pin_update = prepare_file(
        pin,
        &serde_json::to_vec(next).map_err(|_| Failure::InvalidResponse)?,
    )?;
    let current = read_publication(pin, 4 * 1024 * 1024)?;
    if current["snapshot_id"] != base
        && current["snapshot_id"] != snapshot
        && current["snapshot_id"] != source_snapshot
    {
        return Err(Failure::SnapshotMismatch);
    }
    pin_update.persist(pin).map_err(|_| Failure::Unavailable)?;
    config_update
        .persist(path)
        .map_err(|_| Failure::Unavailable)?;
    Ok(
        json!({"status":"activated","snapshot_id":snapshot,"record_ids":requested,"index_work":index_work}),
    )
}

fn operation(path: &Path, action: &str, input: &Value) -> Result<Value, Failure> {
    if matches!(action, "register" | "rename" | "withdraw") {
        return update_local_scope(path, action, input)
            .map(|result| json!({"status":"ready","result":result}));
    }
    let client = QueryClient::open_design(path)?;
    if action == "capabilities" {
        let readiness = client.get("/v1/readiness")?;
        if readiness["schema"] != "newera-local-admission-observation-v1" {
            return Err(Failure::InvalidResponse);
        }
        let stages = ["query", "snapshot_checks", "import_previews", "import_commits", "index_preflights", "index_publications"];
        let admissions = stages.into_iter().filter_map(|stage| {
            let status = readiness[stage]["status"].as_str()?;
            Some((stage, status))
        }).collect::<std::collections::BTreeMap<_, _>>();
        return Ok(json!({"status":"ready","result":{
            "snapshot":client.config.expected_snapshot_id,"admission":admissions,
            "index_configured":client.config.knowledge_dataset.is_some(),
            "workspace_configured":client.config.workspace.is_some(),
            "experience_configured":client.config.experience_writer.is_some(),
            "source_groups":client.config.design_sources.iter().map(|group|
                json!({"label":group.label,"topic":group.topic,"records":group.record_ids.len(),
                       "version_filters":!group.source_revisions.is_empty()})).collect::<Vec<_>>()
        }}));
    }
    let dataset = client
        .config
        .knowledge_dataset
        .as_deref()
        .ok_or(Failure::InvalidConfig)?;
    let result = match action {
        "scope" => Ok(
            json!({"dataset_id":dataset,"snapshot_id":client.config.expected_snapshot_id,
            "groups":client.config.design_sources.iter().map(|group| json!({"label":group.label,"topic":group.topic,"record_ids":group.record_ids,
                "accepts_updates":group.source_family.is_none() && group.source_revisions.is_empty()})).collect::<Vec<_>>(),
            "workspace_configured":client.config.workspace.is_some(),
            "workspace_sources":super::workspace::inspect(&client.config)}),
        ),
        "delta" => {
            if input["if_snapshot"] != client.config.expected_snapshot_id {
                return Err(Failure::SnapshotMismatch);
            }
            let current: BTreeSet<_> = client
                .config
                .design_sources
                .iter()
                .flat_map(|source| source.record_ids.iter().map(String::as_str))
                .collect();
            let selected: BTreeSet<_> = records(input)?.into_iter().collect();
            Ok(json!({"snapshot_id":client.config.expected_snapshot_id,
                "added":selected.difference(&current).collect::<Vec<_>>(),
                "removed":current.difference(&selected).collect::<Vec<_>>(),
                "retained":current.intersection(&selected).count(),
                "changed":current!=selected,
                "publication_strategy":"newera_preflight"}))
        }
        "sources" => {
            let cursor = input["cursor"].as_u64().unwrap_or(0);
            let mut body = json!({"dataset_id":dataset,"limit":50,"cursor":cursor});
            if cursor > 0 {
                body["expected_manifest_sha256"] = json!(digest(input, "manifest")?);
            }
            client.post("/v1/import/sources", body)
        }
        "discover" => {
            let mut body = json!({"dataset_id":dataset,"limit":16,"new_only":input["new_only"] == true});
            if let Some(cursor) = input["cursor"].as_str().filter(|cursor| cursor.len() <= 4096) {
                body["cursor"] = json!(cursor);
            }
            client.post("/v1/scope", body)
        }
        "coverage" => {
            let mut body = json!({"dataset_id":dataset,"limit":50});
            if let Some(cursor) = input["cursor"].as_str().filter(|cursor| cursor.len() <= 4096) {
                body["cursor"] = json!(cursor);
            }
            client.post("/v1/scope/coverage", body)
        }
        "preview" => client.post(
            "/v1/import/preview",
            json!({"dataset_id":dataset,"preview_id":hex(input,"id")?,
            "source_ref":digest(input,"source_ref")?,"manifest_sha256":digest(input,"manifest")?}),
        ),
        "commit" => {
            let preview_id = hex(input, "preview")?;
            let observed = client.get(&format!("/v1/import/preview/{preview_id}"))?;
            if observed["preview"]["dataset_id"] != dataset {
                return Err(Failure::Authorization);
            }
            client.post(
                "/v1/import/commit",
                json!({"preview_id":preview_id,"commit_id":hex(input,"id")?}),
            )
        }
        "stage" => {
            if !input["if_snapshot"].is_null()
                && input["if_snapshot"] != client.config.expected_snapshot_id
            {
                return Err(Failure::SnapshotMismatch);
            }
            client.post(
                "/v1/snapshots",
                json!({"dataset_id":dataset,"run_id":hex(input,"id")?,"record_ids":records(input)?}),
            )
        }
        "check" => client.post(
            "/v1/snapshots/check",
            json!({"run_id":hex(input,"stage")?,"check_id":hex(input,"id")?}),
        ),
        "preflight" => client.post(
            "/v1/index/preflight",
            json!({"run_id":hex(input,"stage")?,"check_id":hex(input,"id")?}),
        ),
        "publish" => client.post(
            "/v1/index/publication",
            json!({"snapshot_run_id":hex(input,"stage")?,
            "preflight_id":hex(input,"preflight")?,"run_id":hex(input,"id")?}),
        ),
        "activate" => return activate(path, &client, dataset, input),
        "track" => track(path, &client, input),
        "status" => {
            let id = hex(input, "id")?;
            let base = match input["kind"].as_str() {
                Some("preview") => "/v1/import/preview",
                Some("commit") => "/v1/import/commit",
                Some("stage") => "/v1/snapshots/status",
                Some("check") => "/v1/snapshots/check-status",
                Some("preflight") => "/v1/index/preflight",
                Some("publish") => "/v1/index/publication",
                _ => return Err(Failure::InvalidResponse),
            };
            client.get(&format!("{base}/{id}"))
        }
        _ => return Err(Failure::InvalidResponse),
    }?;
    Ok(json!({"status":"ready","result":result}))
}

pub(in crate::ai) fn run(config: &Path, action: &str) -> Value {
    let result = (|| {
        let mut bytes = Vec::new();
        io::stdin()
            .take(16385)
            .read_to_end(&mut bytes)
            .map_err(|_| Failure::InvalidResponse)?;
        if bytes.len() > 16384 {
            return Err(Failure::InvalidResponse);
        }
        let input = serde_json::from_slice(&bytes).map_err(|_| Failure::InvalidResponse)?;
        operation(config, action, &input)
    })();
    result.unwrap_or_else(|error| json!({"status":error.code()}))
}
