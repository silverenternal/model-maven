//! Optional local NewEra client for scoped repair and design evidence.
use serde::Deserialize;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::{
    collections::HashSet,
    fs::{self, File, OpenOptions},
    io::Read,
    net::SocketAddr,
    path::{Path, PathBuf},
    sync::atomic::{AtomicU64, Ordering},
    time::{Duration, Instant},
};
use ureq::{Agent, http::Uri};

pub(super) mod jobs;
mod knowledge;
mod task_evidence;
pub(super) mod subscriptions;
pub(super) mod workspace;
pub(super) use knowledge::run as manage_knowledge;
pub(super) use task_evidence::retrieve as retrieve_task_evidence;

pub(super) const EVIDENCE: &str = "model-maven-evidence.json";
const HIT_LIMIT: usize = 4;
const DEFAULT_TIMEOUT_SECONDS: u64 = 25;
const MAX_RESPONSE: u64 = 8 * 1024 * 1024;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Config {
    endpoint: String,
    token_file: PathBuf,
    expected_snapshot_id: String,
    timeout_seconds: Option<u64>,
    design_timeout_seconds: Option<u64>,
    #[serde(default)]
    design_sources: Vec<DesignSource>,
    experience_writer: Option<ExperienceWriter>,
    code_graph_name: Option<String>,
    knowledge_dataset: Option<String>,
    knowledge_artifacts: Option<PathBuf>,
    knowledge_snapshot: Option<PathBuf>,
    snapshot_run_id: Option<String>,
    workspace: Option<workspace::Workspace>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ExperienceWriter {
    python: PathBuf,
    snapshot_file: PathBuf,
    dataset_id: String,
    source_url: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct DesignSource {
    label: String,
    topic: Topic,
    source_family: Option<String>,
    #[serde(default)]
    record_ids: Vec<String>,
    #[serde(default)]
    source_revisions: Vec<String>,
}

impl DesignSource {
    fn admits(&self, hit: &Value) -> bool {
        self.source_revisions.is_empty()
            || hit["source_revision"].as_str().is_some_and(|revision| {
                self.source_revisions
                    .iter()
                    .any(|active| active == revision)
            })
    }
}

#[derive(Clone, Copy, Deserialize, serde::Serialize)]
#[serde(rename_all = "snake_case")]
enum Topic {
    Project,
    Inputs,
    Components,
    Training,
    Method,
    Experience,
}

impl Topic {
    fn terms(self) -> &'static str {
        match self {
            Self::Project => {
                "project conventions data contracts reusable components loss optimizer supervision"
            }
            Self::Inputs => {
                "dataset input port field binding target shape dtype and batch contract"
            }
            Self::Components => {
                "reusable components constructor interface shape shared weights and graph composition"
            }
            Self::Training => {
                "objectives loss optimizer targets semantic output and supervision rules"
            }
            Self::Method => {
                "experiment method competing hypotheses predicted observations negative control and transfer conditions"
            }
            Self::Experience => {
                "project trial repair prior observation failed candidate validation outcome"
            }
        }
    }
}

#[derive(Clone, Copy, Debug)]
pub(super) enum Failure {
    InvalidConfig,
    NoFailureContext,
    NoDesignContext,
    Timeout,
    Unavailable,
    Authorization,
    Busy,
    TemporarilyUnavailable,
    SnapshotMismatch,
    InvalidResponse,
    Missing,
}

impl Failure {
    pub(super) fn code(self) -> &'static str {
        match self {
            Self::InvalidConfig => "configuration_invalid",
            Self::NoFailureContext => "no_failure_context",
            Self::NoDesignContext => "no_design_context",
            Self::Timeout => "timeout",
            Self::Unavailable => "unavailable",
            Self::Authorization => "authorization_expired_or_denied",
            Self::Busy => "busy",
            Self::TemporarilyUnavailable => "unavailable",
            Self::SnapshotMismatch => "snapshot_mismatch",
            Self::InvalidResponse => "invalid_response",
            Self::Missing => "unavailable",
        }
    }
}

pub(super) fn local_address(endpoint: &str) -> Option<SocketAddr> {
    let address = endpoint
        .strip_prefix("http://")?
        .trim_end_matches('/')
        .parse::<SocketAddr>()
        .ok()?;
    (address.ip().is_loopback() && address.port() != 0).then_some(address)
}

fn private_token(path: &Path) -> Option<String> {
    let mut options = OpenOptions::new();
    options.read(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK);
    }
    if !fs::symlink_metadata(path).ok()?.is_file() {
        return None;
    }
    let file = options.open(path).ok()?;
    let metadata = file.metadata().ok()?;
    if !metadata.is_file() {
        return None;
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        if metadata.mode() & 0o077 != 0 || metadata.uid() != unsafe { libc::geteuid() } {
            return None;
        }
    }
    let mut input = String::new();
    file.take(129).read_to_string(&mut input).ok()?;
    let token = input.trim();
    (token.len() == 64
        && token
            .bytes()
            .all(|byte| byte.is_ascii_digit() || matches!(byte, b'a'..=b'f')))
    .then(|| token.to_owned())
}

fn measured_shape(value: &Value) -> Option<String> {
    let axes = value.as_array()?;
    if axes.len() > 16 {
        return None;
    }
    let dimensions: Option<Vec<String>> = axes
        .iter()
        .map(|axis| {
            if axis == "?" {
                Some("?".into())
            } else {
                axis.as_u64().map(|dim| dim.to_string())
            }
        })
        .collect();
    Some(format!("[{}]", dimensions?.join(",")))
}

fn query_terms(context: &Value) -> Option<String> {
    let failure = context["failure"]["possible_node"].as_str()?;
    let node = context["topology"]["nodes"]
        .as_array()?
        .iter()
        .find(|node| node["id"] == failure)?;
    let operator = match node["kind"].as_str()? {
        "add" => "Add equal tensor shapes across branches",
        "concat" => "torch.cat concatenation shape compatibility",
        "call" => "module input and constructor tensor shape contract",
        "cast" => "tensor cast dtype",
        "assert_flat" | "assert_batch" | "after" => "tensor shape assertion",
        "input" | "output" => "tensor interface shape contract",
        _ => return None,
    };
    let mut query = format!("PyTorch {operator} failed forward");
    for edge in context["topology"]["edges"]
        .as_array()?
        .iter()
        .filter(|edge| edge["to"]["node"] == failure)
        .take(4)
    {
        let (Some(source), Some(port)) =
            (edge["from"]["node"].as_str(), edge["from"]["port"].as_str())
        else {
            continue;
        };
        if let Some(shape) = measured_shape(&context["failure"]["measured_outputs"][source][port]) {
            query.push_str(&format!(" operand {shape}"));
        }
    }
    if let Some(version) = context["failure"]["pytorch_version"].as_str()
        && version.len() <= 40
        && version.bytes().next().is_some_and(|c| c.is_ascii_digit())
        && version
            .bytes()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, b'.' | b'+' | b'-' | b'_'))
    {
        query.push_str(&format!(" torch {version}"));
    }
    Some(query)
}

