//! Preview an explicitly scoped source-and-adapter repair using captured project fixtures.
use super::*;
use crate::{adapters::source_edits::FileSourceEditStore, ports::SourceEditRepository};
use std::path::Component;

const MAX_FILE: u64 = 2 * 1024 * 1024;
const MAX_SOURCE: u64 = 32 * 1024;

pub(super) fn prepare_files(
    project: &Path,
    paths: &[String],
    files: &mut BTreeMap<PathBuf, FileState>,
) -> io::Result<()> {
    if paths.len() > 24 {
        return Err(invalid());
    }
    let mut seen = std::collections::BTreeSet::new();
    for path in paths {
        let relative = Path::new(path);
        if path.len() > 240
            || relative
                .components()
                .any(|part| !matches!(part, Component::Normal(_)))
            || relative
                .components()
                .any(|part| part.as_os_str().to_string_lossy().starts_with('.'))
            || !seen.insert(path)
        {
            return Err(invalid());
        }
        let file = project.join(relative);
        let stat = fs::symlink_metadata(&file)?;
        let limit = if relative.extension().is_some_and(|ext| ext == "py") {
            MAX_SOURCE
        } else {
            MAX_FILE
        };
        if !stat.is_file() || stat.len() > limit || file.canonicalize()? != file {
            return Err(invalid());
        }
        files.insert(file.clone(), data_guard(&file)?);
    }
    Ok(())
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Change {
    path: String,
    before_sha256: String,
    line: usize,
    before: String,
    after: String,
}

impl Change {
    fn valid(&self) -> bool {
        let literal = |value: &str| {
            matches!(value, "True" | "False" | "None")
                || !value.is_empty()
                    && value.len() <= 20
                    && value.bytes().all(|byte| byte.is_ascii_digit())
                || value
                    .strip_prefix("torch.")
                    .is_some_and(|name| python_name(name) && !name.contains('.'))
        };
        self.line > 0
            && self.line <= 4_000
            && self.before != self.after
            && valid_id(&self.before_sha256, 64)
            && literal(&self.before)
            && literal(&self.after)
            && Path::new(&self.path)
                .extension()
                .is_some_and(|ext| ext == "py")
    }
}

pub(super) fn valid_operations(grant: &Grant, operations: &Value) -> bool {
    Vec::<Change>::deserialize(operations).is_ok_and(|changes| {
        let mut sites = std::collections::BTreeSet::new();
        (1..=8).contains(&changes.len())
            && changes.iter().all(|change| {
                change.valid()
                    && grant.source_edit_files.contains(&change.path)
                    && sites.insert((&change.path, change.line))
            })
    })
}

pub(super) fn scopes(grant: &Grant) -> io::Result<Value> {
    let mut scopes = Vec::new();
    let mut lines_left = 192;
    for path in &grant.source_files {
        let full = grant.project.join(path);
        let Some(FileState::Content(hash)) = grant.files.get(&full) else {
            return Err(invalid());
        };
        if Path::new(path).extension().is_some_and(|ext| ext == "py") {
            let bytes = fs::read(full)?;
            if digest(&bytes) != *hash {
                return Err(invalid());
            }
            let source = std::str::from_utf8(&bytes).map_err(io::Error::other)?;
            if bytes.len() <= MAX_SOURCE as usize {
                let lines = source.lines().take(lines_left.min(96))
                    .enumerate().map(|(i,line)| json!({"line":i+1,"text":line.chars().take(250).collect::<String>()})).collect::<Vec<_>>();
                lines_left -= lines.len();
                scopes.push(json!({"path":path,"sha256":hash,"editable":grant.source_edit_files.contains(path),
                    "truncated":source.lines().count() > lines.len(),"lines":lines}));
            }
        } else {
            scopes.push(json!({"path":path,"sha256":hash,"role":"replay_fixture"}));
        }
    }
    Ok(json!({"operation":"source_repair_scope","status":"success","data":{"repair_scope":scopes}}))
}

fn create_preview(
    grant: &Grant,
    operations: &Value,
    stage: &Path,
) -> io::Result<(Vec<Value>, String)> {
    let mut changes = BTreeMap::<String, Vec<Change>>::new();
    for change in Vec::<Change>::deserialize(operations).map_err(io::Error::other)? {
        changes.entry(change.path.clone()).or_default().push(change);
    }
    let mut patches = Vec::new();
    let mut fixture = BTreeMap::new();
    let config_name = ".model-maven/project.json";
    for path in grant
        .source_files
        .iter()
        .map(String::as_str)
        .chain([config_name])
    {
        let full = grant.project.join(path);
        let before = fs::read(&full)?;
        let before_sha = digest(&before);
        if !matches!(grant.files.get(&full),Some(FileState::Content(expected)) if expected == &before_sha)
        {
            return Err(invalid());
        }
        if path == config_name {
            let config: Value = serde_json::from_slice(&before).map_err(io::Error::other)?;
            if !config["runtime_paths"].is_null() || !config["runtime_working_directory"].is_null()
            {
                return Err(io::Error::other(
                    "Custom runtime paths require an isolated fixture configuration.",
                ));
            }
        }
        let staged = stage.join(path);
        fs::create_dir_all(staged.parent().ok_or_else(invalid)?)?;
        if let Some(group) = changes.remove(path) {
            let source = String::from_utf8(before).map_err(io::Error::other)?;
            let mut lines: Vec<String> = source.split_inclusive('\n').map(str::to_owned).collect();
            let mut edits = Vec::new();
            for change in group {
                if change.before_sha256 != before_sha {
                    return Err(invalid());
                }
                let line = lines.get_mut(change.line - 1).ok_or_else(invalid)?;
                let mut matches = line.match_indices(&change.before).filter(|(index, _)| {
                    let boundary = |c: char| !unicode_ident::is_xid_continue(c) && c != '.';
                    line[..*index].chars().next_back().is_none_or(boundary)
                        && line[index + change.before.len()..]
                            .chars()
                            .next()
                            .is_none_or(boundary)
                });
                let (offset, _) = matches.next().ok_or_else(invalid)?;
                if matches.next().is_some() {
                    return Err(invalid());
                }
                let previous = line.trim_end().to_owned();
                line.replace_range(offset..offset + change.before.len(), &change.after);
                edits.push(format!(
                    "@@ -{0},1 +{0},1 @@\n-{1}\n+{2}\n",
                    change.line,
                    previous,
                    line.trim_end()
                ));
            }
            let source = lines.concat();
            fs::write(staged, &source)?;
            patches.push(json!({"path":path,"before_sha256":before_sha,
                "after_sha256":digest(source.as_bytes()),"contents":source,
                "unified_diff":format!("--- a/{path}\n+++ b/{path}\n{}",edits.concat())}));
        } else {
            if path != config_name && !Path::new(path).extension().is_some_and(|ext| ext == "py") {
                fixture.insert(path, before_sha);
            }
            fs::write(staged, before)?;
        }
    }
    if fixture.is_empty() || patches.is_empty() || !changes.is_empty() {
        return Err(invalid());
    }
    let fixture =
        crate::domain::input::content_revision(&json!(fixture)).map_err(io::Error::other)?;
    Ok((patches, fixture))
}

pub(super) fn run(
    grant: &Grant,
    operations: &Value,
    stage: &Path,
    command: impl Fn(Vec<String>) -> io::Result<(JobState, Option<Value>)>,
) -> io::Result<(JobState, Option<Value>)> {
    let (patches, fixture) = create_preview(grant, operations, stage)?;
    let snapshot = stage.join("candidate-input.json");
    let (state, report) = command(vec![
        "model".into(),
        "probe".into(),
        "--capture-input-to".into(),
        snapshot.to_string_lossy().into_owned(),
    ])?;
    let Some(mut report) = report else {
        return Ok((state, None));
    };
    let data = &mut report["data"];
    data["repair_fixture_sha256"] = json!(fixture);
    data["repair_inputs"] = data["input_signature"].clone();
    let findings: Vec<_> = grant
        .source_outputs
        .iter()
        .map(|(name, spec)| {
            let value = if name == "$" {
                &data["outputs"]
            } else {
                &data["outputs"]["items"][name]
            };
            json!({"output":name,"expected":spec,"observed":value,
            "status":if spec.accepts(value) {"passed"} else {"mismatch"}})
        })
        .collect();
    let verified = data["forward_execution"] == "executed"
        && data["batch_snapshot"]["status"] == "captured"
        && data["batch_content"]["digest"]
            .as_str()
            .is_some_and(|value| valid_id(value, 64))
        && !findings.is_empty()
        && findings.iter().all(|finding| finding["status"] == "passed");
    data["source_contract_findings"] = json!(findings);
    if report["status"] == "success" {
        if !verified {
            report["status"] = json!("error");
            report["diagnostics"] = json!([{"code":"SOURCE_REPAIR_EVIDENCE_MISSING"}]);
        } else {
            let data = &mut report["data"];
            let plan = json!({"patches":patches,"fixture":fixture,"config_revision":grant.config,
                "input":data["batch_content"]["digest"],"source_scope":grant.source_files});
            let hash = crate::domain::input::content_revision(&plan).map_err(io::Error::other)?;
            data["source_plan"] = json!({"digest":hash,"scope":"captured_repair_fixture"});
            data["source_patches"] = plan["patches"].clone();
            data["config_revision"] = json!(grant.config);
            data["validation"] = json!({"forward":"passed","outputs":data["outputs"],
                "batch_content":data["batch_content"],"batch_snapshot":{"status":"fixture_replayed","format":data["batch_snapshot"]["format"]}});
            data["committed"] = json!(false);
        }
    }
    Ok((state, Some(report)))
}

pub(super) fn apply(grant: &Grant, data: &Value) -> io::Result<Value> {
    let patches = data["source_patches"].as_array().ok_or_else(invalid)?;
    let store = FileSourceEditStore;
    let _guard = store.lock(&grant.project).map_err(io::Error::other)?;
    if !live(grant) || now() >= grant.expires_ms {
        return Ok(issue("stale_authorization"));
    }
    let edit = store
        .commit_batch(&grant.project, patches)
        .map_err(io::Error::other)?;
    let scope_current = grant.files.iter().all(|(file, previous)| {
        let edited = file
            .strip_prefix(&grant.project)
            .ok()
            .and_then(Path::to_str)
            .and_then(|path| patches.iter().find(|patch| patch["path"] == path))
            .and_then(|patch| patch["after_sha256"].as_str())
            .map(|digest| FileState::Content(digest.to_owned()));
        data_guard(file).is_ok_and(|actual| actual == *edited.as_ref().unwrap_or(previous))
    });
    if !scope_current {
        store
            .rollback(&grant.project, &edit)
            .map_err(io::Error::other)?;
        return Ok(issue("stale_authorization"));
    }
    Ok(
        json!({"status":"applied","result":{"status":"success","data":{"source_edit":edit,
        "repair_fixture_sha256":data["repair_fixture_sha256"]}}}),
    )
}
