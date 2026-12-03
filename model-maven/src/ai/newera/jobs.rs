//! Project-local, resumable NewEra retrieval, with verified partial receipts.
use super::{Failure, QueryClient, identifier, revalidate, task_evidence};
use fs2::FileExt;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::{
    fs::{self, File, OpenOptions},
    io::{self, Read, Write},
    path::{Path, PathBuf},
    process::Stdio,
    sync::atomic::Ordering,
    time::{SystemTime, UNIX_EPOCH},
};

const LIMIT: u64 = 256 * 1024;
const VERSION: &str = "model-maven-newera-job-v4";

#[tokitai::tool_type(
    name = "EvidenceTarget",
    properties = "decision: string, question: string, node: string, field: string, implementation: boolean, history: boolean",
    required = "decision, question"
)]
#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub(in crate::ai) struct EvidenceTarget {
    decision: String,
    #[serde(default)]
    node: Option<String>,
    #[serde(default)]
    field: Option<String>,
    question: String,
    #[serde(default)]
    implementation: bool,
    #[serde(default)]
    history: bool,
}

#[derive(Deserialize, Serialize)]
struct Job {
    config_identity: String,
    context: Value,
    created_ms: u64,
}

#[derive(Deserialize, Serialize)]
struct Report {
    phase: String,
    updated_ms: u64,
    result: Option<Value>,
    error: Option<String>,
    #[serde(default)]
    retries: u8,
}

fn now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis() as u64
}

fn digest(value: &[u8]) -> String {
    format!("{:x}", Sha256::digest(value))
}

fn acceptable(value: &str, limit: usize) -> bool {
    !value.trim().is_empty() && value.len() <= limit && !value.chars().any(char::is_control)
}

fn slug(value: &str) -> bool {
    acceptable(value, 128)
        && value
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"_-.:/".contains(&b))
}

fn read<T: serde::de::DeserializeOwned>(path: &Path) -> io::Result<T> {
    if !fs::symlink_metadata(path)?.is_file() {
        return Err(io::ErrorKind::InvalidInput.into());
    }
    let mut bytes = Vec::new();
    File::open(path)?.take(LIMIT + 1).read_to_end(&mut bytes)?;
    if bytes.len() as u64 > LIMIT {
        return Err(io::ErrorKind::InvalidData.into());
    }
    serde_json::from_slice(&bytes).map_err(io::Error::other)
}

fn save<T: Serialize>(path: &Path, data: &T, replace: bool) -> io::Result<()> {
    let parent = path.parent().ok_or(io::ErrorKind::InvalidInput)?;
    let mut file = tempfile::NamedTempFile::new_in(parent)?;
    let bytes = serde_json::to_vec(data).map_err(io::Error::other)?;
    if bytes.len() as u64 > LIMIT {
        return Err(io::ErrorKind::InvalidData.into());
    }
    file.write_all(&bytes)?;
    file.as_file().sync_all()?;
    if replace {
        file.persist(path).map_err(|error| error.error)?;
    } else {
        match file.persist_noclobber(path) {
            Ok(_) => (),
            Err(error) if error.error.kind() == io::ErrorKind::AlreadyExists => (),
            Err(error) => return Err(error.error),
        }
    }
    crate::adapters::sync_directory(parent)
}

fn config_identity(config: &Path) -> Result<String, Failure> {
    let client = QueryClient::open_design(config)?;
    let mut raw = Vec::new();
    File::open(config)
        .and_then(|file| file.take(8193).read_to_end(&mut raw))
        .map_err(|_| Failure::InvalidConfig)?;
    if raw.len() > 8192 {
        return Err(Failure::InvalidConfig);
    }
    let mut descriptor: Value = serde_json::from_slice(&raw).map_err(|_| Failure::InvalidConfig)?;
    if descriptor["workspace"].is_object() {
        // Workspace records are revalidated individually whenever a result is read.
        let root = descriptor["workspace"]["root"].clone();
        descriptor["workspace"] = json!({"root":root});
    }
    let mut hash = Sha256::new();
    hash.update(descriptor.to_string().as_bytes());
    hash.update(client.token.as_bytes());
    Ok(format!("{:x}", hash.finalize()))
}

struct Paths {
    request: PathBuf,
    report: PathBuf,
    lock: PathBuf,
}

impl Paths {
    fn cancel(&self) -> PathBuf {
        self.request.with_extension("cancelled")
    }

