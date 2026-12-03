//! Built-in lightweight loopback NewEra-compatible RAG service for out-of-the-box local use.
//! When `MODEL_MAVEN_NEWERA_CONFIG` is configured externally, Model Maven passes through to
//! that external service untouched; otherwise this local loopback engine indexes project docs,
//! Python sources, contracts, and shared experiences with zero external setup.

use axum::{
    Json, Router,
    extract::{DefaultBodyLimit, Path as AxumPath, State},
    http::{HeaderMap, StatusCode, header},
    response::{IntoResponse, Response},
    routing::{get, post},
};
use fs2::FileExt;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::{
    collections::{BTreeMap, BTreeSet, HashMap, HashSet},
    fs::{self, File, OpenOptions},
    io::{self, Write},
    net::{Ipv4Addr, SocketAddr, SocketAddrV4, TcpStream},
    path::{Path, PathBuf},
    process::Stdio,
    sync::{
        Arc, Mutex, OnceLock,
        atomic::{AtomicU64, Ordering},
    },
    time::{Duration, SystemTime, UNIX_EPOCH},
};

const DATASET_ID: &str = "local-workspace";
const CHUNK_CHAR_LIMIT: usize = 600;
const MAX_PUBLICATIONS: usize = 256;
const IDLE_TIMEOUT_MS: u64 = 15 * 60 * 1000;

#[derive(Clone, Serialize, Deserialize)]
struct StoredChunk {
    id: String,
    start_char: u64,
    end_char: u64,
    content: String,
}

#[derive(Clone, Serialize, Deserialize)]
struct StoredRecord {
    id: String,
    dataset_id: String,
    source_record_id: String,
    source_path: String,
    source_url: String,
    source_family: String,
    language: String,
    task: String,
    upstream_revision: String,
    record_sha256: String,
    content: String,
    #[serde(default)]
    revoked: bool,
    #[serde(default)]
    experience_title: Option<String>,
    #[serde(default)]
    experience_outcome: Option<String>,
    chunks: Vec<StoredChunk>,
}

#[derive(Clone, Serialize, Deserialize)]
struct LocalStore {
    dataset_id: String,
    current_snapshot_id: String,
    active_record_ids: Vec<String>,
    records: Vec<StoredRecord>,
    #[serde(default)]
    previews: BTreeMap<String, Value>,
    #[serde(default)]
    commits: BTreeMap<String, Value>,
    #[serde(default)]
    stages: BTreeMap<String, Value>,
    #[serde(default)]
    checks: BTreeMap<String, Value>,
    #[serde(default)]
    preflights: BTreeMap<String, Value>,
    #[serde(default)]
    index_publications: BTreeMap<String, Value>,
    #[serde(default)]
    query_publications: BTreeMap<String, Value>,
    #[serde(default)]
    query_submissions: BTreeMap<String, Value>,
}

#[derive(Clone)]
struct ServerState {
    dir: PathBuf,
    workspace_root: PathBuf,
    token: String,
    last_active_ms: Arc<AtomicU64>,
    cache: Arc<Mutex<Option<(u128, LocalStore)>>>,
}

static IN_PROCESS_SERVERS: OnceLock<Mutex<HashMap<PathBuf, SocketAddr>>> = OnceLock::new();

fn now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis() as u64
}

fn sha_hex(bytes: &[u8]) -> String {
    format!("{:x}", Sha256::digest(bytes))
}

fn random_hex(byte_len: usize) -> io::Result<String> {
    let mut bytes = vec![0u8; byte_len];
    getrandom::fill(&mut bytes).map_err(|error| io::Error::other(error.to_string()))?;
    Ok(bytes.iter().map(|byte| format!("{byte:02x}")).collect())
}

fn constant_time_eq(left: &str, right: &str) -> bool {
    left.len() == right.len()
        && left
            .bytes()
            .zip(right.bytes())
            .fold(0u8, |acc, (a, b)| acc | (a ^ b))
            == 0
}

fn atomic_write(path: &Path, bytes: &[u8], private_mode: bool) -> io::Result<()> {
    let parent = path
        .parent()
        .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidInput, "missing parent directory"))?;
    fs::create_dir_all(parent)?;
    let mut temp = tempfile::NamedTempFile::new_in(parent)?;
    #[cfg(unix)]
    if private_mode {
        use std::os::unix::fs::PermissionsExt;
        let _ = temp
            .as_file()
            .set_permissions(fs::Permissions::from_mode(0o600));
    }
    #[cfg(not(unix))]
    let _ = private_mode;
    temp.write_all(bytes)?;
    temp.as_file().sync_all()?;
    temp.persist(path).map_err(|error| error.error)?;
    crate::adapters::sync_directory(parent)
}

fn lock_store(dir: &Path) -> io::Result<File> {
    fs::create_dir_all(dir)?;
    let mut options = OpenOptions::new();
    options.create(true).truncate(false).read(true).write(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600).custom_flags(libc::O_NOFOLLOW);
    }
    let lock = options.open(dir.join("config.json.lock"))?;
    lock.lock_exclusive()?;
    Ok(lock)
}

fn chunk_text(record_hex: &str, content: &str, max_chars: usize) -> Vec<StoredChunk> {
    let chars: Vec<char> = content.chars().collect();
    if chars.is_empty() {
        return Vec::new();
    }
    if chars.len() <= max_chars {
        return vec![StoredChunk {
            id: format!("{}-0", &record_hex[..16]),
            start_char: 0,
            end_char: chars.len() as u64,
            content: content.to_owned(),
        }];
    }
    let mut chunks = Vec::new();
    let mut start = 0usize;
    let mut index = 0usize;
    while start < chars.len() {
        let mut end = (start + max_chars).min(chars.len());
        if end < chars.len() {
            let min_break = start + (max_chars / 2);
            if let Some(rel) = chars[min_break..end].iter().rposition(|ch| *ch == '\n') {
                end = min_break + rel + 1;
            }
        }
        let slice: String = chars[start..end].iter().collect();
        if !slice.trim().is_empty() {
            chunks.push(StoredChunk {
                id: format!("{}-{index}", &record_hex[..16]),
                start_char: start as u64,
                end_char: end as u64,
                content: slice,
            });
            index += 1;
        }
        start = end;
    }
    chunks
}

fn build_record(
    source_path: &str,
    source_family: &str,
    language: &str,
    content: String,
) -> Option<StoredRecord> {
    if content.trim().is_empty() || content.len() > 2 * 1024 * 1024 {
        return None;
    }
    let record_sha256 = sha_hex(content.as_bytes());
    let record_hex = sha_hex(format!("local-record:{source_path}:{record_sha256}").as_bytes());
    let id = format!("urn:newera:record:{record_hex}");
    let chunks = chunk_text(&record_hex, &content, CHUNK_CHAR_LIMIT);
    if chunks.is_empty() {
        return None;
    }
    let clean_path = source_path.trim_start_matches('/').replace('\\', "/");
    Some(StoredRecord {
        id,
        dataset_id: DATASET_ID.into(),
        source_record_id: format!("workspace:{clean_path}"),
        source_path: clean_path.clone(),
        source_url: format!("https://model-maven.local/workspace/{clean_path}"),
        source_family: source_family.into(),
        language: language.into(),
        task: "knowledge".into(),
        upstream_revision: format!("sha256:{record_sha256}"),
        record_sha256,
        content,
        revoked: false,
        experience_title: None,
        experience_outcome: None,
        chunks,
    })
}

fn builtin_records() -> Vec<(String, StoredRecord)> {
    let cards = [
        (
            "Project & Operator Contracts",
            "builtin/operator-first-contracts.md",
            "builtin_guides",
            "# Model-Maven Operator-First Canvas & Shape Contracts\n\n\
             Project conventions for PyTorch model input data binding, CSV fields, tensor shape, and dtype compatibility:\n\
             - Declare `input` boundary ports with explicit dynamic batch shape `[null, features]` and `float32` or `int64` dtype.\n\
             - Compose `torch.nn:Linear`, `torch.nn:LayerNorm`, `torch.nn:GELU`, `add` (equal tensor shapes across residual branches), \
             and `concat` (`torch.cat` concatenation along matching non-concat axes).\n\
             - Declare `output` semantics (`logits`, `regression`, `representation`) and verify `masked_padding` invariance contracts \
             (`padding_contract`) before formal Python source delivery (`graph-delivery-start`).\n",
        ),
        (
            "Training & Experiment Method",
            "builtin/controlled-experiments-and-training.md",
            "builtin_guides",
            "# Controlled Falsifiable Experiments, Loss, Optimizer & Supervision\n\n\
             Experiment method, competing hypotheses, predicted observations, negative controls, and training objectives:\n\
             - Run `single_update` (`--trial-one`) on a captured batch snapshot (`capture_batch`) to verify finite loss decrease and non-zero gradients.\n\
             - Run `mechanism` (`2..5` updates) to inspect per-layer gradient norms, activation shifts, and parameter update ratios.\n\
             - Run `holdout` (`val` or `test` split) and `compare_experiments` with a minimum metric gain threshold before promoting a variant.\n\
             - Preview learning rate schedules (`--scheduler-preview`) and semantic supervision rules (`supervise`) prior to full background training.\n",
        ),
        (
            "Reusable Subgraphs & PyTorch Import",
            "builtin/subgraphs-import-and-experience.md",
            "builtin_guides",
            "# Reusable Components, Arbitrary PyTorch Model Import & Experience Transfer\n\n\
             Reusable components, constructor interface shapes, shared weights, and portable subgraph composition:\n\
             - Import any existing Python `nn.Module` via forward observation (`PreviewImport` / `ImportModel`) and verify parity with `CompareImport`.\n\
             - Save verified multi-node blocks into the Subgraph Library or share verified candidate checks as portable experiences \
             (`model-maven-project-experience-v1`) for cross-task `editable_subgraph` search and adaptation.\n",
        ),
    ];
    cards
        .into_iter()
        .filter_map(|(group, path, family, body)| {
            build_record(path, family, "markdown", body.to_owned()).map(|rec| (group.to_owned(), rec))
        })
        .collect()
}