fn design_terms(context: &Value) -> Option<String> {
    if context["design_evidence"] != true {
        return None;
    }
    let selection = &context["selection"];
    let (focus, ports) = match selection["kind"].as_str()? {
        "input" => (
            "model input data binding CSV fields shape dtype",
            &selection["outputs"],
        ),
        "output" => (
            "model output target loss supervision allowed range",
            &selection["inputs"],
        ),
        "call" => (
            "model component integration interface shape dtype",
            &selection["inputs"],
        ),
        _ => return None,
    };
    let mut query = format!("Project conventions PyTorch {focus}");
    if let Some(factory) = selection["factory"].as_str().filter(|name| {
        name.starts_with("torch.nn:")
            && name.len() <= 80
            && name
                .bytes()
                .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'_' | b'.' | b':'))
    }) {
        query.push_str(&format!(" {factory}"));
    }
    for port in ports.as_object()?.values().take(4) {
        if let Some(shape) = measured_shape(&port["shape"]) {
            query.push_str(&format!(" shape {shape}"));
        }
        if let Some(dtype) = port["dtype"].as_str().filter(|dtype| {
            dtype.len() <= 32
                && dtype
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_'))
        }) {
            query.push_str(&format!(" dtype {dtype}"));
        }
    }
    Some(query)
}

fn request(
    agent: &Agent,
    address: SocketAddr,
    token: &str,
    endpoint: &str,
    payload: Option<Value>,
    deadline: Instant,
) -> Result<Value, Failure> {
    let remaining = deadline
        .checked_duration_since(Instant::now())
        .ok_or(Failure::Timeout)?;
    let url = format!("http://{address}{endpoint}");
    let authorization = format!("Bearer {token}");
    let response = if let Some(payload) = payload {
        agent
            .post(&url)
            .config()
            .timeout_global(Some(remaining))
            .build()
            .header("Authorization", &authorization)
            .header("Content-Type", "application/json")
            .send(payload.to_string().as_bytes())
    } else {
        agent
            .get(&url)
            .config()
            .timeout_global(Some(remaining))
            .build()
            .header("Authorization", &authorization)
            .call()
    };
    let mut response = response.map_err(|error| match error {
        ureq::Error::StatusCode(401 | 403) => Failure::Authorization,
        ureq::Error::StatusCode(409) => Failure::Busy,
        ureq::Error::StatusCode(404) => Failure::Missing,
        ureq::Error::StatusCode(503) => Failure::TemporarilyUnavailable,
        ureq::Error::Timeout(_) => Failure::Timeout,
        ureq::Error::StatusCode(400..=499) => Failure::InvalidResponse,
        _ => Failure::Unavailable,
    })?;
    if !response.status().is_success() {
        return Err(Failure::InvalidResponse);
    }
    let mut bytes = Vec::new();
    response
        .body_mut()
        .as_reader()
        .take(MAX_RESPONSE + 1)
        .read_to_end(&mut bytes)
        .map_err(|error| {
            if error.kind() == std::io::ErrorKind::TimedOut || Instant::now() >= deadline {
                Failure::Timeout
            } else {
                Failure::Unavailable
            }
        })?;
    if bytes.len() as u64 > MAX_RESPONSE {
        return Err(Failure::InvalidResponse);
    }
    serde_json::from_slice(&bytes).map_err(|_| Failure::InvalidResponse)
}

fn identifier(text: &str) -> bool {
    text.len() == 32
        && text
            .bytes()
            .all(|byte| byte.is_ascii_digit() || matches!(byte, b'a'..=b'f'))
}

fn clean(text: &Value, limit: usize) -> Option<String> {
    let value: String = text
        .as_str()?
        .chars()
        .filter(|c| !c.is_control() || matches!(c, '\n' | '\t'))
        .take(limit)
        .collect();
    (!value.trim().is_empty()).then_some(value)
}

fn https_link(value: &Value) -> Option<&str> {
    let value = value.as_str()?;
    if value.len() > 2048 {
        return None;
    }
    let uri: Uri = value.parse().ok()?;
    (uri.scheme_str() == Some("https")
        && uri
            .authority()
            .is_some_and(|part| !part.as_str().contains('@')))
    .then_some(value)
}

fn read_config(config_path: &Path) -> Result<Config, Failure> {
    if !fs::metadata(config_path).is_ok_and(|metadata| metadata.is_file()) {
        return Err(Failure::InvalidConfig);
    }
    let mut bytes = Vec::new();
    File::open(config_path)
        .and_then(|file| file.take(8193).read_to_end(&mut bytes))
        .map_err(|_| Failure::InvalidConfig)?;
    if bytes.len() > 8192 {
        return Err(Failure::InvalidConfig);
    }
    let config: Config = serde_json::from_slice(&bytes).map_err(|_| Failure::InvalidConfig)?;
    let timeout = config.timeout_seconds.unwrap_or(DEFAULT_TIMEOUT_SECONDS);
    if config.expected_snapshot_id.is_empty()
        || config.expected_snapshot_id.len() > 512
        || !config.token_file.is_absolute()
        || config
            .knowledge_artifacts
            .as_deref()
            .is_some_and(|path| !path.is_absolute())
        || config
            .knowledge_snapshot
            .as_deref()
            .is_some_and(|path| !path.is_absolute())
        || config
            .snapshot_run_id
            .as_deref()
            .is_some_and(|id| !identifier(id))
        || config
            .workspace
            .as_ref()
            .is_some_and(|scope| !scope.valid())
        || config
            .knowledge_dataset
            .as_ref()
            .is_some_and(|id| clean(&json!(id), 256).as_ref() != Some(id))
        || !(1..=45).contains(&timeout)
        || config
            .design_timeout_seconds
            .is_some_and(|value| !(1..=90).contains(&value))
        || config
            .design_sources
            .iter()
            .filter(|source| matches!(source.topic, Topic::Experience))
            .count()
            > 1
        || config
            .design_sources
            .iter()
            .filter(|source| !matches!(source.topic, Topic::Experience))
            .count()
            > 4
        || config.design_sources.iter().any(|source| {
            clean(&json!(source.label), 80).as_deref() != Some(source.label.as_str())
                || source.source_family.as_ref().is_some_and(|family| {
                    family.is_empty() || family.len() > 160 || family.chars().any(char::is_control)
                })
                || source.record_ids.len() > 32
                || source.source_revisions.len() > 16
                || source
                    .source_revisions
                    .iter()
                    .any(|revision| clean(&json!(revision), 160).as_ref() != Some(revision))
                || source.record_ids.iter().any(|id| {
                    id.strip_prefix("urn:newera:record:")
                        .is_none_or(|digest| digest.len() != 64 || !digest.bytes().all(lower_hex))
                })
        })
        || config
            .design_sources
            .iter()
            .map(|source| &source.label)
            .collect::<HashSet<_>>()
            .len()
            != config.design_sources.len()
    {
        return Err(Failure::InvalidConfig);
    }
    Ok(config)
}

fn lower_hex(byte: u8) -> bool {
    byte.is_ascii_digit() || matches!(byte, b'a'..=b'f')
}