    fn cancelled(&self) -> bool {
        fs::symlink_metadata(self.cancel()).is_ok_and(|file| file.is_file())
    }
}

fn paths(directory: &Path, id: &str, create: bool) -> Result<Paths, Failure> {
    if !directory.is_absolute()
        || !fs::symlink_metadata(directory).is_ok_and(|m| m.is_dir())
        || !identifier(id)
    {
        return Err(Failure::InvalidConfig);
    }
    let root = directory.join("evidence-jobs");
    if create {
        let mut builder = fs::DirBuilder::new();
        #[cfg(unix)]
        {
            use std::os::unix::fs::DirBuilderExt;
            builder.mode(0o700);
        }
        match builder.create(&root) {
            Ok(_) => (),
            Err(error) if error.kind() == io::ErrorKind::AlreadyExists => (),
            Err(_) => return Err(Failure::Unavailable),
        }
    }
    if !fs::symlink_metadata(&root).is_ok_and(|m| m.is_dir()) {
        return Err(Failure::Unavailable);
    }
    Ok(Paths {
        request: root.join(format!("{id}.request.json")),
        report: root.join(format!("{id}.report.json")),
        lock: root.join(format!("{id}.lock")),
    })
}

fn claim(path: &Path) -> io::Result<File> {
    let mut options = OpenOptions::new();
    options.read(true).write(true).create(true).truncate(false);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600).custom_flags(libc::O_NOFOLLOW);
    }
    let file = options.open(path)?;
    file.try_lock_exclusive()?;
    Ok(file)
}

fn spawn(directory: &Path, config: &Path, id: &str) -> Result<(), Failure> {
    let mut cmd = crate::ai::execution::running_cli().map_err(|_| Failure::Unavailable)?;
    cmd.arg("ai-newera-job")
        .arg(directory)
        .arg(config)
        .arg(id)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    #[cfg(unix)]
    {
        use std::os::unix::process::CommandExt;
        cmd.process_group(0);
    }
    let mut child = cmd.spawn().map_err(|_| Failure::Unavailable)?;
    std::thread::spawn(move || {
        let _ = child.wait();
    });
    Ok(())
}

fn request_context(context: &Value, raw: &str) -> Result<Value, Failure> {
    if raw.len() > 4096 || context["task"]["retrieval"] == "off" {
        return Err(Failure::NoDesignContext);
    }
    let target: EvidenceTarget = serde_json::from_str(raw).map_err(|_| Failure::NoDesignContext)?;
    if !slug(&target.decision)
        || !acceptable(&target.question, 420)
        || target.field.as_ref().is_some_and(|field| !slug(field))
        || target.node.as_ref().is_some_and(|node| {
            !slug(node)
                || (!matches!(context["task"]["stage"].as_str(), Some("design" | "data"))
                    && !context["topology"]["nodes"]
                        .as_array()
                        .into_iter()
                        .flatten()
                        .any(|item| item["id"] == *node))
        })
    {
        return Err(Failure::NoDesignContext);
    }
    let mut scope = context["project_evidence"].clone();
    let Some(mode) = scope["mode"].as_str() else {
        return Err(Failure::NoDesignContext);
    };
    let linked = mode == "linked";
    if !linked && mode != "quotes" {
        return Err(Failure::NoDesignContext);
    }
    let permitted = scope["intent"].as_str().unwrap_or_default();
    let intent = format!(
        "{} · {} {} · {}",
        permitted.chars().take(220).collect::<String>(),
        target.node.as_deref().unwrap_or_default(),
        target.field.as_deref().unwrap_or_default(),
        target.question
    );
    scope["intent"] = json!(intent);
    let history = linked && target.history && context["project_experience"].is_object();
    scope["mode"] = json!(if linked && (target.implementation || history) {
        "linked"
    } else {
        "quotes"
    });
    if linked && !target.implementation {
        scope["skip_implementation"] = json!(true);
    }
    let mut experience = if history {
        context["project_experience"].clone()
    } else {
        Value::Null
    };
    if history {
        experience["intent"] = json!(target.question);
    }
    let mut request = json!({"project_evidence":scope,"project_experience":experience,
        "selection":context["selection"],"impact":context["impact"],"topology":context["topology"],
        "project_workflow":{"torch":context["project_workflow"]["torch"]},
        "decision":{"id":target.decision,"node":target.node,"field":target.field}});
    for key in ["observation", "decision_candidate"] {
        if context[key].is_object() {
            request[key] = context[key].clone();
        }
    }
    Ok(request)
}