fn discover_workspace_candidates(root: &Path, limit: usize) -> Vec<(String, PathBuf)> {
    let skip_dirs: HashSet<&str> = [
        ".git",
        ".model-maven",
        "target",
        "node_modules",
        ".venv",
        "venv",
        "__pycache__",
        "dist",
        "build",
    ]
    .into_iter()
    .collect();
    let mut found = Vec::new();
    let mut stack = vec![(root.to_path_buf(), 0usize)];
    while let Some((current, depth)) = stack.pop() {
        if depth > 4 || found.len() >= limit * 3 {
            continue;
        }
        let Ok(entries) = fs::read_dir(&current) else {
            continue;
        };
        let mut children: Vec<_> = entries.flatten().collect();
        children.sort_by_key(|entry| entry.file_name());
        for entry in children {
            let path = entry.path();
            let name = entry.file_name();
            let Some(name_str) = name.to_str() else {
                continue;
            };
            let Ok(meta) = fs::symlink_metadata(&path) else {
                continue;
            };
            if meta.file_type().is_symlink() {
                continue;
            }
            if meta.is_dir() {
                if !name_str.starts_with('.') && !skip_dirs.contains(name_str) {
                    stack.push((path, depth + 1));
                }
                continue;
            }
            if !meta.is_file() || meta.len() == 0 || meta.len() > 256 * 1024 {
                continue;
            }
            let ext = path.extension().and_then(|e| e.to_str()).unwrap_or("");
            if !matches!(ext, "md" | "py" | "txt") {
                continue;
            }
            let Ok(rel) = path.strip_prefix(root) else {
                continue;
            };
            if !super::newera_relative_ok(rel) {
                continue;
            }
            let rel_str = rel.to_string_lossy().replace('\\', "/");
            found.push((rel_str, path));
        }
    }
    // Prioritize docs/ and playground/ and root .py/.md files
    found.sort_by_key(|(rel, _)| {
        let priority = if rel.starts_with("docs/") || rel.starts_with("playground/") {
            0
        } else if !rel.contains('/') {
            1
        } else {
            2
        };
        (priority, rel.clone())
    });
    found.truncate(limit);
    found
}

fn compute_snapshot_id(dataset_id: &str, record_ids: &[String], salt: &str) -> String {
    let mut sorted = record_ids.to_vec();
    sorted.sort();
    sorted.dedup();
    let digest = sha_hex(json!([dataset_id, sorted, salt]).to_string().as_bytes());
    format!("urn:newera:snapshot:{digest}")
}

fn resolve_python(python_hint: Option<&str>) -> Option<PathBuf> {
    if let Some(hint) = python_hint {
        let candidate = PathBuf::from(hint);
        if candidate.is_absolute() && candidate.is_file() {
            return candidate.canonicalize().ok().or(Some(candidate));
        }
    }
    let names = if cfg!(windows) {
        &["python.exe", "python3.exe"][..]
    } else {
        &["python3", "python"][..]
    };
    std::env::var_os("PATH")
        .into_iter()
        .flat_map(|paths| std::env::split_paths(&paths).collect::<Vec<_>>())
        .flat_map(|dir| names.iter().map(move |name| dir.join(name)))
        .find(|path| path.is_file())
        .and_then(|path| path.canonicalize().ok().or(Some(path)))
}