struct QueryClient {
    config: Config,
    address: SocketAddr,
    token: String,
    agent: Agent,
    deadline: Instant,
    job: Option<String>,
    queue_ms: AtomicU64,
}

struct Publication {
    request_id: String,
    id: String,
    result: Value,
}

impl QueryClient {
    fn open(config_path: &Path) -> Result<Self, Failure> {
        let config = read_config(config_path)?;
        let address = local_address(&config.endpoint).ok_or(Failure::InvalidConfig)?;
        let token = private_token(&config.token_file).ok_or(Failure::InvalidConfig)?;
        let agent = Agent::config_builder()
            .proxy(None)
            .max_redirects(0)
            .timeout_connect(Some(Duration::from_secs(2)))
            .build()
            .into();
        let deadline = Instant::now()
            + Duration::from_secs(config.timeout_seconds.unwrap_or(DEFAULT_TIMEOUT_SECONDS));
        Ok(Self {
            config,
            address,
            token,
            agent,
            deadline,
            job: None,
            queue_ms: AtomicU64::new(0),
        })
    }

    fn open_design(config_path: &Path) -> Result<Self, Failure> {
        let mut client = Self::open(config_path)?;
        if let Some(seconds) = client.config.design_timeout_seconds {
            client.deadline = Instant::now() + Duration::from_secs(seconds);
        }
        Ok(client)
    }

    fn persistent(config: &Path, job: &str) -> Result<Self, Failure> {
        let mut client = Self::open_design(config)?;
        client.job = Some(job.into());
        Ok(client)
    }

    fn post(&self, route: &str, body: Value) -> Result<Value, Failure> {
        request(
            &self.agent,
            self.address,
            &self.token,
            route,
            Some(body),
            self.deadline,
        )
    }

    fn get(&self, route: &str) -> Result<Value, Failure> {
        request(
            &self.agent,
            self.address,
            &self.token,
            route,
            None,
            self.deadline,
        )
    }

    fn confirm_live(&self, publication: &Publication) -> Result<(), Failure> {
        let value = self.post(
            "/v1/query/read",
            json!({
                "request_id":publication.request_id,"publication_id":publication.id,
            }),
        )?;
        if value["snapshot_id"] != self.config.expected_snapshot_id
            || value["publication_id"] != publication.id
            || value["hits"] != publication.result["hits"]
        {
            return Err(Failure::SnapshotMismatch);
        }
        Ok(())
    }

    fn query(&self, mut terms: Value) -> Result<Publication, Failure> {
        terms["expected_snapshot_id"] = json!(self.config.expected_snapshot_id);
        let request_id: String = if let Some(job) = &self.job {
            format!(
                "{:x}",
                Sha256::digest(json!([job, terms]).to_string().as_bytes())
            )[..32]
                .into()
        } else {
            let mut random = [0u8; 16];
            getrandom::fill(&mut random).map_err(|_| Failure::Unavailable)?;
            random.iter().map(|byte| format!("{byte:02x}")).collect()
        };
        let mut payload = json!({"request_id":request_id,"request":terms});
        if let Some(run) = &self.config.snapshot_run_id {
            payload["snapshot_run_id"] = json!(run);
        }
        let submitted = if self.job.is_some() {
            self.submit_persistent(&request_id, &payload)?
        } else {
            match self.post("/v1/query", payload.clone()) {
                Err(Failure::Busy)
                    if self.deadline.saturating_duration_since(Instant::now())
                        > Duration::from_secs(1) =>
                {
                    std::thread::sleep(Duration::from_secs(1));
                    self.post("/v1/query", payload)?
                }
                result => result?,
            }
        };
        if submitted["request_id"] != request_id {
            return Err(Failure::InvalidResponse);
        }
        if submitted["publication_state"] != "published" {
            return Err(Failure::Unavailable);
        }
        let publication_id = submitted["publication_id"]
            .as_str()
            .filter(|id| identifier(id))
            .ok_or(Failure::InvalidResponse)?;
        let result = self.post(
            "/v1/query/read",
            json!({"request_id":request_id,"publication_id":publication_id}),
        )?;
        if result["publication_id"] != publication_id || !result["hits"].is_array() {
            return Err(Failure::InvalidResponse);
        }
        if result["snapshot_id"] != self.config.expected_snapshot_id {
            return Err(Failure::SnapshotMismatch);
        }
        Ok(Publication {
            request_id,
            id: publication_id.to_owned(),
            result,
        })
    }

    fn submit_persistent(&self, id: &str, payload: &Value) -> Result<Value, Failure> {
        let route = format!("/v1/query/status/{id}");
        let mut unavailable_attempts = 0;
        loop {
            if Instant::now() >= self.deadline {
                return Err(Failure::Timeout);
            }
            let submit = match self.get(&route) {
                Ok(found) if found["request_id"] != id => return Err(Failure::InvalidResponse),
                Ok(found) if found["publication_state"] == "published" => return Ok(found),
                Ok(found) if found["resume_candidate"] == true => {
                    self.post("/v1/query/resume", json!({"request_id":id}))
                }
                Ok(found)
                    if matches!(
                        found["state"].as_str(),
                        Some("running" | "queued" | "not_started")
                    ) =>
                {
                    Err(Failure::Busy)
                }
                Ok(_) => return Err(Failure::Unavailable),
                Err(Failure::Missing) => self.post("/v1/query", payload.clone()),
                Err(error) => Err(error),
            };
            match submit {
                Err(Failure::TemporarilyUnavailable) if unavailable_attempts < 3 => {
                    unavailable_attempts += 1;
                }
                Err(Failure::Busy) => {
                    unavailable_attempts = 0;
                }
                value => return value,
            }
            let remaining = self.deadline.saturating_duration_since(Instant::now());
            let wait = remaining.min(Duration::from_millis(500));
            std::thread::sleep(wait);
            self.queue_ms
                .fetch_add(wait.as_millis() as u64, Ordering::Relaxed);
        }
    }
}

fn query(config_path: &Path, terms: &str, limit: usize) -> Result<(String, Value), Failure> {
    let publication =
        QueryClient::open(config_path)?.query(json!({"query":terms,"limit":limit}))?;
    Ok((publication.id, publication.result))
}

pub(super) fn check(config_path: &Path) -> Value {
    // Exercise the same authorized publication and read as a repair, with no
    // workspace context. An empty result still proves the route is usable.
    match query(config_path, "PyTorch tensor shape compatibility", 1) {
        Ok(_) => json!({"status":"ready"}),
        Err(error) => json!({"status":"error","code":error.code()}),
    }
}

pub(super) fn retrieve(config_path: &Path, context: &Value) -> Result<Value, Failure> {
    let terms = query_terms(context).ok_or(Failure::NoFailureContext)?;
    evidence(config_path, &terms)
}

pub(super) fn retrieve_design(config_path: &Path, context: &Value) -> Result<Value, Failure> {
    let terms = design_terms(context).ok_or(Failure::NoDesignContext)?;
    evidence(config_path, &terms)
}