pub(in crate::ai) fn begin(
    directory: &Path,
    config: &Path,
    context: &Value,
    raw: &str,
) -> Result<String, Failure> {
    let task = context["task"]["id"]
        .as_str()
        .filter(|value| identifier(value))
        .ok_or(Failure::NoDesignContext)?;
    let context = request_context(context, raw)?;
    let identity = config_identity(config)?;
    let key = digest(
        json!([VERSION, directory, identity, context])
            .to_string()
            .as_bytes(),
    );
    let id = &key[..32];
    let paths = paths(directory, id, true)?;
    let association = directory
        .join("evidence-jobs")
        .join(format!("task-{task}-{id}.json"));
    save(
        &association,
        &json!({"job":id,"decision":context["decision"],"config_identity":identity}),
        false,
    )
    .map_err(|_| Failure::Unavailable)?;
    if !paths.request.is_file() {
        save(
            &paths.request,
            &Job {
                config_identity: identity,
                context,
                created_ms: now(),
            },
            false,
        )
        .map_err(|_| Failure::Unavailable)?;
    }
    let mut terminal = read::<Report>(&paths.report)
        .is_ok_and(|r| matches!(r.phase.as_str(), "complete" | "failed" | "stale"));
    if terminal {
        let local = super::read_config(config)?;
        if let Ok(_guard) = claim(&paths.lock)
            && let Ok(report) = read::<Report>(&paths.report)
            && report.result.as_ref().is_some_and(|body| !super::locally_current(&local, body))
        {
            let queued = Report { phase: "queued".into(), updated_ms: now(), result: None,
                error: None, retries: 0 };
            save(&paths.report, &queued, true).map_err(|_| Failure::Unavailable)?;
            terminal = false;
        }
    }
    if !terminal {
        spawn(directory, config, id)?;
    }
    Ok(id.to_owned())
}

pub(in crate::ai) fn authorized(directory: &Path, config: &Path, task: &str, id: &str) -> bool {
    if !identifier(task) || !identifier(id) {
        return false;
    }
    let association = directory
        .join("evidence-jobs")
        .join(format!("task-{task}-{id}.json"));
    read::<Value>(&association).is_ok_and(|link| {
        link["job"] == id
            && config_identity(config).is_ok_and(|identity| link["config_identity"] == identity)
    })
}

pub(in crate::ai) fn task_jobs(
    directory: &Path,
    config: &Path,
    task: &str,
) -> Result<Value, Failure> {
    if !identifier(task) || !directory.is_absolute() {
        return Err(Failure::InvalidConfig);
    }
    let root = directory.join("evidence-jobs");
    if !fs::symlink_metadata(&root).is_ok_and(|m| m.is_dir()) {
        return Ok(json!({"status":"ready","jobs":[]}));
    }
    let identity = config_identity(config)?;
    let prefix = format!("task-{task}-");
    let mut result = Vec::new();
    for row in fs::read_dir(&root)
        .map_err(|_| Failure::Unavailable)?
        .flatten()
        .take(1024)
    {
        let name = row.file_name();
        let Some(id) = name
            .to_str()
            .and_then(|name| name.strip_prefix(&prefix))
            .and_then(|name| name.strip_suffix(".json"))
            .filter(|id| identifier(id))
        else {
            continue;
        };
        let Ok(link) = read::<Value>(&row.path()) else {
            continue;
        };
        let paths = paths(directory, id, false)?;
        let report = read::<Report>(&paths.report).ok();
        let phase = if link["config_identity"] != identity {
            "stale"
        } else if paths.cancelled() {
            "cancelled"
        } else {
            report.as_ref().map_or("queued", |r| r.phase.as_str())
        };
        result.push(json!({"job":id,"decision":link["decision"],"phase":phase,
            "updated_ms":report.as_ref().map(|r|r.updated_ms)}));
    }
    result.sort_by_key(|row| std::cmp::Reverse(row["updated_ms"].as_u64().unwrap_or(0)));
    result.truncate(24);
    Ok(json!({"status":"ready","jobs":result}))
}