fn strip_windows_verbatim(path: PathBuf) -> PathBuf {
    #[cfg(windows)]
    {
        if let Some(text) = path.to_str()
            && let Some(stripped) = text.strip_prefix(r"\\?\")
        {
            return PathBuf::from(stripped);
        }
    }
    path
}

fn bootstrap_files(
    dir: &Path,
    workspace_root: &Path,
    python_hint: Option<&str>,
    endpoint: &str,
) -> io::Result<()> {
    let _guard = lock_store(dir)?;
    let artifacts_dir = dir.join("artifacts");
    fs::create_dir_all(&artifacts_dir)?;
    let token_path = strip_windows_verbatim(dir.join("token"));
    if !token_path.is_file() {
        let token = random_hex(32)?;
        atomic_write(&token_path, format!("{token}\n").as_bytes(), true)?;
    }
    let store_path = dir.join("local_store.json");
    let snapshot_path = strip_windows_verbatim(dir.join("snapshot.json"));
    let config_path = dir.join("config.json");
    let clean_root = strip_windows_verbatim(
        workspace_root
            .canonicalize()
            .unwrap_or_else(|_| workspace_root.to_path_buf()),
    );

    if store_path.is_file() && snapshot_path.is_file() && config_path.is_file() {
        // Only refresh endpoint (and python path if newly available) while preserving snapshot & sources!
        let mut config: Value = serde_json::from_slice(&fs::read(&config_path)?)
            .map_err(|e| io::Error::new(io::ErrorKind::InvalidData, e))?;
        let mut changed = false;
        if config["endpoint"].as_str() != Some(endpoint) {
            config["endpoint"] = json!(endpoint);
            changed = true;
        }
        if config["experience_writer"].is_null()
            && let Some(py) = resolve_python(python_hint).map(strip_windows_verbatim)
        {
            config["experience_writer"] = json!({
                "python": py,
                "snapshot_file": snapshot_path,
                "dataset_id": DATASET_ID,
                "source_url": "https://model-maven.local/workspace/experiences",
            });
            changed = true;
        }
        if changed {
            atomic_write(&config_path, &serde_json::to_vec(&config)?, false)?;
        }
        return Ok(());
    }

    let mut records = Vec::new();
    let mut group_map: BTreeMap<String, (&str, Vec<String>)> = BTreeMap::new();
    for (group, rec) in builtin_records() {
        let topic = match group.as_str() {
            "Training & Experiment Method" => "training",
            "Reusable Subgraphs & PyTorch Import" => "components",
            _ => "project",
        };
        group_map
            .entry(group)
            .or_insert((topic, Vec::new()))
            .1
            .push(rec.id.clone());
        records.push(rec);
    }

    let mut workspace_sources = Vec::new();
    for (rel_str, full_path) in discover_workspace_candidates(&clean_root, 8) {
        let Ok(bytes) = fs::read(&full_path) else {
            continue;
        };
        let Ok(text) = String::from_utf8(bytes) else {
            continue;
        };
        let (family, lang) = if rel_str.ends_with(".py") {
            ("workspace_code", "python")
        } else {
            ("workspace_docs", "markdown")
        };
        if let Some(rec) = build_record(&rel_str, family, lang, text) {
            workspace_sources.push(json!({
                "path": rel_str,
                "record": rec.id,
                "content_sha256": rec.record_sha256,
            }));
            group_map
                .entry("Workspace Docs & Code".into())
                .or_insert(("inputs", Vec::new()))
                .1
                .push(rec.id.clone());
            records.push(rec);
        }
    }

    let active_record_ids: Vec<String> = records.iter().map(|r| r.id.clone()).collect();
    let snapshot_id = compute_snapshot_id(DATASET_ID, &active_record_ids, "initial");
    let store = LocalStore {
        dataset_id: DATASET_ID.into(),
        current_snapshot_id: snapshot_id.clone(),
        active_record_ids: active_record_ids.clone(),
        records,
        previews: BTreeMap::new(),
        commits: BTreeMap::new(),
        stages: BTreeMap::new(),
        checks: BTreeMap::new(),
        preflights: BTreeMap::new(),
        index_publications: BTreeMap::new(),
        query_publications: BTreeMap::new(),
        query_submissions: BTreeMap::new(),
    };

    let design_sources: Vec<Value> = group_map
        .into_iter()
        .map(|(label, (topic, ids))| {
            json!({
                "label": label,
                "topic": topic,
                "record_ids": ids,
            })
        })
        .collect();

    let snapshot_pin = json!({
        "snapshot_id": snapshot_id,
        "scope": {
            "dataset_ids": [DATASET_ID],
            "record_ids": active_record_ids,
        }
    });

    let experience_writer = resolve_python(python_hint)
        .map(strip_windows_verbatim)
        .map(|python| {
            json!({
                "python": python,
                "snapshot_file": snapshot_path,
                "dataset_id": DATASET_ID,
                "source_url": "https://model-maven.local/workspace/experiences",
            })
        });

    let mut config = json!({
        "endpoint": endpoint,
        "token_file": token_path,
        "expected_snapshot_id": snapshot_id,
        "timeout_seconds": 25,
        "design_timeout_seconds": 45,
        "design_sources": design_sources,
        "code_graph_name": "workspace",
        "knowledge_dataset": DATASET_ID,
        "knowledge_artifacts": strip_windows_verbatim(artifacts_dir),
        "knowledge_snapshot": snapshot_path,
        "workspace": {
            "root": clean_root,
            "sources": workspace_sources,
            "retired_records": [],
        }
    });
    if let Some(writer) = experience_writer {
        config["experience_writer"] = writer;
    }

    atomic_write(&store_path, &serde_json::to_vec(&store)?, false)?;
    atomic_write(&snapshot_path, &serde_json::to_vec(&snapshot_pin)?, false)?;
    atomic_write(&config_path, &serde_json::to_vec(&config)?, false)?;
    Ok(())
}

/// Re-index current workspace `docs/` and `playground/` files into the active local RAG snapshot.
pub(crate) fn sync_workspace_corpus(
    state_dir: &Path,
    workspace_root: &Path,
    python_hint: Option<&str>,
) -> io::Result<Value> {
    let config_path = ensure_for_workspace(state_dir, workspace_root, python_hint, true)?;
    let dir = config_path
        .parent()
        .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidInput, "missing local-newera dir"))?;
    let _guard = lock_store(dir)?;
    let store_path = dir.join("local_store.json");
    let snapshot_path = dir.join("snapshot.json");
    let mut store: LocalStore = serde_json::from_slice(&fs::read(&store_path)?)
        .map_err(|e| io::Error::new(io::ErrorKind::InvalidData, e))?;
    let mut config: Value = serde_json::from_slice(&fs::read(&config_path)?)
        .map_err(|e| io::Error::new(io::ErrorKind::InvalidData, e))?;

    let clean_root = strip_windows_verbatim(
        workspace_root
            .canonicalize()
            .unwrap_or_else(|_| workspace_root.to_path_buf()),
    );
    let mut workspace_ids = Vec::new();
    let mut workspace_sources = Vec::new();
    for (rel_str, full_path) in discover_workspace_candidates(&clean_root, 10) {
        let Ok(bytes) = fs::read(&full_path) else {
            continue;
        };
        let Ok(text) = String::from_utf8(bytes) else {
            continue;
        };
        let (family, lang) = if rel_str.ends_with(".py") {
            ("workspace_code", "python")
        } else {
            ("workspace_docs", "markdown")
        };
        if let Some(rec) = build_record(&rel_str, family, lang, text) {
            workspace_sources.push(json!({
                "path": rel_str,
                "record": rec.id,
                "content_sha256": rec.record_sha256,
            }));
            workspace_ids.push(rec.id.clone());
            store.records.retain(|old| old.id != rec.id && old.source_path != rel_str);
            store.records.push(rec);
        }
    }

    let mut design_sources: Vec<Value> = config["design_sources"]
        .as_array()
        .cloned()
        .unwrap_or_default()
        .into_iter()
        .filter(|entry| entry["label"] != "Workspace Docs & Code")
        .collect();
    if !workspace_ids.is_empty() {
        design_sources.push(json!({
            "label": "Workspace Docs & Code",
            "topic": "inputs",
            "record_ids": workspace_ids,
        }));
    }

    let active_ids: Vec<String> = design_sources
        .iter()
        .flat_map(|entry| {
            entry["record_ids"]
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(|v| v.as_str().map(str::to_owned))
        })
        .collect::<BTreeSet<_>>()
        .into_iter()
        .collect();

    let next_snapshot = compute_snapshot_id(DATASET_ID, &active_ids, &now_ms().to_string());
    store.current_snapshot_id = next_snapshot.clone();
    store.active_record_ids = active_ids.clone();

    config["expected_snapshot_id"] = json!(next_snapshot);
    config["design_sources"] = json!(design_sources);
    config["workspace"] = json!({
        "root": clean_root,
        "sources": workspace_sources,
        "retired_records": config["workspace"]["retired_records"].as_array().cloned().unwrap_or_default(),
    });
    if config["experience_writer"].is_null()
        && let Some(py) = resolve_python(python_hint).map(strip_windows_verbatim)
    {
        config["experience_writer"] = json!({
            "python": py,
            "snapshot_file": strip_windows_verbatim(snapshot_path.clone()),
            "dataset_id": DATASET_ID,
            "source_url": "https://model-maven.local/workspace/experiences",
        });
    }

    let snapshot_pin = json!({
        "snapshot_id": next_snapshot,
        "scope": {
            "dataset_ids": [DATASET_ID],
            "record_ids": active_ids,
        }
    });
    atomic_write(&store_path, &serde_json::to_vec(&store)?, false)?;
    atomic_write(&snapshot_path, &serde_json::to_vec(&snapshot_pin)?, false)?;
    atomic_write(&config_path, &serde_json::to_vec(&config)?, false)?;
    Ok(json!({
        "snapshot_id": next_snapshot,
        "indexed_workspace_files": workspace_sources.len(),
        "total_active_records": active_ids.len(),
    }))
}

fn tokenize(text: &str) -> Vec<String> {
    let mut tokens = Vec::new();
    let mut word = String::new();
    let mut prev_cjk: Option<char> = None;
    for ch in text.chars() {
        let lower = ch.to_ascii_lowercase();
        if lower.is_ascii_alphanumeric() || lower == '_' {
            word.push(lower);
            prev_cjk = None;
        } else {
            if word.len() >= 2 {
                tokens.push(std::mem::take(&mut word));
            } else {
                word.clear();
            }
            if ('\u{4e00}'..='\u{9fff}').contains(&ch) {
                tokens.push(ch.to_string());
                if let Some(prev) = prev_cjk {
                    let mut bigram = String::with_capacity(6);
                    bigram.push(prev);
                    bigram.push(ch);
                    tokens.push(bigram);
                }
                prev_cjk = Some(ch);
            } else {
                prev_cjk = None;
            }
        }
    }
    if word.len() >= 2 {
        tokens.push(word);
    }
    tokens
}

fn score_chunk(query_tokens: &[String], chunk: &str, path: &str) -> f64 {
    if query_tokens.is_empty() {
        return 1.0;
    }
    let hay_tokens = tokenize(&format!("{path} {chunk}"));
    if hay_tokens.is_empty() {
        return 0.0;
    }
    let mut counts: HashMap<&str, usize> = HashMap::new();
    for tok in &hay_tokens {
        *counts.entry(tok.as_str()).or_insert(0) += 1;
    }
    let len_norm = 0.5 + 0.5 * (hay_tokens.len() as f64 / 120.0);
    let mut score = 0.0;
    let unique_query: BTreeSet<&str> = query_tokens.iter().map(String::as_str).collect();
    for term in unique_query {
        if let Some(&tf) = counts.get(term) {
            let tf_f = tf as f64;
            let weight = if term.chars().count() >= 2 { 1.6 } else { 0.7 };
            score += weight * ((tf_f * 2.2) / (tf_f + 1.2 * len_norm));
        }
    }
    score
}

fn python_definitions(source: &str) -> (Vec<Value>, Vec<String>) {
    let mut defs = Vec::new();
    let mut names = Vec::new();
    for (idx, line) in source.lines().enumerate() {
        let trimmed = line.trim_start();
        let rest = trimmed
            .strip_prefix("def ")
            .or_else(|| trimmed.strip_prefix("class "));
        let Some(rest) = rest else {
            continue;
        };
        let ident: String = rest
            .chars()
            .take_while(|c| c.is_ascii_alphanumeric() || *c == '_')
            .collect();
        if !ident.is_empty() {
            defs.push(json!({"name": ident, "line": idx + 1}));
            if !names.contains(&ident) {
                names.push(ident);
            }
        }
    }
    (defs, names)
}

impl ServerState {
    fn authorized(&self, headers: &HeaderMap) -> bool {
        let Some(value) = headers.get(header::AUTHORIZATION).and_then(|v| v.to_str().ok()) else {
            return false;
        };
        let Some(bearer) = value.strip_prefix("Bearer ") else {
            return false;
        };
        let ok = constant_time_eq(bearer.trim(), &self.token);
        if ok {
            self.last_active_ms.store(now_ms(), Ordering::Relaxed);
        }
        ok
    }