pub(super) fn scope(config_path: &Path) -> Value {
    let result = read_config(config_path).and_then(|config| {
        local_address(&config.endpoint).ok_or(Failure::InvalidConfig)?;
        private_token(&config.token_file).ok_or(Failure::InvalidConfig)?;
        Ok(json!({
            "status":"configured", "snapshot_id":config.expected_snapshot_id,
            "sources":config.design_sources.iter().filter(|source| !matches!(source.topic, Topic::Experience))
                .map(|source| &source.label).collect::<Vec<_>>(),
            "experience_writer":config.experience_writer.is_some(),
        }))
    });
    result.unwrap_or_else(|error| json!({"status":error.code()}))
}

pub(super) fn write_experience(config_path: &Path, action: &str, input: &Value) -> Value {
    use std::io::Write;
    use std::process::{Command, Stdio};
    let Some(config) = read_config(config_path)
        .ok()
        .and_then(|config| config.experience_writer)
    else {
        return json!({"status":"not_configured"});
    };
    if !config.python.is_absolute()
        || !config.snapshot_file.is_absolute()
        || clean(&json!(config.dataset_id), 160).as_deref() != Some(&config.dataset_id)
        || https_link(&json!(config.source_url)).is_none()
    {
        return json!({"status":"configuration_invalid"});
    }
    let child = Command::new(&config.python)
        .args(["-c", include_str!("newera_experience.py"), action])
        .arg(config_path)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn();
    let Ok(mut child) = child else {
        return json!({"status":"writer_unavailable"});
    };
    let sent = child.stdin.take().is_some_and(|mut channel| {
        serde_json::to_writer(&mut channel, input).is_ok() && channel.flush().is_ok()
    });
    if !sent {
        let _ = child.kill();
        let _ = child.wait();
        return json!({"status":"writer_unavailable"});
    }
    match child.wait_with_output() {
        Ok(response) if response.status.success() && response.stdout.len() <= 64 * 1024 => {
            serde_json::from_slice(&response.stdout)
                .unwrap_or_else(|_| json!({"status":"writer_unavailable"}))
        }
        _ => json!({"status":"writer_unavailable"}),
    }
}

fn project_query(intent: &str, source: Option<&DesignSource>) -> Value {
    let topic = source.map_or(Topic::Project, |source| source.topic);
    let mut query = json!({
        "query":format!("{} · {}", topic.terms(), intent),
        "limit":HIT_LIMIT,
        "max_chunks_per_record":1,
    });
    if let Some(source) = source {
        if let Some(family) = &source.source_family {
            query["source_family"] = json!(family);
        }
        if !source.record_ids.is_empty() {
            query["include_record_ids"] = json!(source.record_ids);
        }
    }
    query
}

