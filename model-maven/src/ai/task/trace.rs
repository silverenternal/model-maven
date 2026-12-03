//! Local task telemetry. Payloads contain decisions and outcomes without raw model inputs.

use super::*;

const MAX_EVENTS: usize = 160;

fn path(directory: &Path, id: &str) -> io::Result<std::path::PathBuf> {
    if !directory.is_absolute() || !fs::symlink_metadata(directory)?.is_dir() || !hex(id, 32) {
        return Err(io::ErrorKind::InvalidInput.into());
    }
    Ok(directory.join(format!("collaboration-trace-{id}.json")))
}

fn events(file: &Path) -> io::Result<Vec<Value>> {
    match fs::symlink_metadata(file) {
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(Vec::new()),
        Ok(metadata) if metadata.is_file() && metadata.len() <= LIMIT => (),
        _ => return Err(io::ErrorKind::InvalidData.into()),
    }
    let mut body = Vec::new();
    File::open(file)?.take(LIMIT + 1).read_to_end(&mut body)?;
    if body.len() as u64 > LIMIT {
        return Err(io::ErrorKind::InvalidData.into());
    }
    let entries: Vec<Value> = serde_json::from_slice(&body).map_err(invalid)?;
    if entries.len() > MAX_EVENTS {
        return Err(io::ErrorKind::InvalidData.into());
    }
    Ok(entries)
}

fn append(directory: &Path, id: &str, mut event: Value) -> io::Result<()> {
    let file = path(directory, id)?;
    let lock_path = file.with_extension("lock");
    let mut options = OpenOptions::new();
    options.read(true).write(true).create(true).truncate(false);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600).custom_flags(libc::O_NOFOLLOW);
    }
    let lock = options.open(lock_path)?;
    lock.lock_exclusive()?;
    let mut existing = events(&file)?;
    if existing.last().is_some_and(|value| {
        let Some(value) = value.as_object() else {
            return false;
        };
        event.as_object().is_some_and(|event| {
            value.len() == event.len() + 1
                && event.iter().all(|(key, item)| value.get(key) == Some(item))
        })
    }) {
        return Ok(());
    }
    event["time_ms"] = json!(
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap_or_default()
            .as_millis()
    );
    existing.push(event);
    if existing.len() > MAX_EVENTS {
        existing.remove(0);
    }
    let mut temporary = tempfile::NamedTempFile::new_in(directory)?;
    serde_json::to_writer(&mut temporary, &existing).map_err(invalid)?;
    temporary.flush()?;
    if temporary.as_file().metadata()?.len() > LIMIT {
        return Err(io::ErrorKind::InvalidData.into());
    }
    temporary.as_file().sync_all()?;
    temporary.persist(file).map_err(|error| error.error)?;
    Ok(())
}

pub(in crate::ai) fn turn(directory: &Path, id: &str, state: &Value) {
    let _ = append(
        directory,
        id,
        json!({"kind":"provider","turn":state["id"],"status":state["status"],
        "phase":state["phase"],"tool":state["tool"],"provider":state["provider"]["kind"],"error":state["error"]}),
    );
    let evidence = &state["evidence"];
    if evidence["status"].is_string() {
        let missing = evidence["decision_assessment"]["missing"]
            .as_array()
            .map(|rows| rows.iter().take(8).collect::<Vec<_>>());
        let _ = append(
            directory,
            id,
            json!({"kind":"retrieval","turn":state["id"],"status":evidence["status"],
            "snapshot":evidence["snapshot_id"],"elapsed_ms":evidence["retrieval_ms"],"missing":missing,
            "next":evidence["decision_assessment"]["suggested_next_check"],"counterexample":evidence["decision_assessment"]["counterexample"]}),
        );
    }
}

pub(in crate::ai) fn measurement(
    directory: &Path,
    task: &str,
    decision: &str,
    version: u32,
    result: &Value,
) {
    let data = &result["result"];
    let codes: Vec<_> = data["diagnostics"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|item| item["code"].as_str())
        .take(8)
        .collect();
    let _ = append(
        directory,
        task,
        json!({"kind":"check","decision":decision,"version":version,
        "job":result["job"],"check":result["check"],"status":data["status"],"codes":codes,
        "remaining_checks":result["checks_remaining"],"elapsed_seconds":data["data"]["elapsed_seconds"]}),
    );
}

pub(in crate::ai) fn tool_result(directory: &Path, task: &str, result: &Value) {
    let data = &result["result"];
    let codes: Vec<_> = data["diagnostics"].as_array().into_iter().flatten()
        .filter_map(|item| item["code"].as_str()).take(8).collect();
    let _ = append(directory,task,json!({"kind":"tool_result","job":result["job"],"check":result["check"],
        "status":result["status"],"outcome":data["status"],"codes":codes,"remaining_checks":result["checks_remaining"]}));
}

pub(in crate::ai) fn retrieval(directory: &Path, task: &str, job: &str, phase: &str, result: &Value) {
    let assessment = &result["decision_assessment"];
    let _ = append(directory,task,json!({"kind":"retrieval","job":job,"phase":phase,
        "status":result["status"],"snapshot":result["snapshot_id"],"missing":assessment["missing"],
        "next":assessment["suggested_next_check"],"counterexample":assessment["counterexample"],
        "coverage":result["coverage"],"elapsed_ms":result["retrieval_ms"]}));
}

pub(in crate::ai) fn command(directory: &Path, id: &str, review: bool) -> Value {
    let outcome = (|| -> io::Result<Value> {
        let file = path(directory, id)?;
        let saved = execute(directory, None)?;
        let journal: Journal = serde_json::from_value(saved["journal"].clone()).map_err(invalid)?;
        let task = journal
            .tasks
            .iter()
            .find(|task| task.id == id)
            .ok_or(io::ErrorKind::NotFound)?;
        if review {
            let mut bytes = Vec::new();
            io::stdin().take(4097).read_to_end(&mut bytes)?;
            let update: Value = serde_json::from_slice(&bytes).map_err(invalid)?;
            if bytes.len() > 4096
                || !matches!(
                    update["reason"].as_str(),
                    Some("model_misread" | "recipe_mismatch" | "repeated_trial")
                )
            {
                return Err(io::ErrorKind::InvalidInput.into());
            }
            let turn = update["turn"]
                .as_str()
                .filter(|id| hex(id, 32))
                .ok_or(io::ErrorKind::InvalidInput)?;
            if !events(&file)?
                .iter()
                .any(|item| item["kind"] == "provider" && item["turn"] == turn)
            {
                return Err(io::ErrorKind::InvalidInput.into());
            }
            append(
                directory,
                id,
                json!({"kind":"review","turn":turn,"reason":update["reason"]}),
            )?;
        }
        let mut history = events(&file)?;
        history.extend(task.events.iter().map(|event| {
            json!({"kind":"task_progress","stage":event.stage,
            "status":event.state,"report":event.receipt.as_ref().map(|receipt| &receipt.operation)})
        }));
        Ok(json!({"status":"ready","task":id,"revision":journal.revision,"events":history}))
    })();
    outcome.unwrap_or_else(|_| json!({"status":"trace_unavailable"}))
}