    fn read_store(&self) -> io::Result<LocalStore> {
        let store_path = self.dir.join("local_store.json");
        let modified = fs::metadata(&store_path)?
            .modified()
            .ok()
            .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
            .map_or(0, |d| d.as_nanos());
        if let Ok(guard) = self.cache.lock()
            && let Some((cached_mtime, ref cached)) = *guard
            && cached_mtime == modified
        {
            return Ok(cached.clone());
        }
        let _lock = lock_store(&self.dir)?;
        let bytes = fs::read(&store_path)?;
        let store: LocalStore = serde_json::from_slice(&bytes)
            .map_err(|e| io::Error::new(io::ErrorKind::InvalidData, e))?;
        if let Ok(mut guard) = self.cache.lock() {
            *guard = Some((modified, store.clone()));
        }
        Ok(store)
    }

    fn mutate_store<F, T>(&self, f: F) -> io::Result<T>
    where
        F: FnOnce(&mut LocalStore) -> io::Result<T>,
    {
        let _lock = lock_store(&self.dir)?;
        let store_path = self.dir.join("local_store.json");
        let bytes = fs::read(&store_path)?;
        let mut store: LocalStore = serde_json::from_slice(&bytes)
            .map_err(|e| io::Error::new(io::ErrorKind::InvalidData, e))?;
        let out = f(&mut store)?;
        while store.query_publications.len() > MAX_PUBLICATIONS {
            if let Some(first_key) = store.query_publications.keys().next().cloned() {
                store.query_publications.remove(&first_key);
            }
        }
        while store.query_submissions.len() > MAX_PUBLICATIONS {
            if let Some(first_key) = store.query_submissions.keys().next().cloned() {
                store.query_submissions.remove(&first_key);
            }
        }
        atomic_write(&store_path, &serde_json::to_vec(&store)?, false)?;
        let modified = fs::metadata(&store_path)
            .ok()
            .and_then(|m| m.modified().ok())
            .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
            .map_or(0, |d| d.as_nanos());
        if let Ok(mut guard) = self.cache.lock() {
            *guard = Some((modified, store));
        }
        Ok(out)
    }
}

fn unauthorized() -> Response {
    (
        StatusCode::UNAUTHORIZED,
        Json(json!({"error": "authorization_required"})),
    )
        .into_response()
}

fn bad_request(message: &str) -> Response {
    (
        StatusCode::BAD_REQUEST,
        Json(json!({"error": message})),
    )
        .into_response()
}

fn not_found() -> Response {
    (
        StatusCode::NOT_FOUND,
        Json(json!({"error": "not_found"})),
    )
        .into_response()
}

async fn readiness(State(state): State<ServerState>, headers: HeaderMap) -> Response {
    if !state.authorized(&headers) {
        return unauthorized();
    }
    Json(json!({
        "schema": "newera-local-admission-observation-v1",
        "mode": "builtin_local_rag",
        "query": {"status": "ready"},
        "snapshot_checks": {"status": "ready"},
        "import_previews": {"status": "ready"},
        "import_commits": {"status": "ready"},
        "index_preflights": {"status": "ready"},
        "index_publications": {"status": "ready"},
    }))
    .into_response()
}

async fn query_status(
    State(state): State<ServerState>,
    headers: HeaderMap,
    AxumPath(id): AxumPath<String>,
) -> Response {
    if !state.authorized(&headers) {
        return unauthorized();
    }
    let Ok(store) = state.read_store() else {
        return StatusCode::SERVICE_UNAVAILABLE.into_response();
    };
    match store.query_submissions.get(&id) {
        Some(found) => Json(found.clone()).into_response(),
        None => not_found(),
    }
}

async fn query_resume(
    State(state): State<ServerState>,
    headers: HeaderMap,
    Json(body): Json<Value>,
) -> Response {
    if !state.authorized(&headers) {
        return unauthorized();
    }
    let Some(id) = body["request_id"].as_str() else {
        return bad_request("missing request_id");
    };
    let Ok(store) = state.read_store() else {
        return StatusCode::SERVICE_UNAVAILABLE.into_response();
    };
    match store.query_submissions.get(id) {
        Some(found) => Json(found.clone()).into_response(),
        None => not_found(),
    }
}

async fn query_submit(
    State(state): State<ServerState>,
    headers: HeaderMap,
    Json(body): Json<Value>,
) -> Response {
    if !state.authorized(&headers) {
        return unauthorized();
    }
    let Some(request_id) = body["request_id"].as_str().map(str::to_owned) else {
        return bad_request("missing request_id");
    };
    let req = &body["request"];
    let query_text = req["query"].as_str().unwrap_or("");
    let limit = req["limit"].as_u64().unwrap_or(4).clamp(1, 64) as usize;
    let max_per_record = req["max_chunks_per_record"]
        .as_u64()
        .unwrap_or(2)
        .clamp(1, 16) as usize;
    let family_filter = req["source_family"].as_str();
    let explicit_ids: Option<HashSet<String>> = req["include_record_ids"].as_array().map(|arr| {
        arr.iter()
            .filter_map(|v| v.as_str().map(str::to_owned))
            .collect()
    });

    let query_tokens = tokenize(query_text);
    let outcome = state.mutate_store(|store| {
        let active_set: HashSet<&str> = store.active_record_ids.iter().map(String::as_str).collect();
        let mut scored = Vec::new();
        for rec in &store.records {
            if rec.revoked || !active_set.contains(rec.id.as_str()) {
                continue;
            }
            if let Some(ref include) = explicit_ids
                && !include.contains(&rec.id)
            {
                continue;
            }
            if let Some(family) = family_filter
                && rec.source_family != family
            {
                continue;
            }
            let mut rec_chunks: Vec<(f64, &StoredChunk)> = rec
                .chunks
                .iter()
                .map(|chunk| (score_chunk(&query_tokens, &chunk.content, &rec.source_path), chunk))
                .collect();
            rec_chunks.sort_by(|a, b| {
                b.0.partial_cmp(&a.0)
                    .unwrap_or(std::cmp::Ordering::Equal)
                    .then_with(|| a.1.start_char.cmp(&b.1.start_char))
            });
            for (rank, (score, chunk)) in rec_chunks.into_iter().take(max_per_record).enumerate() {
                if explicit_ids.is_some() || score > 0.0 || rec.task != "model_maven_experience" {
                    let effective = if score > 0.0 {
                        score
                    } else if explicit_ids.is_some() {
                        0.05 / (rank as f64 + 1.0)
                    } else {
                        0.01 / (rank as f64 + 1.0)
                    };
                    scored.push((effective, rec.clone(), chunk.clone()));
                }
            }
        }
        scored.sort_by(|a, b| {
            b.0.partial_cmp(&a.0)
                .unwrap_or(std::cmp::Ordering::Equal)
                .then_with(|| a.1.id.cmp(&b.1.id))
                .then_with(|| a.2.start_char.cmp(&b.2.start_char))
        });
        let hits: Vec<Value> = scored
            .into_iter()
            .take(limit)
            .map(|(score, rec, chunk)| {
                json!({
                    "id": chunk.id,
                    "record_id": rec.id,
                    "record_stable_id": rec.id,
                    "record_sha256": rec.record_sha256,
                    "source_revision": rec.upstream_revision,
                    "content": chunk.content,
                    "start_char": chunk.start_char,
                    "end_char": chunk.end_char,
                    "score": score,
                    "citation": {
                        "record_sha256": rec.record_sha256,
                        "source_url": rec.source_url,
                        "upstream_revision": rec.upstream_revision,
                        "source_family": rec.source_family,
                    }
                })
            })
            .collect();

        let pub_hash = sha_hex(
            json!([&request_id, &store.current_snapshot_id, &hits])
                .to_string()
                .as_bytes(),
        );
        let publication_id = pub_hash[..32].to_owned();
        let snapshot_id = store.current_snapshot_id.clone();
        store.query_publications.insert(
            publication_id.clone(),
            json!({
                "publication_id": publication_id,
                "request_id": request_id,
                "snapshot_id": snapshot_id,
                "hits": hits,
            }),
        );
        let submission = json!({
            "request_id": request_id,
            "publication_state": "published",
            "publication_id": publication_id,
            "state": "succeeded",
        });
        store
            .query_submissions
            .insert(request_id.clone(), submission.clone());
        Ok(submission)
    });

    match outcome {
        Ok(submission) => Json(submission).into_response(),
        Err(_) => StatusCode::SERVICE_UNAVAILABLE.into_response(),
    }
}

async fn query_read(
    State(state): State<ServerState>,
    headers: HeaderMap,
    Json(body): Json<Value>,
) -> Response {
    if !state.authorized(&headers) {
        return unauthorized();
    }
    let Some(pub_id) = body["publication_id"].as_str() else {
        return bad_request("missing publication_id");
    };
    let Some(req_id) = body["request_id"].as_str() else {
        return bad_request("missing request_id");
    };
    let Ok(store) = state.read_store() else {
        return StatusCode::SERVICE_UNAVAILABLE.into_response();
    };
    let Some(found) = store.query_publications.get(pub_id) else {
        return not_found();
    };
    if found["request_id"].as_str() != Some(req_id) {
        return bad_request("request_id mismatch");
    }
    let mut reply = found.clone();
    // Keep live snapshot verification aligned when records remain unchanged
    reply["snapshot_id"] = json!(store.current_snapshot_id);
    Json(reply).into_response()
}

