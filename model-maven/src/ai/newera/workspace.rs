//! Gate indexed workspace evidence against the explicitly reviewed local revision.
use super::{Config, lower_hex};
use serde::Deserialize;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::{
    collections::HashSet,
    fs::{self, OpenOptions},
    io::{self, Read},
    path::{Component, Path, PathBuf},
};

const MAX_LOCAL_SOURCE: u64 = 8 * 1024 * 1024;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Workspace {
    root: PathBuf,
    sources: Vec<Source>,
    #[serde(default)]
    retired_records: Vec<String>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Source {
    path: PathBuf,
    record: Option<String>,
    content_sha256: Option<String>,
}

fn valid_digest(value: &str) -> bool {
    value.len() == 64 && value.bytes().all(lower_hex)
}

fn valid_record(value: &str) -> bool {
    value
        .strip_prefix("urn:newera:record:")
        .is_some_and(valid_digest)
}

pub(in crate::ai) fn relative_file(path: &Path) -> bool {
    path.components().next().is_some()
        && path.components().all(|part| matches!(part, Component::Normal(_)))
}

impl Workspace {
    pub(super) fn valid(&self) -> bool {
        let mut paths = HashSet::new();
        let mut records = HashSet::new();
        self.root.is_absolute()
            && self.sources.len() <= 32
            && self.retired_records.len() <= 64
            && self
                .retired_records
                .iter()
                .all(|record| valid_record(record) && records.insert(record))
            && self.sources.iter().all(|source| {
                relative_file(&source.path)
                    && paths.insert(&source.path)
                    && match (&source.record, &source.content_sha256) {
                        (None, None) => true,
                        (Some(record), Some(digest)) => {
                            records.insert(record) && valid_record(record) && valid_digest(digest)
                        }
                        _ => false,
                    }
            })
    }

    pub(super) fn reviewed_digest(&self, path: &Path) -> Option<String> {
        self.sources
            .iter()
            .any(|source| source.path == path)
            .then(|| hash(&self.root, path).ok())
            .flatten()
    }

    pub(super) fn candidate_digest(&self, path: &Path) -> Option<String> {
        relative_file(path).then(|| hash(&self.root, path).ok()).flatten()
    }

    pub(super) fn retired(&self, record: &str) -> bool {
        self.retired_records.iter().any(|id| id == record)
    }
}

fn hash(root: &Path, relative: &Path) -> io::Result<String> {
    let root = root.canonicalize()?;
    let file = root.join(relative).canonicalize()?;
    if !file.starts_with(root) || !fs::metadata(&file)?.is_file() {
        return Err(io::ErrorKind::InvalidInput.into());
    }
    let mut options = OpenOptions::new();
    options.read(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.custom_flags(libc::O_NOFOLLOW);
    }
    let mut source = options.open(file)?;
    let mut digest = Sha256::new();
    if io::copy(&mut (&mut source).take(MAX_LOCAL_SOURCE + 1), &mut digest)? > MAX_LOCAL_SOURCE {
        return Err(io::ErrorKind::InvalidData.into());
    }
    Ok(format!("{:x}", digest.finalize()))
}

fn state(config: &Config, scope: &Workspace, source: &Source) -> &'static str {
    let Some(record) = &source.record else {
        return "pending_index";
    };
    if !config
        .design_sources
        .iter()
        .any(|group| group.record_ids.contains(record))
    {
        return "withdrawn";
    }
    match hash(&scope.root, &source.path) {
        Ok(actual) if source.content_sha256.as_deref() == Some(&actual) => "verified",
        Ok(_) => "outdated",
        Err(_) => "unavailable",
    }
}

pub(super) fn current(config: &Config, record: &str) -> bool {
    config.workspace.as_ref().is_none_or(|scope| {
        !scope.retired(record)
            && scope
                .sources
                .iter()
                .find(|entry| entry.record.as_deref() == Some(record))
                .is_none_or(|entry| state(config, scope, entry) == "verified")
    })
}

pub(super) fn current_path<'a>(config: &'a Config, record: &str) -> Option<&'a Path> {
    let scope = config.workspace.as_ref()?;
    let source = scope
        .sources
        .iter()
        .find(|source| source.record.as_deref() == Some(record))?;
    (state(config, scope, source) == "verified").then_some(source.path.as_path())
}

pub(super) fn path_status(config: &Config, path: &Path) -> Option<&'static str> {
    let scope = config.workspace.as_ref()?;
    let source = scope.sources.iter().find(|source| source.path == path)?;
    Some(state(config, scope, source))
}

pub(super) fn inspect(config: &Config) -> Value {
    config.workspace.as_ref().map_or(json!([]), |scope| {
        json!(
            scope
                .sources
                .iter()
                .map(|source| json!({
                    "path":source.path,
                    "status":state(config, scope, source),
                    "record":source.record,
                }))
                .collect::<Vec<_>>()
        )
    })
}
