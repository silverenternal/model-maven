//! Capture the files reviewed for a delivery and conditionally undo the latest commit.
use super::Report;
use super::graph_delivery_journal::{DeliveryJournal, DeliveryJournalStore};
use crate::domain::input::content_revision;
use fs2::FileExt;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::fs::{self, File, OpenOptions};
use std::io::{Read, Write};
use std::path::{Path, PathBuf};

const LIMIT: u64 = 48 * 1024 * 1024;
const CONFIG: &str = ".model-maven/project.json";

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Version {
    path: String,
    before: Option<String>,
    before_revision: String,
    after_revision: String,
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Undo {
    id: String,
    files: [Version; 3],
    state: State,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    protection: Option<Value>,
}

#[derive(Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
enum State {
    Prepared,
    Delivered,
    Reverting,
    Reverted,
}

fn file_revision(path: &str, content: Option<&str>) -> Result<String, String> {
    let Some(content) = content else {
        return Ok("absent".into());
    };
    if path == CONFIG {
        let data: Value = serde_json::from_str(content).map_err(|err| err.to_string())?;
        return content_revision(&data);
    }
    Ok(super::scaffold::sha256_bytes(content.as_bytes()))
}

fn content(path: &Path, limit: u64) -> Result<Option<String>, String> {
    match fs::symlink_metadata(path) {
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Ok(info) if info.is_file() && !info.is_symlink() && info.len() <= limit => {}
        _ => return Err("交付目标不是受支持的普通文件。".into()),
    }
    let mut options = OpenOptions::new();
    options.read(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.custom_flags(libc::O_NOFOLLOW);
    }
    let mut text = String::new();
    options
        .open(path)
        .and_then(|file| file.take(limit + 1).read_to_string(&mut text))
        .map_err(|err| err.to_string())?;
    if text.len() as u64 > limit {
        return Err("交付目标超过大小限制。".into());
    }
    Ok(Some(text))
}

fn journal_path(root: &Path) -> PathBuf {
    root.join(".model-maven/graph-delivery.undo.json")
}

fn write_atomic(path: &Path, value: &[u8]) -> Result<(), String> {
    let parent = path.parent().ok_or("缺少目标目录。")?;
    let mut temporary =
        tempfile::NamedTempFile::new_in(parent).map_err(|error| error.to_string())?;
    temporary
        .write_all(value)
        .and_then(|_| temporary.as_file().sync_all())
        .map_err(|error| error.to_string())?;
    temporary.persist(path).map_err(|error| error.to_string())?;
    crate::adapters::sync_directory(parent).map_err(|error| error.to_string())
}

fn write(root: &Path, undo: &Undo) -> Result<(), String> {
    let bytes = serde_json::to_vec(undo).map_err(|error| error.to_string())?;
    if bytes.len() as u64 > LIMIT {
        return Err("交付恢复点超过大小限制。".into());
    }
    write_atomic(&journal_path(root), &bytes)
}

fn hex(value: &str) -> bool {
    value.len() == 64
        && value
            .bytes()
            .all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte))
}

fn simple_name(path: &str, suffix: &str) -> bool {
    path.strip_suffix(suffix).is_some_and(|base| {
        !base.is_empty()
            && base.len() <= 128
            && base
                .bytes()
                .all(|byte| byte.is_ascii_alphanumeric() || b"_-".contains(&byte))
    })
}

fn read(root: &Path) -> Result<Option<Undo>, String> {
    let Some(bytes) = content(&journal_path(root), LIMIT)? else {
        return Ok(None);
    };
    let undo: Undo = serde_json::from_str(&bytes).map_err(|error| error.to_string())?;
    if !hex(&undo.id)
        || !simple_name(&undo.files[0].path, ".json")
        || !simple_name(&undo.files[1].path, ".py")
        || undo.files[2].path != CONFIG
        || undo.files.iter().any(|file| {
            !hex(&file.after_revision)
                || !file_revision(&file.path, file.before.as_deref())
                    .is_ok_and(|hash| hash == file.before_revision)
        })
    {
        return Err("交付恢复点无效。".into());
    }
    Ok(Some(undo))
}

pub(super) fn replay_commit(
    root: &Path,
    id: &str,
    graph: &str,
    before: &str,
    expected: &str,
    source: &str,
) -> Result<Option<Value>, String> {
    let Some(undo) = read(root)? else {
        return Ok(None);
    };
    if undo.state != State::Delivered
        || undo.id != id
        || undo.files[0].path != graph
        || undo.files[0].after_revision != expected
        || undo.files[0].before_revision != before
        || undo.files[1].path != source
    {
        return Ok(None);
    }
    for file in &undo.files {
        let bytes = content(&root.join(&file.path), 16 * 1024 * 1024)?;
        if file_revision(&file.path, bytes.as_deref())? != file.after_revision {
            return Err("交付完成后有文件被修改，请重新审核。".into());
        }
    }
    Ok(Some(
        json!({"committed":true,"replayed":true,"plan_revision":id,
        "graph_sha256":undo.files[0].after_revision,"source_sha256":undo.files[1].after_revision,
        "config_revision":undo.files[2].after_revision,"runtime_verified":undo.protection.is_some(),
        "protection":undo.protection}),
    ))
}