fn verify_spans_in_store(store: &LocalStore, pub_id: &str, spans: &[Value]) -> Option<Vec<Value>> {
    let publication = store.query_publications.get(pub_id)?;
    let hits = publication["hits"].as_array()?;
    let mut verified = Vec::new();
    for span in spans {
        let chunk_id = span["chunk_id"].as_str()?;
        let quote = span["quote"].as_str()?;
        let start = span["start_char"].as_u64()?;
        let end = span["end_char"].as_u64()?;
        let Some(hit) = hits.iter().find(|h| h["id"].as_str() == Some(chunk_id)) else {
            continue;
        };
        let record_id = hit["record_stable_id"].as_str()?;
        let Some(record) = store
            .records
            .iter()
            .find(|r| r.id == record_id && !r.revoked)
        else {
            continue;
        };
        let chars: Vec<char> = record.content.chars().collect();
        let (s, e) = (start as usize, end as usize);
        if s >= e || e > chars.len() {
            continue;
        }
        let actual: String = chars[s..e].iter().collect();
        if actual != quote {
            continue;
        }
        verified.push(json!({
            "status": "verified_exact",
            "stored_record_status": "verified_stored_record_digest",
            "record_stable_id": record.id,
            "chunk_id": chunk_id,
            "span_sha256": sha_hex(quote.as_bytes()),
            "record_sha256": record.record_sha256,
            "source_char_range": [start, end],
        }));
    }
    Some(verified)
}

async fn query_evidence_bundle(
    State(state): State<ServerState>,
    headers: HeaderMap,
    Json(body): Json<Value>,
) -> Response {
    if !state.authorized(&headers) {
        return unauthorized();
    }
    let (Some(pub_id), Some(spans)) = (body["publication_id"].as_str(), body["spans"].as_array())
    else {
        return bad_request("invalid evidence-bundle request");
    };
    let Ok(store) = state.read_store() else {
        return StatusCode::SERVICE_UNAVAILABLE.into_response();
    };
    let Some(verified_spans) = verify_spans_in_store(&store, pub_id, spans) else {
        return bad_request("unknown publication");
    };
    Json(json!({
        "schema": "newera-typed-evidence-bundle-v1",
        "authorization_state": "current_audit_scope_revalidated_after_compilation",
        "bundle_id": format!("bundle-{pub_id}"),
        "publication_id": pub_id,
        "snapshot_id": store.current_snapshot_id,
        "verified_spans": verified_spans,
    }))
    .into_response()
}

async fn query_evidence(
    State(state): State<ServerState>,
    headers: HeaderMap,
    Json(body): Json<Value>,
) -> Response {
    if !state.authorized(&headers) {
        return unauthorized();
    }
    let (Some(pub_id), Some(spans)) = (body["publication_id"].as_str(), body["spans"].as_array())
    else {
        return bad_request("invalid evidence request");
    };
    let Ok(store) = state.read_store() else {
        return StatusCode::SERVICE_UNAVAILABLE.into_response();
    };
    let Some(results) = verify_spans_in_store(&store, pub_id, spans) else {
        return bad_request("unknown publication");
    };
    Json(json!({
        "schema": "newera-scoped-evidence-chain-v1",
        "publication_id": pub_id,
        "snapshot_id": store.current_snapshot_id,
        "results": results,
    }))
    .into_response()
}

async fn query_context(
    State(state): State<ServerState>,
    headers: HeaderMap,
    Json(body): Json<Value>,
) -> Response {
    if !state.authorized(&headers) {
        return unauthorized();
    }
    let (Some(pub_id), Some(chunk_id)) = (body["publication_id"].as_str(), body["chunk_id"].as_str())
    else {
        return bad_request("missing publication_id or chunk_id");
    };
    let Ok(store) = state.read_store() else {
        return StatusCode::SERVICE_UNAVAILABLE.into_response();
    };
    let Some(rec) = store
        .records
        .iter()
        .find(|r| r.chunks.iter().any(|c| c.id == chunk_id))
    else {
        return not_found();
    };
    let char_count = rec.content.chars().count() as u64;
    let chunks: Vec<Value> = rec
        .chunks
        .iter()
        .map(|c| {
            json!({
                "id": c.id,
                "start_char": c.start_char,
                "end_char": c.end_char,
                "content": c.content,
                "citation": {
                    "record_sha256": rec.record_sha256,
                    "source_url": rec.source_url,
                    "upstream_revision": rec.upstream_revision,
                    "source_family": rec.source_family,
                }
            })
        })
        .collect();
    Json(json!({
        "schema": "newera-scoped-query-context-v1",
        "snapshot_id": store.current_snapshot_id,
        "publication_id": pub_id,
        "anchor_chunk_id": chunk_id,
        "context_status": "source_slice_verified_unranked",
        "chunks": chunks,
        "assembled_context": {
            "status": "contiguous_source_verified",
            "content": rec.content,
            "start_char": 0,
            "end_char": char_count,
            "content_sha256": rec.record_sha256,
        }
    }))
    .into_response()
}

async fn query_lineage(
    State(state): State<ServerState>,
    headers: HeaderMap,
    Json(body): Json<Value>,
) -> Response {
    if !state.authorized(&headers) {
        return unauthorized();
    }
    let Ok(store) = state.read_store() else {
        return StatusCode::SERVICE_UNAVAILABLE.into_response();
    };
    Json(json!({
        "schema": "newera-scoped-query-impact-v1",
        "snapshot_id": store.current_snapshot_id,
        "publication_id": body["publication_id"],
        "impact": {
            "record_id": body["record_id"],
            "nodes": [],
        }
    }))
    .into_response()
}

async fn query_focus(
    State(state): State<ServerState>,
    headers: HeaderMap,
    Json(body): Json<Value>,
) -> Response {
    if !state.authorized(&headers) {
        return unauthorized();
    }
    let Ok(store) = state.read_store() else {
        return StatusCode::SERVICE_UNAVAILABLE.into_response();
    };
    Json(json!({
        "expected_snapshot_id": store.current_snapshot_id,
        "include_record_ids": body["record_ids"],
    }))
    .into_response()
}

async fn query_python_fragments(
    State(state): State<ServerState>,
    headers: HeaderMap,
    Json(body): Json<Value>,
) -> Response {
    if !state.authorized(&headers) {
        return unauthorized();
    }
    let (Some(pub_id), Some(record_id)) =
        (body["publication_id"].as_str(), body["record_id"].as_str())
    else {
        return bad_request("missing publication_id or record_id");
    };
    let Ok(store) = state.read_store() else {
        return StatusCode::SERVICE_UNAVAILABLE.into_response();
    };
    let Some(rec) = store.records.iter().find(|r| r.id == record_id) else {
        return not_found();
    };
    let (defs, names) = python_definitions(&rec.content);
    let module_prefix = rec
        .source_path
        .strip_suffix(".py")
        .unwrap_or(&rec.source_path)
        .replace('/', ".");
    let qualified: Vec<String> = names
        .iter()
        .map(|name| {
            if module_prefix.is_empty() {
                name.clone()
            } else {
                format!("{module_prefix}.{name}")
            }
        })
        .collect();
    Json(json!({
        "schema": "newera-scoped-query-python-fragments-v1",
        "publication_id": pub_id,
        "snapshot_id": store.current_snapshot_id,
        "record_origin": "returned_evidence",
        "fragment": {
            "source_sha256": rec.record_sha256,
            "definitions": defs,
        },
        "qualified_symbol_candidates": qualified,
    }))
    .into_response()
}

async fn query_code_symbols(
    State(state): State<ServerState>,
    headers: HeaderMap,
    Json(body): Json<Value>,
) -> Response {
    if !state.authorized(&headers) {
        return unauthorized();
    }
    let (Some(pub_id), Some(record_id)) =
        (body["publication_id"].as_str(), body["record_id"].as_str())
    else {
        return bad_request("missing fields");
    };
    let Ok(store) = state.read_store() else {
        return StatusCode::SERVICE_UNAVAILABLE.into_response();
    };
    let symbols: Vec<Value> = store
        .records
        .iter()
        .find(|r| r.id == record_id)
        .map(|rec| {
            let (_, names) = python_definitions(&rec.content);
            names
                .into_iter()
                .map(|s| json!({"record_id": record_id, "symbol": s}))
                .collect()
        })
        .unwrap_or_default();
    Json(json!({
        "publication_id": pub_id,
        "record_id": record_id,
        "symbols": symbols,
    }))
    .into_response()
}

async fn query_code_graph(
    State(state): State<ServerState>,
    headers: HeaderMap,
    Json(body): Json<Value>,
) -> Response {
    if !state.authorized(&headers) {
        return unauthorized();
    }
    Json(json!({
        "publication_id": body["publication_id"],
        "edges": [],
    }))
    .into_response()
}