pub(in crate::ai) fn task_job(
    directory: &Path,
    config: &Path,
    task: &str,
    id: &str,
) -> Result<Value, Failure> {
    if !identifier(task) || !identifier(id) {
        return Err(Failure::InvalidConfig);
    }
    let link = directory
        .join("evidence-jobs")
        .join(format!("task-{task}-{id}.json"));
    if !fs::symlink_metadata(&link).is_ok_and(|m| m.is_file()) {
        return Err(Failure::Authorization);
    }
    poll(directory, config, id)
}

pub(in crate::ai) fn control_task_job(
    directory: &Path, config: &Path, task: &str, id: &str, cancel: bool,
) -> Result<Value, Failure> {
    if !authorized(directory, config, task, id) {
        return Err(Failure::Authorization);
    }
    if !cancel {
        return retry(directory, config, id);
    }
    let paths = paths(directory, id, false)?;
    if !paths.cancelled()
        && let Ok(report) = read::<Report>(&paths.report)
        && matches!(report.phase.as_str(), "complete" | "failed" | "stale")
    {
        return Ok(json!({"status":report.phase,"job":id}));
    }
    save(&paths.cancel(), &true, false).map_err(|_| Failure::Unavailable)?;
    Ok(json!({"status":"cancelled","job":id}))
}

pub(in crate::ai) fn retry(directory: &Path, config: &Path, id: &str) -> Result<Value, Failure> {
    let paths = paths(directory, id, false)?;
    if paths.cancelled() {
        return Ok(json!({"status":"cancelled","job":id}));
    }
    let guard = claim(&paths.lock).map_err(|_| Failure::Busy)?;
    let job: Job = read(&paths.request).map_err(|_| Failure::Unavailable)?;
    if config_identity(config)? != job.config_identity {
        return Err(Failure::SnapshotMismatch);
    }
    let mut report: Report = read(&paths.report).map_err(|_| Failure::Unavailable)?;
    let partial = report.result.as_ref().is_some_and(|value| {
        matches!(
            value["coverage"]["implementation"]["status"].as_str(),
            Some("authorization_or_freshness_rejected" | "timeout" | "unavailable")
        ) || matches!(
            value["coverage"]["history"].as_str(),
            Some("busy" | "timeout" | "unavailable")
        ) || matches!(
            value["coverage"]["project"].as_str(),
            Some("busy" | "timeout" | "unavailable")
        )
    });
    let transient = report.phase == "failed"
        && matches!(
            report.error.as_deref(),
            Some("busy" | "timeout" | "unavailable")
        );
    if report.retries >= 1
        || (!partial && !transient)
        || !matches!(report.phase.as_str(), "failed" | "complete")
    {
        return Ok(json!({"status":report.phase,"job":id}));
    }
    report.phase = "queued".into();
    report.updated_ms = now();
    report.retries += 1;
    save(&paths.report, &report, true).map_err(|_| Failure::Unavailable)?;
    drop(guard);
    spawn(directory, config, id)?;
    Ok(json!({"status":"queued","job":id}))
}

pub(in crate::ai) fn poll(directory: &Path, config: &Path, id: &str) -> Result<Value, Failure> {
    poll_since(directory, config, id, None)
}

pub(in crate::ai) fn poll_since(
    directory: &Path,
    config: &Path,
    id: &str,
    since: Option<u64>,
) -> Result<Value, Failure> {
    let paths = paths(directory, id, false)?;
    let job: Job = read(&paths.request).map_err(|_| Failure::Unavailable)?;
    if config_identity(config)? != job.config_identity {
        return Err(Failure::SnapshotMismatch);
    }
    if paths.cancelled() {
        return Ok(json!({"status":"cancelled","job":id}));
    }
    let report: Report = match read(&paths.report) {
        Ok(report) => report,
        Err(error) if error.kind() == io::ErrorKind::NotFound => {
            return Ok(json!({"status":"queued","job":id}));
        }
        Err(_) => return Err(Failure::Unavailable),
    };
    if matches!(
        report.phase.as_str(),
        "queued" | "running" | "quotes" | "implementation" | "history"
    ) && now().saturating_sub(report.updated_ms) > 1_000
        && let Ok(lease) = claim(&paths.lock)
    {
        drop(lease);
        spawn(directory, config, id)?;
    }
    if since.is_some_and(|time| time >= report.updated_ms)
        && matches!(report.phase.as_str(), "queued" | "running" | "quotes" | "implementation" | "history")
    {
        if let Some(body) = report.result.as_ref()
            && !super::locally_current(&super::read_config(config)?, body)
        {
            return Err(Failure::Authorization);
        }
        return Ok(json!({"status":report.phase,"job":id,"unchanged":true}));
    }
    let result = if let Some(body) = report.result {
        if body["status"] == "found" {
            let checked = revalidate(config, &body);
            if checked["status"] != "ready" {
                return Ok(json!({"status":checked["status"],"job":id,"phase":report.phase}));
            }
        }
        Some(body)
    } else {
        None
    };
    Ok(
        json!({"status":report.phase,"job":id,"result":result,"error":report.error,"updated_ms":report.updated_ms}),
    )
}