pub(super) fn capture(root: &Path, journal: &DeliveryJournal) -> Result<(), String> {
    if read(root)?.is_some_and(|undo| undo.state == State::Reverting) {
        return Err("请先完成上一次交付撤销。".into());
    }

    let version = |path: &str, before: &str, after: &str| -> Result<Version, String> {
        let bytes = content(&root.join(path), 16 * 1024 * 1024)?;
        if file_revision(path, bytes.as_deref())? != before {
            return Err(format!("{path} 在交付审核后已变化。"));
        }
        Ok(Version {
            path: path.into(),
            before: bytes,
            before_revision: before.into(),
            after_revision: after.into(),
        })
    };
    let files = [
        version(
            &journal.graph_file,
            &journal.graph_before,
            &journal.graph_after,
        )?,
        version(
            &journal.source_file,
            &journal.source_before,
            &journal.source_after,
        )?,
        version(CONFIG, &journal.config_before, &journal.config_after)?,
    ];
    write(
        root,
        &Undo {
            id: journal.reviewed_plan.clone(),
            files,
            state: State::Prepared,
            protection: journal.protection.as_ref().map(|item| json!({"input_sha256":item.input,"observations":item.observations})),
        },
    )
}

pub(super) fn baseline(root: &Path) -> Result<Value, String> {
    let Some(undo) = read(root)?.filter(|item| item.state == State::Delivered) else { return Ok(Value::Null); };
    let mut changed = Vec::new();
    for file in &undo.files {
        let path = root.join(&file.path);
        let same = content(&path, 16 * 1024 * 1024).and_then(|bytes| file_revision(&file.path, bytes.as_deref()));
        if same.as_ref().ok() != Some(&file.after_revision) {
            changed.push(json!({"file":file.path,"status":if same.is_ok(){"changed"}else{"unreadable"}}));
        }
    }
    Ok(json!({"delivery":undo.id,"graph":undo.files[0].path,"changed":changed,"protection":undo.protection,
        "next":if changed.is_empty(){"recheck_protected_outputs"}else{"review_first_changed_file"}}))
}

pub(super) fn delivered(root: &Path, id: &str) -> Result<(), String> {
    if let Some(mut undo) = read(root)? {
        if undo.id == id {
            undo.state = State::Delivered;
            return write(root, &undo);
        }
    }
    Ok(())
}

fn lock(path: &Path) -> Result<File, String> {
    let mut options = OpenOptions::new();
    options.create(true).truncate(false).read(true).write(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600).custom_flags(libc::O_NOFOLLOW);
    }
    let file = options.open(path).map_err(|error| error.to_string())?;
    file.try_lock_exclusive()
        .map_err(|error| error.to_string())?;
    Ok(file)
}

fn undo(root: &Path, apply: bool, expected: Option<&str>) -> Result<Value, String> {
    let delivery = DeliveryJournalStore::lock(root)?;
    if delivery.load()?.is_some() {
        return Err("请先处理待恢复的交付。".into());
    }
    let mut held = read(root)?.ok_or("没有可撤销的交付。")?;
    if held.state == State::Prepared {
        return Err("原交付尚未完成。".into());
    }
    if apply && expected != Some(held.id.as_str()) {
        return Err("恢复点已变化，请重新审核。".into());
    }
    let _graph = lock(&root.join(".model-maven-graph.lock"))?;
    let _source = lock(&root.join(".model-maven/source-edits.lock"))?;
    let _config = lock(&root.join(".model-maven/project.json.lock"))?;
    let current = |file: &Version| -> Result<String, String> {
        file_revision(
            &file.path,
            content(&root.join(&file.path), 16 * 1024 * 1024)?.as_deref(),
        )
    };
    let mut summary = Vec::new();
    for file in &held.files {
        let revision = current(file)?;
        if revision != file.after_revision
            && !(held.state != State::Delivered && revision == file.before_revision)
        {
            return Err(format!("{} 已被外部修改；保留当前文件。", file.path));
        }
        summary.push(json!({"file":file.path,"revision":revision,"restore":file.before_revision}));
    }
    if apply && held.state != State::Reverted {
        held.state = State::Reverting;
        write(root, &held)?;
        for file in held.files.iter().rev() {
            if current(file)? == file.before_revision {
                continue;
            }
            if current(file)? != file.after_revision {
                return Err(format!("撤销期间 {} 已变化。", file.path));
            }
            let destination = root.join(&file.path);
            if let Some(bytes) = &file.before {
                write_atomic(&destination, bytes.as_bytes())?;
            } else {
                fs::remove_file(&destination).map_err(|error| error.to_string())?;
                crate::adapters::sync_directory(destination.parent().expect("project file"))
                    .map_err(|error| error.to_string())?;
            }
        }
        held.state = State::Reverted;
        write(root, &held)?;
    }
    Ok(json!({"delivery":held.id,"files":summary,"committed":apply,"state":held.state}))
}

pub(super) fn run(apply: bool, expected: Option<&str>) -> Report {
    let result = std::env::current_dir()
        .and_then(|root| root.canonicalize())
        .map_err(|error| error.to_string())
        .and_then(|root| undo(&root, apply, expected));
    match result {
        Ok(result) => Report::ok("graph_delivery_undo", result),
        Err(error) => Report::error(
            "graph_delivery_undo",
            "GRAPH_DELIVERY_UNDO_BLOCKED",
            error,
            "请检查文件、交付状态与恢复点。",
        ),
    }
}