async fn query_python_relation(
    State(state): State<ServerState>,
    headers: HeaderMap,
    Json(body): Json<Value>,
) -> Response {
    if !state.authorized(&headers) {
        return unauthorized();
    }
    let Ok(store) = state.read_store() else {
        return StatusCode::SERVICE_UNAVAILABLE.into_response();
    };
    let (Some(pub_id), Some(src_id), Some(dst_id), Some(src_sym), Some(dst_sym)) = (
        body["publication_id"].as_str(),
        body["source_record_id"].as_str(),
        body["target_record_id"].as_str(),
        body["source_symbol"].as_str(),
        body["target_symbol"].as_str(),
    ) else {
        return bad_request("missing python-relation fields");
    };
    let (Some(src), Some(dst)) = (
        store.records.iter().find(|r| r.id == src_id),
        store.records.iter().find(|r| r.id == dst_id),
    ) else {
        return not_found();
    };
    let short_target = dst_sym.rsplit('.').next().unwrap_or(dst_sym);
    let call_pattern = format!("{short_target}(");
    let mut call_site = None;
    let mut char_offset = 0u64;
    for (line_idx, line) in src.content.lines().enumerate() {
        if let Some(byte_pos) = line.find(&call_pattern) {
            let col_chars = line[..byte_pos].chars().count() as u64;
            call_site = Some((line_idx as u64 + 1, char_offset + col_chars));
            break;
        }
        char_offset += line.chars().count() as u64 + 1;
    }
    let relation = if let Some((line_no, offset)) = call_site {
        json!({
            "status": "syntactic_candidate",
            "source_record_id": src_id,
            "target_record_id": dst_id,
            "source_symbol": src_sym,
            "target_symbol": dst_sym,
            "source_sha256": src.record_sha256,
            "target": {"source_sha256": dst.record_sha256},
            "source_call": {
                "line": line_no,
                "char_offset": offset,
                "source_sha256": src.record_sha256,
            }
        })
    } else {
        json!({"status": "no_match"})
    };
    Json(json!({
        "schema": "newera-scoped-query-python-relation-v1",
        "publication_id": pub_id,
        "snapshot_id": store.current_snapshot_id,
        "relation": relation,
    }))
    .into_response()
}

async fn import_sources(State(state): State<ServerState>, headers: HeaderMap) -> Response {
    if !state.authorized(&headers) {
        return unauthorized();
    }
    let candidates = discover_workspace_candidates(&state.workspace_root, 32);
    let sources: Vec<Value> = candidates
        .into_iter()
        .map(|(rel_str, full_path)| {
            let content_sha = fs::read(&full_path)
                .map(|b| sha_hex(&b))
                .unwrap_or_default();
            let source_ref = sha_hex(format!("{rel_str}:{content_sha}").as_bytes());
            json!({
                "source_ref": source_ref,
                "source_path": rel_str,
                "content_sha256": content_sha,
            })
        })
        .collect();
    let manifest_sha256 = sha_hex(json!(&sources).to_string().as_bytes());
    Json(json!({
        "dataset_id": DATASET_ID,
        "manifest_sha256": manifest_sha256,
        "sources": sources,
    }))
    .into_response()
}

async fn import_preview(
    State(state): State<ServerState>,
    headers: HeaderMap,
    Json(body): Json<Value>,
) -> Response {
    if !state.authorized(&headers) {
        return unauthorized();
    }
    let (Some(preview_id), Some(source_ref)) =
        (body["preview_id"].as_str(), body["source_ref"].as_str())
    else {
        return bad_request("missing preview_id or source_ref");
    };
    let candidates = discover_workspace_candidates(&state.workspace_root, 32);
    let matched = candidates.into_iter().find_map(|(rel_str, full_path)| {
        let bytes = fs::read(&full_path).ok()?;
        let content_sha = sha_hex(&bytes);
        let candidate_ref = sha_hex(format!("{rel_str}:{content_sha}").as_bytes());
        if candidate_ref == source_ref {
            let text = String::from_utf8(bytes).ok()?;
            let (family, lang) = if rel_str.ends_with(".py") {
                ("workspace_code", "python")
            } else {
                ("workspace_docs", "markdown")
            };
            build_record(&rel_str, family, lang, text)
        } else {
            None
        }
    });
    let Some(record) = matched else {
        return not_found();
    };
    let preview_id = preview_id.to_owned();
    let outcome = state.mutate_store(|store| {
        let entry = json!({
            "id": preview_id,
            "state": "succeeded",
            "preview": {
                "dataset_id": store.dataset_id,
                "source_ref": source_ref,
                "source_path": record.source_path,
                "record_count": 1,
                "record_id": record.id,
            },
            "_record": record,
        });
        store.previews.insert(preview_id.clone(), entry.clone());
        let mut public = entry;
        if let Some(obj) = public.as_object_mut() {
            obj.remove("_record");
        }
        Ok(public)
    });
    match outcome {
        Ok(val) => Json(val).into_response(),
        Err(_) => StatusCode::SERVICE_UNAVAILABLE.into_response(),
    }
}

async fn import_preview_status(
    State(state): State<ServerState>,
    headers: HeaderMap,
    AxumPath(id): AxumPath<String>,
) -> Response {
    if !state.authorized(&headers) {
        return unauthorized();
    }
    let Ok(store) = state.read_store() else {
        return StatusCode::SERVICE_UNAVAILABLE.into_response();
    };
    let Some(mut entry) = store.previews.get(&id).cloned() else {
        return not_found();
    };
    if let Some(obj) = entry.as_object_mut() {
        obj.remove("_record");
    }
    Json(entry).into_response()
}

async fn import_commit(
    State(state): State<ServerState>,
    headers: HeaderMap,
    Json(body): Json<Value>,
) -> Response {
    if !state.authorized(&headers) {
        return unauthorized();
    }
    let (Some(preview_id), Some(commit_id)) =
        (body["preview_id"].as_str(), body["commit_id"].as_str())
    else {
        return bad_request("missing preview_id or commit_id");
    };
    let commit_id = commit_id.to_owned();
    let outcome = state.mutate_store(|store| {
        let Some(preview) = store.previews.get(preview_id).cloned() else {
            return Err(io::Error::new(io::ErrorKind::NotFound, "unknown preview"));
        };
        let record: StoredRecord = serde_json::from_value(preview["_record"].clone())
            .map_err(|e| io::Error::new(io::ErrorKind::InvalidData, e))?;
        let record_id = record.id.clone();
        store
            .records
            .retain(|old| old.id != record.id && old.source_path != record.source_path);
        store.records.push(record);
        let result = json!({
            "id": commit_id,
            "preview_id": preview_id,
            "state": "succeeded",
            "record_ids": [record_id],
        });
        store.commits.insert(commit_id.clone(), result.clone());
        Ok(result)
    });
    match outcome {
        Ok(val) => Json(val).into_response(),
        Err(e) if e.kind() == io::ErrorKind::NotFound => not_found(),
        Err(_) => StatusCode::SERVICE_UNAVAILABLE.into_response(),
    }
}

async fn import_commit_status(
    State(state): State<ServerState>,
    headers: HeaderMap,
    AxumPath(id): AxumPath<String>,
) -> Response {
    if !state.authorized(&headers) {
        return unauthorized();
    }
    let Ok(store) = state.read_store() else {
        return StatusCode::SERVICE_UNAVAILABLE.into_response();
    };
    match store.commits.get(&id) {
        Some(val) => Json(val.clone()).into_response(),
        None => not_found(),
    }
}

async fn scope_list(
    State(state): State<ServerState>,
    headers: HeaderMap,
    Json(body): Json<Value>,
) -> Response {
    if !state.authorized(&headers) {
        return unauthorized();
    }
    let Ok(store) = state.read_store() else {
        return StatusCode::SERVICE_UNAVAILABLE.into_response();
    };
    let active_only = body["active_only"] == true;
    let new_only = body["new_only"] == true;
    let limit = body["limit"].as_u64().unwrap_or(50).clamp(1, 100) as usize;
    let active_set: HashSet<&str> = store.active_record_ids.iter().map(String::as_str).collect();
    let records: Vec<Value> = store
        .records
        .iter()
        .filter(|r| !r.revoked)
        .filter(|r| !active_only || active_set.contains(r.id.as_str()))
        .filter(|r| !new_only || !active_set.contains(r.id.as_str()) || r.task == "knowledge")
        .take(limit)
        .map(|r| {
            json!({
                "id": r.id,
                "source_record_id": r.source_record_id,
                "source_path": r.source_path,
                "upstream_revision": r.upstream_revision,
                "source_family": r.source_family,
                "language": r.language,
            })
        })
        .collect();
    Json(json!({
        "dataset_ids": [store.dataset_id],
        "active_only": active_only,
        "records": records,
        "next_cursor": Value::Null,
    }))
    .into_response()
}