fn observed_component_symbols(context: &Value) -> Vec<&str> {
    let operators = context["operators"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|item| item["reference"].as_str());
    let losses = context["project_workflow"]["losses"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(Value::as_str);
    operators
        .chain(losses)
        .filter_map(|reference| reference.split_once(':').map(|(_, symbol)| symbol))
        .filter(|symbol| {
            symbol.len() <= 120
                && symbol.split('.').all(|part| {
                    !part.is_empty()
                        && part
                            .bytes()
                            .all(|byte| byte.is_ascii_alphanumeric() || byte == b'_')
                })
        })
        .take(90)
        .collect()
}

fn attach_definitions(
    client: &QueryClient,
    publication: &Publication,
    hits: &mut [Value],
    context: &Value,
) -> Result<(), Failure> {
    let symbols = observed_component_symbols(context);
    let mut bindings = Vec::new();
    for hit in hits
        .iter_mut()
        .filter(|hit| hit["excerpt"].is_string())
        .take(4)
    {
        let excerpt = hit["excerpt"].as_str().expect("filtered");
        let Some(symbol) = symbols.iter().find(|symbol| {
            excerpt.contains(&format!("def {symbol}("))
                || excerpt.contains(&format!("class {symbol}("))
        }) else {
            continue;
        };
        let reference = json!({"request_id":publication.request_id,"publication_id":publication.id,
            "record_id":hit["record_id"],"symbol":symbol,"limit":4});
        let fragment = match client.post("/v1/query/python-fragments", reference) {
            Ok(fragment) => fragment,
            Err(Failure::Authorization | Failure::SnapshotMismatch) => {
                // A readable record can be ineligible for optional code expansion.
                client.confirm_live(publication)?;
                continue;
            }
            Err(_) => continue,
        };
        if fragment["publication_id"] != publication.id
            || fragment["snapshot_id"] != client.config.expected_snapshot_id
            || fragment["record_origin"] != "returned_evidence"
            || fragment["fragment"]["source_sha256"] != hit["record_sha256"]
        {
            continue;
        }
        let has_definition = fragment["fragment"]["definitions"]
            .as_array()
            .is_some_and(|items| !items.is_empty());
        if has_definition {
            hit["observed_symbol"] = json!(symbol);
        }
        if let Some(name) = &client.config.code_graph_name {
            let record = hit["record_id"].clone();
            let result = client.post(
                "/v1/query/code-symbols",
                json!({
                    "request_id":publication.request_id,"publication_id":publication.id,
                    "record_id":record,"graph_name":name,"limit":12,
                }),
            );
            match result {
                Ok(value)
                    if value["record_id"] == record
                        && value["publication_id"] == publication.id =>
                {
                    if let Some(matched) = value["symbols"]
                        .as_array()
                        .into_iter()
                        .flatten()
                        .find_map(|row| {
                            let name = row["symbol"].as_str()?;
                            (row["record_id"] == record
                                && (name == *symbol || name.ends_with(&format!(".{symbol}"))))
                            .then_some(name)
                        })
                    {
                        bindings.push(json!({"record_id":record,"symbol":matched}));
                    }
                }
                Err(Failure::Authorization) => client.confirm_live(publication)?,
                _ => {}
            }
        }
    }
    if let Some(graph_name) = &client.config.code_graph_name
        && (2..=4).contains(&bindings.len())
    {
        let graph = client.post(
            "/v1/query/code-graph",
            json!({
                "request_id":publication.request_id,"publication_id":publication.id,
                "graph_name":graph_name,"bindings":bindings,
            }),
        );
        match graph {
            Ok(value) if value["publication_id"] == publication.id => {
                if let Some(first) = hits.first_mut() {
                    first["code_graph_symbol_count"] = json!(bindings.len());
                }
            }
            Err(Failure::Authorization) => client.confirm_live(publication)?,
            _ => {}
        }
    }
    Ok(())
}

fn experience_documents(hits: &[Value]) -> std::collections::HashMap<&str, Value> {
    // The index may split a small receipt across several hits. Only accept
    // contiguous text whose entire digest matches the cited record digest.
    let mut grouped = std::collections::HashMap::<_, Vec<_>>::new();
    for hit in hits {
        if let Some(record) = hit["record_stable_id"].as_str() {
            grouped.entry(record).or_default().push(hit);
        }
    }
    grouped
        .into_iter()
        .filter_map(|(record, mut parts)| {
            parts.sort_by_key(|part| part["start_char"].as_u64());
            let expected = parts.first()?["citation"]["record_sha256"].as_str()?;
            let mut assembled = Vec::new();
            for part in parts {
                if part["citation"]["record_sha256"] != expected {
                    return None;
                }
                let start = part["start_char"].as_u64()?.try_into().ok()?;
                let end: usize = part["end_char"].as_u64()?.try_into().ok()?;
                let content: Vec<_> = part["content"].as_str()?.chars().take(4097).collect();
                if end > 4096
                    || end.checked_sub(start) != Some(content.len())
                    || start > assembled.len()
                {
                    return None;
                }
                let overlap = (assembled.len() - start).min(content.len());
                if assembled[start..start + overlap] != content[..overlap] {
                    return None;
                }
                assembled.extend_from_slice(&content[overlap..]);
            }
            let text: String = assembled.into_iter().collect();
            if format!("{:x}", Sha256::digest(text.as_bytes())) != expected {
                return None;
            }
            let document: Value = serde_json::from_str(&text).ok()?;
            (document["schema"] == super::experience::SCHEMA).then_some((record, document))
        })
        .collect()
}

fn quoted_hits(
    client: &QueryClient,
    publication: &Publication,
    label: Option<&str>,
    experience: Option<&Value>,
) -> Result<Vec<Value>, Failure> {
    let mut quotes = Vec::new();
    let mut hits = Vec::new();
    let mut claims = Vec::new();
    let returned = publication.result["hits"]
        .as_array()
        .ok_or(Failure::InvalidResponse)?;
    let documents = experience.map(|_| experience_documents(returned));
    let mut seen_records = HashSet::new();
    for hit in returned {
        let id = hit["id"]
            .as_str()
            .filter(|id| !id.is_empty() && id.len() <= 256)
            .ok_or(Failure::InvalidResponse)?;
        let record = hit["record_stable_id"]
            .as_str()
            .filter(|id| !id.is_empty() && id.len() <= 256)
            .ok_or(Failure::InvalidResponse)?;
        if !workspace::current(&client.config, record) {
            continue;
        }
        let content = hit["content"].as_str().ok_or(Failure::InvalidResponse)?;
        let document = serde_json::from_str::<Value>(content).ok();
        let historical = match &documents {
            Some(documents) => documents.get(record),
            None => document
                .as_ref()
                .filter(|doc| doc["schema"] == super::experience::SCHEMA),
        };
        if let Some(doc) = historical {
            if experience.is_none_or(|context| history_exclusion(doc, context).is_some()) {
                continue;
            }
            if !seen_records.insert(record) {
                continue;
            }
        } else if experience.is_some() {
            continue;
        }
        let excerpt_limit = if historical.is_some() { 2048 } else { 700 };
        let quote: String = content.chars().take(excerpt_limit).collect();
        if quote.trim().is_empty() {
            continue;
        }
        let start = hit["start_char"].as_u64().ok_or(Failure::InvalidResponse)?;
        let end = start
            .checked_add(quote.chars().count() as u64)
            .ok_or(Failure::InvalidResponse)?;
        let digest = format!("{:x}", Sha256::digest(quote.as_bytes()));
        let index = quotes.len();
        quotes.push(json!({"chunk_id":id,"quote":quote,"start_char":start,"end_char":end}));
        claims.push(json!({
            "claim_id":format!("quote-{index}"),"claim_text":"Source excerpt matches the stored record",
            "kind":"source_quote","required_record_ids":[record],"span_request_index":index,
            "expected_span_sha256":digest,
        }));
        hits.push(json!({
            "id":format!("{}:{index}", publication.id), "chunk_id":id, "record_id":record,
            "source_url":https_link(&hit["citation"]["source_url"]),
            "source_revision":clean(&hit["citation"]["upstream_revision"], 128),
            "source_family":clean(&hit["citation"]["source_family"], 256),
            "excerpt": clean(&json!(quote), excerpt_limit),
            "span_sha256":digest,"source_char_range":[start,end],"source_category":label,
            "assembled_record_sha256":historical.map(|_| &hit["citation"]["record_sha256"]),
            "experience":historical.map(|doc| json!({"outcome":doc["outcome"],"scope":doc["scope"],
                "title":doc["title"],"receipt_sha256":doc["receipt_sha256"],"torch":doc["torch"],
                "observations":doc["observations"],
                "changes":doc["changes"],"failure_code":doc["code"],"reviewed_note":doc["reviewed_note"],
                "execution":doc["execution"],
                "expires_at":doc["expires_at"],
                "protected_metrics_match":experience.is_some_and(|context|context["protected_metrics"].is_string()
                    && context["protected_metrics"]==doc["protected_metrics"]),
                "editable_subgraph":(experience.is_some_and(|context| context["transfer"] == "editable_subgraph")
                    && doc["subgraph"]["version"] == 1).then(|| json!({
                        "version":1,"boundaries":doc["subgraph"]["boundaries"].as_array().map(Vec::len),
                        "definitions":doc["subgraph"]["definitions"].as_array().map(Vec::len),
                    })),
                "match_basis":if experience.is_some_and(|context| context["transfer"] == "editable_subgraph") {
                    "verified_editable_subgraph"
                } else if experience.is_some_and(|context| context["local_behavior"].is_string()
                    && doc["local_behavior"] == context["local_behavior"]) {"local_behavior"} else {"full_topology"},
                "recheck":"Current batch, targets, contract coverage and metrics must be verified again."})),
        }));
        if quotes.len() == if experience.is_some() { 12 } else { HIT_LIMIT } {
            break;
        }
    }
    if hits.is_empty() {
        return Ok(hits);
    }
    let bundle = client.post(
        "/v1/query/evidence-bundle",
        json!({
            "request_id":publication.request_id,"publication_id":publication.id,
            "claims":claims,"spans":quotes,
        }),
    );
    let (proof, spans_key, bundle_id) = match bundle {
        Ok(bundle)
            if bundle["schema"] == "newera-typed-evidence-bundle-v1"
                && bundle["authorization_state"]
                    == "current_audit_scope_revalidated_after_compilation" =>
        {
            let bundle_id = clean(&bundle["bundle_id"], 256).ok_or(Failure::InvalidResponse)?;
            (bundle, "verified_spans", Some(bundle_id))
        }
        // A local-review catalog can publish quotes without a dossier.
        Err(Failure::InvalidResponse) => {
            let proof = client.post("/v1/query/evidence", json!({
                "request_id":publication.request_id,"publication_id":publication.id,"spans":quotes,
            }))?;
            if proof["schema"] != "newera-scoped-evidence-chain-v1" {
                return Err(Failure::InvalidResponse);
            }
            (proof, "results", None)
        }
        Ok(_) => return Err(Failure::InvalidResponse),
        Err(error) => return Err(error),
    };
    if proof["publication_id"] != publication.id
        || proof["snapshot_id"] != client.config.expected_snapshot_id
    {
        return Err(Failure::InvalidResponse);
    }
    let verified = proof[spans_key]
        .as_array()
        .ok_or(Failure::InvalidResponse)?;
    hits.retain_mut(|hit| {
        let Some(span) = verified.iter().find(|span| {
            span["status"] == "verified_exact"
                && span["stored_record_status"] == "verified_stored_record_digest"
                && span["record_stable_id"] == hit["record_id"]
                && span["chunk_id"] == hit["chunk_id"]
                && span["span_sha256"] == hit["span_sha256"]
                && span["source_char_range"] == hit["source_char_range"]
                && (hit["assembled_record_sha256"].is_null()
                    || span["record_sha256"] == hit["assembled_record_sha256"])
        }) else {
            return false;
        };
        hit["record_sha256"] = span["record_sha256"].clone();
        if let Some(hit) = hit.as_object_mut() {
            hit.remove("assembled_record_sha256");
        }
        hit["bundle_id"] = json!(bundle_id);
        true
    });
    Ok(hits)
}

fn history_exclusion(doc: &Value, context: &Value) -> Option<&'static str> {
    let digest_differs = |left: &Value, right: &Value| {
        super::experience::valid_digest(left) && super::experience::valid_digest(right) && left != right
    };
    if super::experience::expired(&doc["expires_at"]) {
        return Some("expired");
    }
    if context["transfer"] == "editable_subgraph" {
        return (doc["outcome"] != "passed" || doc["subgraph"]["version"] != 1)
            .then_some("no_verified_editable_subgraph");
    }
    if doc["torch"] != context["torch"] {
        return Some("runtime_version_changed");
    }
    if digest_differs(&doc["observations"]["heldout_cohort"], &context["heldout_cohort"]) {
        return Some("heldout_cohort_changed");
    }
    if digest_differs(&doc["protected_metrics"], &context["protected_metrics"]) {
        return Some("protected_metrics_changed");
    }
    let anchored = super::experience::valid_digest(&doc["local_behavior"])
        && super::experience::valid_digest(&context["local_behavior"]);
    if anchored && doc["local_behavior"] != context["local_behavior"]
        || !anchored && doc["topology"] != context["topology"]
    {
        return Some("implementation_scope_changed");
    }
    None
}