pub(in crate::ai) fn run(directory: &Path, config: &Path, id: &str) -> Result<(), Failure> {
    let paths = paths(directory, id, false)?;
    if paths.cancelled() {
        return Ok(());
    }
    let _claim = match claim(&paths.lock) {
        Ok(file) => file,
        Err(error) if error.kind() == io::ErrorKind::WouldBlock => return Ok(()),
        Err(_) => return Err(Failure::Unavailable),
    };
    let job: Job = read(&paths.request).map_err(|_| Failure::Unavailable)?;
    let previous: Option<Report> = read(&paths.report).ok();
    if previous
        .as_ref()
        .is_some_and(|r| matches!(r.phase.as_str(), "complete" | "failed" | "stale"))
    {
        return Ok(());
    }
    let client = QueryClient::persistent(config, id)?;
    let prepare = |result: &Value| {
        let mut value = result.clone();
        for item in value["evidence"].as_array_mut().into_iter().flatten() {
            item["decision"] = job.context["decision"].clone();
        }
        value["provider_queue_ms"] = json!(client.queue_ms.load(Ordering::Relaxed));
        value["job_elapsed_ms"] = json!(now().saturating_sub(job.created_ms));
        value
    };
    let retries = previous.as_ref().map_or(0, |report| report.retries);
    let mut partial = previous.and_then(|r| r.result);
    let mut store = |phase: &str, result: Option<Value>, error: Option<&str>| {
        if paths.cancelled() {
            return false;
        }
        let live = config_identity(config).is_ok_and(|current| current == job.config_identity);
        if live && result.is_some() {
            partial = result;
        }
        let report = Report {
            phase: if live { phase } else { "stale" }.into(),
            updated_ms: now(),
            result: if live { partial.clone() } else { None },
            error: error.map(str::to_owned),
            retries,
        };
        save(&paths.report, &report, true).is_ok() && live
    };
    if !store("running", None, None) {
        return Err(Failure::SnapshotMismatch);
    }
    let result = task_evidence::retrieve_in_phases(&client, &job.context, |phase, value| {
        store(phase, Some(prepare(value)), None)
    });
    match result {
        Ok(value) => {
            if !store("complete", Some(prepare(&value)), None) {
                return Err(Failure::SnapshotMismatch);
            }
            trace_task(directory,id,"complete",&value);
        }
        Err(error) => {
            store("failed", None, Some(error.code()));
            trace_task(directory,id,"failed", &json!({"status":error.code()}));
        }
    }
    Ok(())
}

fn trace_task(directory: &Path, job: &str, phase: &str, result: &Value) {
    let Ok(entries) = fs::read_dir(directory.join("evidence-jobs")) else { return; };
    for entry in entries.flatten().take(512) {
        let name = entry.file_name();
        let Some((task, id)) = name.to_str().and_then(|name| name.strip_prefix("task-")?.strip_suffix(".json")?.split_once('-')) else { continue; };
        if id == job && identifier(task) {
            super::super::task::trace::retrieval(directory,task,job,phase,result);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn evidence_job_keeps_measurement_identity_across_worker_handoff() {
        let target = r#"{"decision":"compare","question":"Which check explains the measured change?"}"#;
        let mut context = json!({
            "task":{"retrieval":"quotes"},
            "project_evidence":{"mode":"quotes","intent":"activation check"}
        });
        let plain = request_context(&context, target).unwrap();
        assert!(plain.get("observation").is_none());
        context["observation"] = json!({"id":"first","candidate":true});
        context["decision_candidate"] = json!({"graph":"variant","base":"baseline"});
        let first = request_context(&context, target).unwrap();
        assert_eq!(first["observation"], context["observation"]);
        assert_eq!(first["decision_candidate"], context["decision_candidate"]);
        context["observation"]["id"] = json!("second");
        assert_ne!(first, request_context(&context, target).unwrap());
    }
}