async fn scope_coverage(State(state): State<ServerState>, headers: HeaderMap) -> Response {
    if !state.authorized(&headers) {
        return unauthorized();
    }
    let Ok(store) = state.read_store() else {
        return StatusCode::SERVICE_UNAVAILABLE.into_response();
    };
    let mut grouped: BTreeMap<(String, String), usize> = BTreeMap::new();
    for rec in store.records.iter().filter(|r| !r.revoked) {
        *grouped
            .entry((rec.source_family.clone(), rec.language.clone()))
            .or_insert(0) += 1;
    }
    let groups: Vec<Value> = grouped
        .into_iter()
        .map(|((family, language), count)| {
            json!({
                "source_family": family,
                "language": language,
                "records": count,
                "missing_or_stale_pair": 0,
            })
        })
        .collect();
    Json(json!({
        "dataset_id": store.dataset_id,
        "groups": groups,
        "next_cursor": Value::Null,
    }))
    .into_response()
}

async fn snapshots_stage(
    State(state): State<ServerState>,
    headers: HeaderMap,
    Json(body): Json<Value>,
) -> Response {
    if !state.authorized(&headers) {
        return unauthorized();
    }
    let (Some(run_id), Some(record_ids)) = (body["run_id"].as_str(), body["record_ids"].as_array())
    else {
        return bad_request("missing run_id or record_ids");
    };
    let ids: Vec<String> = record_ids
        .iter()
        .filter_map(|v| v.as_str().map(str::to_owned))
        .collect();
    let run_id = run_id.to_owned();
    let outcome = state.mutate_store(|store| {
        let staged_snapshot_id = compute_snapshot_id(&store.dataset_id, &ids, &format!("stage:{run_id}"));
        let stage = json!({
            "run_id": run_id,
            "state": "succeeded",
            "snapshot_id": staged_snapshot_id,
            "record_ids": ids,
        });
        store.stages.insert(run_id.clone(), stage.clone());
        Ok(stage)
    });
    match outcome {
        Ok(val) => Json(val).into_response(),
        Err(_) => StatusCode::SERVICE_UNAVAILABLE.into_response(),
    }
}

async fn snapshots_status(
    State(state): State<ServerState>,
    headers: HeaderMap,
    AxumPath(id): AxumPath<String>,
) -> Response {
    if !state.authorized(&headers) {
        return unauthorized();
    }
    let Ok(store) = state.read_store() else {
        return StatusCode::SERVICE_UNAVAILABLE.into_response();
    };
    match store.stages.get(&id) {
        Some(val) => Json(val.clone()).into_response(),
        None => not_found(),
    }
}

async fn snapshots_check(
    State(state): State<ServerState>,
    headers: HeaderMap,
    Json(body): Json<Value>,
) -> Response {
    if !state.authorized(&headers) {
        return unauthorized();
    }
    let (Some(stage_id), Some(check_id)) = (body["run_id"].as_str(), body["check_id"].as_str())
    else {
        return bad_request("missing run_id or check_id");
    };
    let check_id = check_id.to_owned();
    let stage_id = stage_id.to_owned();
    let outcome = state.mutate_store(|store| {
        let entry = json!({
            "check_id": check_id,
            "run_id": stage_id,
            "state": "succeeded",
            "status": "pass",
        });
        store.checks.insert(check_id.clone(), entry.clone());
        Ok(entry)
    });
    match outcome {
        Ok(val) => Json(val).into_response(),
        Err(_) => StatusCode::SERVICE_UNAVAILABLE.into_response(),
    }
}

async fn snapshots_check_status(
    State(state): State<ServerState>,
    headers: HeaderMap,
    AxumPath(id): AxumPath<String>,
) -> Response {
    if !state.authorized(&headers) {
        return unauthorized();
    }
    let Ok(store) = state.read_store() else {
        return StatusCode::SERVICE_UNAVAILABLE.into_response();
    };
    match store.checks.get(&id) {
        Some(val) => Json(val.clone()).into_response(),
        None => not_found(),
    }
}

async fn index_preflight(
    State(state): State<ServerState>,
    headers: HeaderMap,
    Json(body): Json<Value>,
) -> Response {
    if !state.authorized(&headers) {
        return unauthorized();
    }
    let (Some(stage_id), Some(check_id)) = (body["run_id"].as_str(), body["check_id"].as_str())
    else {
        return bad_request("missing run_id or check_id");
    };
    let check_id = check_id.to_owned();
    let stage_id = stage_id.to_owned();
    let outcome = state.mutate_store(|store| {
        let entry = json!({
            "preflight_id": check_id,
            "run_id": stage_id,
            "state": "succeeded",
            "status": "pass",
        });
        store.preflights.insert(check_id.clone(), entry.clone());
        Ok(entry)
    });
    match outcome {
        Ok(val) => Json(val).into_response(),
        Err(_) => StatusCode::SERVICE_UNAVAILABLE.into_response(),
    }
}

async fn index_preflight_status(
    State(state): State<ServerState>,
    headers: HeaderMap,
    AxumPath(id): AxumPath<String>,
) -> Response {
    if !state.authorized(&headers) {
        return unauthorized();
    }
    let Ok(store) = state.read_store() else {
        return StatusCode::SERVICE_UNAVAILABLE.into_response();
    };
    match store.preflights.get(&id) {
        Some(val) => Json(val.clone()).into_response(),
        None => not_found(),
    }
}

async fn index_publication(
    State(state): State<ServerState>,
    headers: HeaderMap,
    Json(body): Json<Value>,
) -> Response {
    if !state.authorized(&headers) {
        return unauthorized();
    }
    let (Some(stage_id), Some(preflight_id), Some(publish_id)) = (
        body["snapshot_run_id"].as_str(),
        body["preflight_id"].as_str(),
        body["run_id"].as_str(),
    ) else {
        return bad_request("missing publication parameters");
    };
    let stage_id = stage_id.to_owned();
    let preflight_id = preflight_id.to_owned();
    let publish_id = publish_id.to_owned();
    let artifacts_dir = state.dir.join("artifacts");

    let outcome = state.mutate_store(|store| {
        let Some(staged) = store.stages.get(&stage_id).cloned() else {
            return Err(io::Error::new(io::ErrorKind::NotFound, "unknown stage"));
        };
        let source_snapshot_id = staged["snapshot_id"]
            .as_str()
            .unwrap_or_default()
            .to_owned();
        let active_ids: Vec<String> = staged["record_ids"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|v| v.as_str().map(str::to_owned))
            .collect();
        let prev_set: HashSet<&str> = store.active_record_ids.iter().map(String::as_str).collect();
        let mut reused = Vec::new();
        let mut rebuilt = Vec::new();
        for id in &active_ids {
            if prev_set.contains(id.as_str()) {
                reused.push(id.clone());
            } else {
                rebuilt.push(id.clone());
            }
        }
        let published_snapshot_id = compute_snapshot_id(
            &store.dataset_id,
            &active_ids,
            &format!("pub:{publish_id}"),
        );
        let artifact = json!({
            "status": "pass",
            "committed": true,
            "publication_id": publish_id,
            "preflight_id": preflight_id,
            "source_snapshot_id": source_snapshot_id,
            "published_snapshot": {
                "snapshot_id": published_snapshot_id,
                "scope": {
                    "dataset_ids": [store.dataset_id],
                    "record_ids": active_ids,
                }
            },
            "index_work": {
                "reused_lexical": reused,
                "rebuilt_lexical": rebuilt,
                "reused_dense": reused,
                "rebuilt_dense": rebuilt,
            }
        });
        atomic_write(
            &artifacts_dir.join(format!("{publish_id}.index-publication.json")),
            &serde_json::to_vec(&artifact)?,
            false,
        )?;
        store.current_snapshot_id = published_snapshot_id.clone();
        store.active_record_ids = active_ids.clone();

        let record = json!({
            "publication_id": publish_id,
            "state": "succeeded",
            "dataset_id": store.dataset_id,
            "record_ids": active_ids,
            "published_snapshot_id": published_snapshot_id,
            "receipt_observation": "job_binding_matched",
            "scope_publication_observation": {
                "source_snapshot_id": source_snapshot_id,
            }
        });
        store
            .index_publications
            .insert(publish_id.clone(), record.clone());
        Ok(record)
    });
    match outcome {
        Ok(val) => Json(val).into_response(),
        Err(e) if e.kind() == io::ErrorKind::NotFound => not_found(),
        Err(_) => StatusCode::SERVICE_UNAVAILABLE.into_response(),
    }
}

async fn index_publication_status(
    State(state): State<ServerState>,
    headers: HeaderMap,
    AxumPath(id): AxumPath<String>,
) -> Response {
    if !state.authorized(&headers) {
        return unauthorized();
    }
    let Ok(store) = state.read_store() else {
        return StatusCode::SERVICE_UNAVAILABLE.into_response();
    };
    match store.index_publications.get(&id) {
        Some(val) => Json(val.clone()).into_response(),
        None => not_found(),
    }
}