pub(super) fn retrieve_project(config_path: &Path, context: &Value) -> Result<Value, Failure> {
    let client = QueryClient::open_design(config_path)?;
    project_for(&client, context)
}

fn project_for(client: &QueryClient, context: &Value) -> Result<Value, Failure> {
    let selection = &context["project_evidence"];
    let mut intent = clean(&selection["intent"], 900).ok_or(Failure::NoDesignContext)?;
    if let Some(version) = context["project_workflow"]["torch"]
        .as_str()
        .or_else(|| context["impact"]["torch"].as_str())
        .filter(|text| {
            !text.is_empty()
                && text.len() <= 64
                && text
                    .bytes()
                    .all(|byte| byte.is_ascii_alphanumeric() || b".+-_".contains(&byte))
        })
    {
        intent.push_str(" · installed PyTorch ");
        intent.push_str(version);
    }
    let nodes = context["topology"]["nodes"].as_array();
    for output in context["impact"]["outputs"]
        .as_array()
        .into_iter()
        .flatten()
        .take(8)
    {
        if let Some(name) = clean(&output["output"], 64) {
            intent.push_str(" · affected output ");
            intent.push_str(&name);
        }
        for objective in output["objectives"]
            .as_array()
            .into_iter()
            .flatten()
            .take(4)
        {
            if let Some(target) = clean(&objective["target"], 64) {
                intent.push_str(" target ");
                intent.push_str(&target);
            }
        }
    }
    for kind in ["input", "output"] {
        if let Some(nodes) = nodes {
            let count = nodes.iter().filter(|node| node["kind"] == kind).count();
            if count > 0 {
                intent.push_str(&format!(" · {count} {kind} ports"));
            }
        }
    }
    if selection["snapshot_id"] != client.config.expected_snapshot_id {
        return Err(Failure::SnapshotMismatch);
    }
    let selected = selection["sources"]
        .as_array()
        .ok_or(Failure::NoDesignContext)?;
    let sources: Vec<_> = client
        .config
        .design_sources
        .iter()
        .filter(|source| !matches!(source.topic, Topic::Experience))
        .filter(|source| selected.iter().any(|value| value == &source.label))
        .collect();
    let selected_profile = !client
        .config
        .design_sources
        .iter()
        .any(|source| !matches!(source.topic, Topic::Experience));
    if sources.len() != selected.len() || (!selected_profile && sources.is_empty()) {
        return Err(Failure::InvalidConfig);
    }
    if sources.len() > 1
        && sources
            .iter()
            .all(|source| !source.record_ids.is_empty() && source.source_family.is_none())
    {
        let ids: std::collections::BTreeSet<_> = sources
            .iter()
            .flat_map(|source| &source.record_ids)
            .collect();
        let intent = sources
            .iter()
            .map(|source| source.topic.terms())
            .collect::<Vec<_>>()
            .join("; ")
            + " · "
            + &intent;
        let mut request = project_query(&intent, None);
        request["include_record_ids"] = json!(ids);
        let publication = client.query(request)?;
        let mut evidence = quoted_hits(client, &publication, None, None)?;
        let before = evidence.len();
        evidence.retain(|hit| {
            sources.iter().any(|source| {
                source.admits(hit)
                    && source
                        .record_ids
                        .iter()
                        .any(|id| hit["record_id"] == id.as_str())
            })
        });
        let excluded = before - evidence.len();
        if selection["mode"].is_null() {
            attach_definitions(client, &publication, &mut evidence, context)?;
        }
        for item in &mut evidence {
            if let Some(source) = sources.iter().find(|source| {
                source.admits(item)
                    && source
                        .record_ids
                        .iter()
                        .any(|id| item["record_id"] == id.as_str())
            }) {
                item["source_category"] = json!(source.label);
                if matches!(source.topic, Topic::Method) {
                    item["source_topic"] = json!("method");
                }
            }
        }
        return Ok(json!({
            "status":if evidence.is_empty() {"no_matches"} else {"found"},
            "snapshot_id":client.config.expected_snapshot_id,
            "publications":[{"id":publication.id,"request_id":publication.request_id}],"evidence":evidence,
            "project_sources":[{"status":"verified","excluded_revision_count":excluded}],
        }));
    }
    let queries = if selected_profile {
        vec![None]
    } else {
        sources.into_iter().map(Some).collect()
    };
    let mut publications = Vec::new();
    let mut evidence = Vec::new();
    let mut source_states = Vec::new();
    let mut failure = None;
    for source in queries {
        if source.is_some_and(|source| matches!(source.topic, Topic::Experience)) {
            continue;
        }
        let label = source.map(|source| source.label.as_str());
        let outcome = (|| {
            let publication = client.query(project_query(&intent, source))?;
            let mut quotes = quoted_hits(client, &publication, label, None)?;
            let before = quotes.len();
            if let Some(source) = source {
                quotes.retain(|hit| source.admits(hit));
                for quote in &mut quotes {
                    if let Some(family) = &source.source_family {
                        quote["source_family"] = json!(family);
                    }
                    if matches!(source.topic, Topic::Method) {
                        quote["source_topic"] = json!("method");
                    }
                }
            }
            if selection["mode"].is_null() {
                attach_definitions(client, &publication, &mut quotes, context)?;
            }
            let excluded = before - quotes.len();
            Ok::<_, Failure>((publication, quotes, excluded))
        })();
        match outcome {
            Ok((publication, quotes, excluded)) => {
                source_states.push(json!({"source":label,"status":if quotes.is_empty() {"no_matches"} else {"found"},
                    "excluded_revision_count":excluded}));
                publications.push(json!({"id":publication.id,"request_id":publication.request_id}));
                evidence.extend(quotes);
            }
            Err(Failure::SnapshotMismatch) => return Err(Failure::SnapshotMismatch),
            Err(error) => {
                source_states.push(json!({"source":label,"status":error.code()}));
                failure = Some(error);
            }
        }
    }
    if evidence.is_empty()
        && let Some(error) = failure
    {
        return Err(error);
    }
    Ok(json!({
        "status":if evidence.is_empty() {"no_matches"} else {"found"},
        "snapshot_id":client.config.expected_snapshot_id,"publications":publications,"evidence":evidence,"project_sources":source_states,
    }))
}