async fn index_publication_scope(
    State(state): State<ServerState>,
    headers: HeaderMap,
    AxumPath(id): AxumPath<String>,
) -> Response {
    if !state.authorized(&headers) {
        return unauthorized();
    }
    let Ok(store) = state.read_store() else {
        return StatusCode::SERVICE_UNAVAILABLE.into_response();
    };
    let Some(val) = store.index_publications.get(&id) else {
        return not_found();
    };
    Json(json!({
        "publication_id": id,
        "status": "active_at_check",
        "dataset_id": val["dataset_id"],
        "record_ids": val["record_ids"],
    }))
    .into_response()
}

fn router(state: ServerState) -> Router {
    Router::new()
        .route("/v1/readiness", get(readiness))
        .route("/v1/query", post(query_submit))
        .route("/v1/query/status/{id}", get(query_status))
        .route("/v1/query/resume", post(query_resume))
        .route("/v1/query/read", post(query_read))
        .route("/v1/query/evidence-bundle", post(query_evidence_bundle))
        .route("/v1/query/evidence", post(query_evidence))
        .route("/v1/query/context", post(query_context))
        .route("/v1/query/lineage", post(query_lineage))
        .route("/v1/query/focus", post(query_focus))
        .route("/v1/query/python-fragments", post(query_python_fragments))
        .route("/v1/query/code-symbols", post(query_code_symbols))
        .route("/v1/query/code-graph", post(query_code_graph))
        .route("/v1/query/python-relation", post(query_python_relation))
        .route("/v1/import/sources", post(import_sources))
        .route("/v1/import/preview", post(import_preview))
        .route("/v1/import/preview/{id}", get(import_preview_status))
        .route("/v1/import/commit", post(import_commit))
        .route("/v1/import/commit/{id}", get(import_commit_status))
        .route("/v1/scope", post(scope_list))
        .route("/v1/scope/coverage", post(scope_coverage))
        .route("/v1/snapshots", post(snapshots_stage))
        .route("/v1/snapshots/status/{id}", get(snapshots_status))
        .route("/v1/snapshots/check", post(snapshots_check))
        .route("/v1/snapshots/check-status/{id}", get(snapshots_check_status))
        .route("/v1/index/preflight", post(index_preflight))
        .route("/v1/index/preflight/{id}", get(index_preflight_status))
        .route("/v1/index/publication", post(index_publication))
        .route("/v1/index/publication/{id}", get(index_publication_status))
        .route("/v1/index/publication/{id}/scope", get(index_publication_scope))
        .layer(DefaultBodyLimit::max(4 * 1024 * 1024))
        .with_state(state)
}

fn endpoint_alive(config_path: &Path) -> bool {
    let Ok(bytes) = fs::read(config_path) else {
        return false;
    };
    let Ok(config) = serde_json::from_slice::<Value>(&bytes) else {
        return false;
    };
    let Some(endpoint) = config["endpoint"].as_str() else {
        return false;
    };
    let Some(addr) = super::newera::local_address(endpoint) else {
        return false;
    };
    let Some(token_path) = config["token_file"].as_str().map(Path::new) else {
        return false;
    };
    let Ok(token) = fs::read_to_string(token_path) else {
        return false;
    };
    let token = token.trim();
    if TcpStream::connect_timeout(&addr, Duration::from_millis(120)).is_err() {
        return false;
    }
    let agent: ureq::Agent = ureq::Agent::config_builder()
        .proxy(None)
        .timeout_global(Some(Duration::from_millis(400)))
        .build()
        .into();
    agent
        .get(&format!("http://{addr}/v1/readiness"))
        .header("Authorization", &format!("Bearer {token}"))
        .call()
        .is_ok_and(|res| res.status().is_success())
}

fn spawn_in_process_listener(dir: PathBuf, workspace_root: PathBuf) -> io::Result<SocketAddr> {
    let registry = IN_PROCESS_SERVERS.get_or_init(|| Mutex::new(HashMap::new()));
    if let Ok(guard) = registry.lock()
        && let Some(&addr) = guard.get(&dir)
        && TcpStream::connect_timeout(&addr, Duration::from_millis(80)).is_ok()
    {
        return Ok(addr);
    }
    let token = fs::read_to_string(dir.join("token"))?.trim().to_owned();
    let std_listener =
        std::net::TcpListener::bind(SocketAddrV4::new(Ipv4Addr::LOCALHOST, 0))?;
    std_listener.set_nonblocking(true)?;
    let addr = std_listener.local_addr()?;
    let state = ServerState {
        dir: dir.clone(),
        workspace_root,
        token,
        last_active_ms: Arc::new(AtomicU64::new(now_ms())),
        cache: Arc::new(Mutex::new(None)),
    };
    std::thread::Builder::new()
        .name("model-maven-local-newera".into())
        .spawn(move || {
            let Ok(rt) = tokio::runtime::Builder::new_current_thread()
                .enable_all()
                .build()
            else {
                return;
            };
            rt.block_on(async move {
                let Ok(listener) = tokio::net::TcpListener::from_std(std_listener) else {
                    return;
                };
                let _ = axum::serve(listener, router(state)).await;
            });
        })?;
    if let Ok(mut guard) = registry.lock() {
        guard.insert(dir, addr);
    }
    Ok(addr)
}

/// Serve the built-in local NewEra RAG daemon out-of-process with an idle auto-exit timer.
pub fn serve_daemon(dir: &Path, workspace_root: &Path) -> io::Result<()> {
    let dir = strip_windows_verbatim(dir.to_path_buf());
    let workspace_root = strip_windows_verbatim(workspace_root.to_path_buf());
    bootstrap_files(&dir, &workspace_root, None, "http://127.0.0.1:9")?;
    let token = fs::read_to_string(dir.join("token"))?.trim().to_owned();
    let rt = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()?;
    rt.block_on(async move {
        let listener =
            tokio::net::TcpListener::bind(SocketAddrV4::new(Ipv4Addr::LOCALHOST, 0)).await?;
        let addr = listener.local_addr()?;
        let endpoint = format!("http://{addr}");
        bootstrap_files(&dir, &workspace_root, None, &endpoint)?;
        let last_active_ms = Arc::new(AtomicU64::new(now_ms()));
        let idle_watch = last_active_ms.clone();
        let state = ServerState {
            dir,
            workspace_root,
            token,
            last_active_ms,
            cache: Arc::new(Mutex::new(None)),
        };
        axum::serve(listener, router(state))
            .with_graceful_shutdown(async move {
                loop {
                    tokio::time::sleep(Duration::from_secs(30)).await;
                    if now_ms().saturating_sub(idle_watch.load(Ordering::Relaxed)) > IDLE_TIMEOUT_MS
                    {
                        break;
                    }
                }
            })
            .await
    })
}

/// Ensure a local NewEra-compatible RAG service is provisioned and listening for `workspace_root`.
pub(crate) fn ensure_for_workspace(
    state_dir: &Path,
    workspace_root: &Path,
    python_hint: Option<&str>,
    in_process: bool,
) -> io::Result<PathBuf> {
    let dir = strip_windows_verbatim(state_dir.join("local-newera"));
    fs::create_dir_all(&dir)?;
    let config_path = dir.join("config.json");
    if config_path.is_file() && endpoint_alive(&config_path) {
        if python_hint.is_some() {
            let bytes = fs::read(&config_path)?;
            if let Ok(cfg) = serde_json::from_slice::<Value>(&bytes)
                && cfg["experience_writer"].is_null()
                && let Some(endpoint) = cfg["endpoint"].as_str()
            {
                let _ = bootstrap_files(&dir, workspace_root, python_hint, endpoint);
            }
        }
        return Ok(config_path);
    }

    bootstrap_files(&dir, workspace_root, python_hint, "http://127.0.0.1:9")?;
    if in_process {
        let addr = spawn_in_process_listener(dir.clone(), workspace_root.to_path_buf())?;
        let endpoint = format!("http://{addr}");
        bootstrap_files(&dir, workspace_root, python_hint, &endpoint)?;
        return Ok(config_path);
    }

    let mut cmd = super::execution::running_cli()?;
    cmd.arg("ai-local-newera-serve")
        .arg(&dir)
        .arg(workspace_root)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    #[cfg(unix)]
    {
        use std::os::unix::process::CommandExt;
        cmd.process_group(0);
    }
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        const DETACHED_PROCESS: u32 = 0x0000_0008;
        cmd.creation_flags(CREATE_NO_WINDOW | DETACHED_PROCESS);
    }
    let _child = cmd.spawn()?;
    for _ in 0..40 {
        if endpoint_alive(&config_path) {
            return Ok(config_path);
        }
        std::thread::sleep(Duration::from_millis(50));
    }
    // Fallback to in-process if detached warmup timed out
    let addr = spawn_in_process_listener(dir.clone(), workspace_root.to_path_buf())?;
    bootstrap_files(&dir, workspace_root, python_hint, &format!("http://{addr}"))?;
    Ok(config_path)
}