pub(super) fn retrieve_experience(config_path: &Path, context: &Value) -> Result<Value, Failure> {
    let client = QueryClient::open_design(config_path)?;
    experience_for(&client, context)
}

pub(super) fn resolve_experience(
    config_path: &Path, record: &Value, raw: &Value,
) -> Result<Value, Failure> {
    let id = record.as_str().filter(|id| id.strip_prefix("urn:newera:record:")
        .is_some_and(|digest| digest.len()==64 && digest.bytes().all(lower_hex)))
        .ok_or(Failure::InvalidResponse)?;
    let text = raw.as_str().filter(|text| text.len() <= 4096).ok_or(Failure::InvalidResponse)?;
    let document: Value = serde_json::from_str(text).map_err(|_| Failure::InvalidResponse)?;
    if document["schema"] != super::experience::SCHEMA
        || !super::experience::valid_digest(&document["receipt_sha256"])
    {
        return Err(Failure::InvalidResponse);
    }
    let client = QueryClient::open_design(config_path)?;
    let source = client.config.design_sources.iter().find(|source| {
        matches!(source.topic, Topic::Experience) && source.record_ids.iter().any(|record| record == id)
    }).ok_or(Failure::Authorization)?;
    if !workspace::current(&client.config, id) || super::experience::expired(&document["expires_at"]) {
        return Err(Failure::Authorization);
    }
    let dataset = client.config.knowledge_dataset.as_deref()
        .or_else(|| client.config.experience_writer.as_ref().map(|writer| writer.dataset_id.as_str()))
        .ok_or(Failure::InvalidConfig)?;
    let digest = format!("{:x}", Sha256::digest(text.as_bytes()));
    let revision = format!("sha256:{digest}");
    let source_record = format!("model-maven-experience-{digest}");
    let mut cursor = Value::Null;
    for _ in 0..8 {
        let mut filter = json!({"dataset_id":dataset,"active_only":true,"limit":50});
        if cursor.is_string() {
            filter["cursor"] = cursor.clone();
        }
        let page = client.post("/v1/scope", filter)?;
        if page["dataset_ids"] != json!([dataset]) || page["active_only"] != true {
            return Err(Failure::Authorization);
        }
        let rows = page["records"].as_array().ok_or(Failure::InvalidResponse)?;
        if let Some(item) = rows.iter().find(|item| item["id"] == id) {
            if item["upstream_revision"] != revision || item["source_record_id"] != source_record {
                return Err(Failure::SnapshotMismatch);
            }
            return Ok(json!({"status":"found","mode":"exact_record","snapshot_id":client.config.expected_snapshot_id,
                "evidence":[{"id":id,"record_id":id,"source_category":source.label,"exact_document":text,
                    "source_revision":revision,"title":document["title"],"receipt_sha256":document["receipt_sha256"]}]}));
        }
        cursor = page["next_cursor"].clone();
        if !cursor.is_string() {
            break;
        }
    }
    Err(Failure::Authorization)
}

fn experience_for(client: &QueryClient, context: &Value) -> Result<Value, Failure> {
    let experience = &context["project_experience"];
    let intent = clean(&experience["intent"], 500).ok_or(Failure::NoDesignContext)?;
    let topology = experience["topology"]
        .as_str()
        .filter(|text| text.len() == 64 && text.bytes().all(lower_hex))
        .ok_or(Failure::NoDesignContext)?;
    let local = experience["local_behavior"]
        .as_str()
        .filter(|_| super::experience::valid_digest(&experience["local_behavior"]))
        .unwrap_or(topology);
    let version = experience["torch"]
        .as_str()
        .filter(|text| {
            !text.is_empty()
                && text.len() < 64
                && text
                    .bytes()
                    .all(|byte| byte.is_ascii_alphanumeric() || b".+-_".contains(&byte))
        })
        .ok_or(Failure::NoDesignContext)?;
    if experience["snapshot_id"] != client.config.expected_snapshot_id {
        return Err(Failure::SnapshotMismatch);
    }
    let Some(source) =
        client.config.design_sources.iter().find(|source| {
            matches!(source.topic, Topic::Experience) && !source.record_ids.is_empty()
        })
    else {
        return Ok(
            json!({"status":"no_matches","snapshot_id":client.config.expected_snapshot_id,"evidence":[]}),
        );
    };
    let mut query = project_query(
        &format!("{intent} torch {version} topology {topology} local behavior {local}"),
        Some(source),
    );
    if experience["transfer"] == "editable_subgraph" {
        query["query"] = json!(format!("Reusable editable graph subgraph with ports and operator dependencies · {intent}"));
    }
    query["max_chunks_per_record"] = json!(6);
    query["limit"] = json!((source.record_ids.len() * 6).min(32));
    let publication = client.query(query)?;
    let mut excluded = std::collections::BTreeMap::new();
    if let Some(returned) = publication.result["hits"].as_array() {
        for (id, document) in experience_documents(returned) {
            if !workspace::current(&client.config, id) {
                *excluded.entry("withdrawn_or_changed").or_insert(0) += 1;
            } else if let Some(reason) = history_exclusion(&document, experience) {
                *excluded.entry(reason).or_insert(0) += 1;
            }
        }
    }
    let mut evidence = quoted_hits(client, &publication, Some(&source.label), Some(experience))?;
    evidence.sort_by_key(|item| match item["experience"]["scope"].as_str() {
        Some("heldout_comparison") => 0,
        Some("trial_failure") => 1,
        Some("experiment_falsified") => 1,
        Some("one_update") => 2,
        _ => 3,
    });
    let mut outcomes = std::collections::HashMap::new();
    evidence.retain(|item| {
        let result = item["experience"]["outcome"]
            .as_str()
            .unwrap_or_default()
            .to_owned();
        let count = outcomes.entry(result).or_insert(0);
        *count += 1;
        *count <= 2
    });
    evidence.truncate(HIT_LIMIT);
    Ok(json!({
        "status":if evidence.is_empty() {"no_matches"} else {"found"},
        "snapshot_id":client.config.expected_snapshot_id,
        "publications":[{"id":publication.id,"request_id":publication.request_id}],
        "evidence":evidence,"excluded_experience":excluded,
    }))
}

fn locally_current(config: &Config, receipt: &Value) -> bool {
    !receipt["evidence"]
            .as_array()
            .into_iter()
            .flatten()
            .any(|hit| hit["record_id"].as_str().is_some_and(|record| !workspace::current(config, record))
                || super::experience::expired(&hit["experience"]["expires_at"]))
        && receipt["relations"].as_array().into_iter().flatten()
            .flat_map(|relation| relation["observed_bindings"].as_array().into_iter().flatten())
            .all(|binding| binding["source_record"].as_str().is_none_or(|record|
                binding["source_path"].as_str().is_some_and(|expected|
                    workspace::current_path(config, record).and_then(Path::to_str)==Some(expected))))
}

pub(super) fn verified_experience(
    config: &Path, snapshot: &Value, reference: &Value, hit: &Value,
) -> Result<Value, &'static str> {
    let checked = (|| {
        let client = QueryClient::open_design(config)?;
        let record = hit["record_id"].as_str().ok_or(Failure::InvalidResponse)?;
        let approved = client.config.design_sources.iter().any(|source| {
            matches!(source.topic, Topic::Experience)
                && source.record_ids.iter().any(|id| id == record)
        });
        if !approved || !workspace::current(&client.config, record) {
            return Err(Failure::Authorization);
        }
        if snapshot != &client.config.expected_snapshot_id {
            return Err(Failure::SnapshotMismatch);
        }
        let valid = |name| reference[name].as_str().filter(|value| identifier(value)).ok_or(Failure::InvalidResponse);
        let (id, request) = (valid("id")?,valid("request_id")?);
        let result = client.post("/v1/query/read",json!({"publication_id":id,"request_id":request}))?;
        if result["publication_id"]!=id || result["snapshot_id"]!=client.config.expected_snapshot_id {
            return Err(Failure::SnapshotMismatch);
        }
        let hits = result["hits"].as_array().ok_or(Failure::InvalidResponse)?;
        experience_documents(hits).into_iter().find_map(|(name, document)| (name==record).then_some(document))
            .ok_or(Failure::Authorization)
    })();
    checked.map_err(|error| error.code())
}

pub(super) fn revalidate(config_path: &Path, receipt: &Value) -> Value {
    let mut affected = None;
    let result = (|| {
        let changed = receipt["rebind"] == true;
        let client = if changed {
            QueryClient::open_design(config_path)?
        } else {
            QueryClient::open(config_path)?
        };
        if !locally_current(&client.config, receipt) {
            return Err(Failure::Authorization);
        }
        if let Some(sources) = receipt.get("sources") {
            let sources = sources
                .as_array()
                .filter(|rows| rows.len() <= 64)
                .ok_or(Failure::InvalidResponse)?;
            for item in sources {
                if super::experience::expired(&item["expires_at"]) {
                    return Err(Failure::Authorization);
                }
                let id = item["record_id"].as_str().ok_or(Failure::InvalidResponse)?;
                if !workspace::current(&client.config, id) {
                    return Err(Failure::Authorization);
                }
                let allowed = client.config.design_sources.iter().any(|source| {
                    source.admits(item)
                        && if source.record_ids.is_empty() {
                            source.source_family.as_deref().is_some_and(|family| {
                                item["source_family"] == family
                                    && item["source_category"] == source.label
                            })
                        } else {
                            source.record_ids.iter().any(|record| record == id)
                        }
                });
                if !allowed {
                    return Err(Failure::Authorization);
                }
            }
        }
        if receipt["snapshot_id"] != client.config.expected_snapshot_id {
            if !changed {
                return Err(Failure::SnapshotMismatch);
            }
            let sources = receipt["sources"]
                .as_array()
                .filter(|rows| (1..=HIT_LIMIT).contains(&rows.len()))
                .ok_or(Failure::SnapshotMismatch)?;
            let records: std::collections::BTreeSet<_> = sources
                .iter()
                .map(|item| {
                    if item["kind"] != "project_requirement"
                        || !super::experience::valid_digest(&item["record_sha256"])
                        || !item["source_revision"].is_string()
                    {
                        return Err(Failure::SnapshotMismatch);
                    }
                    item["record_id"].as_str().ok_or(Failure::InvalidResponse)
                })
                .collect::<Result<_, _>>()?;
            let mut request = project_query(
                "Verify the same immutable source records in the current scope",
                None,
            );
            request["include_record_ids"] = json!(records);
            let publication = client.query(request)?;
            let current = quoted_hits(&client, &publication, None, None)?;
            if sources.iter().any(|prior| {
                !current.iter().any(|hit| {
                    prior["record_id"] == hit["record_id"]
                        && prior["record_sha256"] == hit["record_sha256"]
                        && prior["source_revision"] == hit["source_revision"]
                })
            }) {
                return Err(Failure::SnapshotMismatch);
            }
            return Ok(
                json!({"status":"ready","rebound_snapshot_id":client.config.expected_snapshot_id}),
            );
        }
        let publications = receipt["publications"]
            .as_array()
            .filter(|items| (1..=20).contains(&items.len()))
            .ok_or(Failure::InvalidResponse)?;
        for publication in publications {
            let id = publication["id"]
                .as_str()
                .filter(|id| identifier(id))
                .ok_or(Failure::InvalidResponse)?;
            let request_id = publication["request_id"]
                .as_str()
                .filter(|id| identifier(id))
                .ok_or(Failure::InvalidResponse)?;
            affected = Some(id);
            let result = client.post(
                "/v1/query/read",
                json!({"publication_id":id,"request_id":request_id}),
            )?;
            if result["publication_id"] != id
                || result["snapshot_id"] != client.config.expected_snapshot_id
            {
                return Err(Failure::SnapshotMismatch);
            }
        }
        Ok(json!({"status":"ready"}))
    })();
    result.unwrap_or_else(|error| json!({"status":error.code(),"publication":affected}))
}

fn evidence(config_path: &Path, terms: &str) -> Result<Value, Failure> {
    let config = read_config(config_path)?;
    let (publication_id, result) = query(config_path, terms, HIT_LIMIT)?;
    let mut seen = HashSet::new();
    let evidence: Vec<_> = result["hits"]
        .as_array()
        .ok_or(Failure::InvalidResponse)?
        .iter()
        .filter_map(|hit| {
            if hit["record_stable_id"]
                .as_str()
                .is_some_and(|record| !workspace::current(&config, record))
            {
                return None;
            }
            let id = clean(&hit["id"], 512)?;
            let excerpt = clean(&hit["content"], 1000)?;
            if !seen.insert(id.clone()) {
                return None;
            }
            Some(
                json!({"chunk_id":id,"record_id":clean(&hit["record_stable_id"], 256),
                "source_url":https_link(&hit["citation"]["source_url"]).or_else(|| https_link(&hit["source_url"])),
                "source_revision":clean(&hit["citation"]["upstream_revision"], 128), "excerpt":excerpt}),
            )
        })
        .take(HIT_LIMIT)
        .collect();
    Ok(
        json!({"status":if evidence.is_empty() {"no_matches"} else {"found"}, "publication_id":publication_id,
        "snapshot_id":result["snapshot_id"], "evidence":evidence}),
    )
}
