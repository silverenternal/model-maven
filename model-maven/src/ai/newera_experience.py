"""Local write-side adapter for an explicitly configured NewEra audit scope or built-in local RAG."""

import contextlib
import hashlib
import json
import os
import re
import sys
import tempfile
from datetime import UTC, datetime
from pathlib import Path

try:
    from newera.nlp_flow.components.research.training.data.governance.policy.contract import (
        Purpose, decide_access, local_reviewer_id,
    )
    from newera.nlp_flow.components.research.training.data.governance.product.catalog.scoped_snapshot import (
        build_scoped_snapshot, scoped_catalog,
    )
    from newera.nlp_flow.components.research.training.data.governance.product.index.dense_check import (
        publish_scoped_generations,
    )
    from newera.nlp_flow.components.research.training.data.governance.provenance.records import chunk_record
    from newera.nlp_flow.components.research.training.data.governance.runtime.context import current_runtime_context
    from newera.nlp_flow.components.research.training.data.governance.runtime.store import GovernanceStore
    HAS_NEWERA_PACKAGE = True
except ModuleNotFoundError:
    HAS_NEWERA_PACKAGE = False


def encode(value):
    return json.dumps(value, ensure_ascii=False, sort_keys=True, separators=(",", ":")).encode("utf-8")


def sha(value):
    return hashlib.sha256(value).hexdigest()


@contextlib.contextmanager
def exclusive_lock(lock_path: Path):
    lock_path.parent.mkdir(parents=True, exist_ok=True)
    with lock_path.open("a+b") as stream:
        if os.name == "nt":
            import msvcrt
            stream.seek(0)
            if stream.tell() == 0:
                stream.write(b"\0")
                stream.flush()
                stream.seek(0)
            try:
                msvcrt.locking(stream.fileno(), msvcrt.LK_NBLCK, 1)
            except OSError as exc:
                raise BlockingIOError("config lock busy") from exc
            try:
                yield
            finally:
                try:
                    stream.seek(0)
                    msvcrt.locking(stream.fileno(), msvcrt.LK_UNLCK, 1)
                except OSError:
                    pass
        else:
            import fcntl
            fcntl.flock(stream, fcntl.LOCK_EX | fcntl.LOCK_NB)
            try:
                yield
            finally:
                try:
                    fcntl.flock(stream, fcntl.LOCK_UN)
                except OSError:
                    pass


def replace_json(path, contents):
    temp = None
    try:
        with tempfile.NamedTemporaryFile(dir=path.parent, prefix=".maven-", delete=False) as stream:
            temp = Path(stream.name)
            stream.write(contents)
            stream.flush()
            os.fsync(stream.fileno())
        temp.replace(path)
    finally:
        if temp is not None:
            temp.unlink(missing_ok=True)


def update_scope(root, db, pin, scope, active):
    snapshot = build_scoped_snapshot(root, db, dataset_ids=scope["dataset_ids"], record_ids=active)
    data = encode(snapshot)
    with tempfile.NamedTemporaryFile(dir=pin.parent, prefix=".maven-snapshot-", delete=False) as stream:
        staged = Path(stream.name)
        stream.write(data)
    try:
        publication = publish_scoped_generations(
            staged, root=root, database=db, expected_snapshot_sha256=sha(data),
        )
        if publication["status"] != "pass":
            raise RuntimeError("index publication incomplete")
        return publication["published_snapshot"], publication["publication_id"]
    finally:
        staged.unlink(missing_ok=True)


def finish_publication(journal, config_path, pin, pending, original_config, old):
    packed_config = encode(pending["config"])
    if sha(original_config) not in (pending["previous_config_sha256"], sha(packed_config)):
        return False
    if old["snapshot_id"] not in (pending["previous_snapshot_id"], pending["snapshot"]["snapshot_id"]):
        return False
    if old["snapshot_id"] != pending["snapshot"]["snapshot_id"]:
        replace_json(pin, encode(pending["snapshot"]))
    if original_config != packed_config:
        replace_json(config_path, packed_config)
    journal.unlink(missing_ok=True)
    return True


def edit_local(action, config_path: Path, request, original_config: bytes, config: dict, old: dict, pin: Path, journal: Path):
    store_path = config_path.parent / "local_store.json"
    if not store_path.is_file():
        return {"status": "writer_unavailable"}
    store = json.loads(store_path.read_bytes())
    writer = config["experience_writer"]
    scope = old["scope"]
    dataset_id = writer["dataset_id"]
    if dataset_id not in scope["dataset_ids"]:
        return {"status": "dataset_outside_scope"}

    prefix = "model-maven-experience-"
    experiences = {
        row["id"]: row
        for row in store.get("records", [])
        if row.get("task") == "model_maven_experience"
        and re.fullmatch(prefix + "[0-9a-f]{64}", row.get("source_record_id", ""))
    }
    if action == "list":
        return {
            "status": "ready",
            "snapshot_id": old["snapshot_id"],
            "records": [
                {
                    "id": row["id"],
                    "revoked": bool(row.get("revoked", False)),
                    "indexed": row["id"] in scope["record_ids"],
                    "revision": row.get("upstream_revision"),
                    "title": row.get("experience_title"),
                    "outcome": row.get("experience_outcome"),
                }
                for row in list(experiences.values())[-50:]
            ],
        }

    previous = request.get("replace") if action == "publish" else request.get("id")
    if previous and previous not in experiences:
        return {"status": "record_outside_scope"}
    if action == "withdraw" and not previous:
        return {"status": "record_outside_scope"}

    record_id = None
    changed = False
    content = b""
    if action == "publish":
        document = request["document"]
        if document.get("schema") != "model-maven-project-experience-v1":
            return {"status": "receipt_invalid"}
        content = encode(document)
        if len(content) > 4096:
            return {"status": "receipt_invalid"}
        content_hash = sha(content)
        upstream_id = prefix + content_hash
        existing = next(
            (row for row in experiences.values() if row.get("source_record_id") == upstream_id),
            None,
        )
        if existing and existing.get("revoked", False):
            return {"status": "already_withdrawn"}
        if existing:
            record_id = existing["id"]
        else:
            active_exp_count = len(
                [rid for rid, row in experiences.items() if not row.get("revoked", False) and rid != previous]
            )
            if active_exp_count >= 32:
                return {"status": "scope_capacity_reached"}
            rec_hex = sha(("experience:" + content_hash).encode("utf-8"))
            record_id = "urn:newera:record:" + rec_hex
            text = content.decode("utf-8")
            new_row = {
                "id": record_id,
                "dataset_id": dataset_id,
                "source_record_id": upstream_id,
                "source_path": f"model-maven/experiences/{content_hash}.json",
                "source_url": writer["source_url"],
                "source_family": "experience",
                "language": "text",
                "task": "model_maven_experience",
                "upstream_revision": "sha256:" + content_hash,
                "record_sha256": content_hash,
                "content": text,
                "revoked": False,
                "experience_title": document.get("title"),
                "experience_outcome": document.get("outcome"),
                "chunks": [
                    {
                        "id": f"{rec_hex[:16]}-0",
                        "start_char": 0,
                        "end_char": len(text),
                        "content": text,
                    }
                ],
            }
            store.setdefault("records", []).append(new_row)
            experiences[record_id] = new_row
            changed = True

    if previous and previous != record_id and not experiences[previous].get("revoked", False):
        experiences[previous]["revoked"] = True
        changed = True

    active = {rid for rid, row in experiences.items() if not row.get("revoked", False)}
    next_ids = sorted(set(scope["record_ids"]).difference(experiences) | active)
    if not next_ids:
        store["active_record_ids"] = []
        replace_json(store_path, encode(store))
        return {"status": "withdrawn", "record_id": previous, "snapshot_id": None}
    if not changed and next_ids == sorted(scope["record_ids"]):
        result = {
            "status": "already_published" if record_id else "withdrawn",
            "record_id": record_id or previous,
            "snapshot_id": old["snapshot_id"],
        }
        if record_id:
            result["document"] = content.decode("utf-8")
        return result

    salt = datetime.now(UTC).isoformat() + ":" + (record_id or previous or "")
    snap_hex = sha(encode([dataset_id, next_ids, salt]))
    next_snapshot_id = "urn:newera:snapshot:" + snap_hex
    pub_id = sha(("exp-pub:" + snap_hex).encode("utf-8"))[:32]
    updated = {
        "snapshot_id": next_snapshot_id,
        "scope": {
            "dataset_ids": scope["dataset_ids"],
            "record_ids": next_ids,
        },
    }
    store["current_snapshot_id"] = next_snapshot_id
    store["active_record_ids"] = next_ids
    replace_json(store_path, encode(store))

    if config_path.read_bytes() != original_config:
        return {"status": "pending_reindex", "record_id": record_id or previous}
    config["expected_snapshot_id"] = next_snapshot_id
    sources = config.get("design_sources", [])
    if active:
        found_exp = False
        for source in sources:
            if source.get("topic") == "experience":
                source["record_ids"] = sorted(active)
                found_exp = True
        if not found_exp:
            config.setdefault("design_sources", []).append({
                "label": "Verified project experiences",
                "topic": "experience",
                "record_ids": sorted(active),
            })
    else:
        config["design_sources"] = [s for s in sources if s.get("topic") != "experience"]

    result = {
        "status": "published" if record_id else "withdrawn",
        "record_id": record_id or previous,
        "snapshot_id": next_snapshot_id,
        "index_publication_id": pub_id,
    }
    if record_id:
        result["document"] = content.decode("utf-8")
    pending = {
        "action": action,
        "request_sha256": sha(encode(request)),
        "result": result,
        "previous_config_sha256": sha(original_config),
        "previous_snapshot_id": old["snapshot_id"],
        "config": config,
        "snapshot": updated,
    }
    replace_json(journal, encode(pending))
    if not finish_publication(journal, config_path, pin, pending, original_config, old):
        return {"status": "pending_reindex", "record_id": record_id or previous}
    return result


def edit(action, config_path, request):
    config_path = config_path.resolve(strict=True)
    lock_path = config_path.with_name(config_path.name + ".lock")
    with exclusive_lock(lock_path):
        original_config = config_path.read_bytes()
        config = json.loads(original_config)
        writer = config["experience_writer"]
        pin = Path(writer["snapshot_file"])
        if pin.is_symlink() or not pin.is_file():
            return {"status": "snapshot_mismatch"}
        old = json.loads(pin.read_bytes())
        journal = config_path.with_name(config_path.name + ".pending-experience")
        if journal.is_file():
            pending = json.loads(journal.read_bytes())
            if pending["action"] != action or pending["request_sha256"] != sha(encode(request)):
                return {"status": "pending_reindex", "record_id": pending["result"]["record_id"]}
            if not finish_publication(journal, config_path, pin, pending, original_config, old):
                return {"status": "snapshot_mismatch"}
            return pending["result"]
        if config["expected_snapshot_id"] != old["snapshot_id"]:
            return {"status": "snapshot_mismatch"}

        if not HAS_NEWERA_PACKAGE or (config_path.parent / "local_store.json").is_file():
            return edit_local(action, config_path, request, original_config, config, old, pin, journal)

        runtime = current_runtime_context()
        root = runtime.project_root or runtime.resource_root
        db = runtime.data_root / "training_data_catalog" / "governance.sqlite"
        scope = old["scope"]
        dataset_id = writer["dataset_id"]
        if dataset_id not in scope["dataset_ids"]:
            return {"status": "dataset_outside_scope"}
        inventory, _ = scoped_catalog(root, [dataset_id])
        dataset = inventory["datasets"][0]
        grant = dataset.get("local_review_grant")
        if not grant or dataset["content_access"] != "local_review_only":
            return {"status": "audit_only_dataset_required"}
        prefix = "model-maven-experience-"
        with GovernanceStore(db) as store:
            records = store.searchable_records({dataset_id})
            experiences = {
                row["id"]: row for row in records
                if row.get("task") == "model_maven_experience"
                and re.fullmatch(prefix + "[0-9a-f]{64}", row.get("record_id", ""))
            }
            if action == "list":
                return {
                    "status": "ready", "snapshot_id": old["snapshot_id"],
                    "records": [
                        {"id": row["id"], "revoked": row["revoked"],
                         "indexed": row["id"] in scope["record_ids"],
                         "revision": row.get("upstream_revision"),
                         "title": row.get("experience_title"), "outcome": row.get("experience_outcome")}
                        for row in list(experiences.values())[-50:]
                    ],
                }

            previous = request.get("replace") if action == "publish" else request.get("id")
            if previous and previous not in experiences:
                return {"status": "record_outside_scope"}
            if action == "withdraw" and not previous:
                return {"status": "record_outside_scope"}

            record_id = None
            changed = False
            if action == "publish":
                document = request["document"]
                if document["schema"] != "model-maven-project-experience-v1":
                    return {"status": "receipt_invalid"}
                content = encode(document)
                if len(content) > 4096:
                    return {"status": "receipt_invalid"}
                content_hash = sha(content)
                upstream_id = prefix + content_hash
                existing = next((row for row in experiences.values() if row["record_id"] == upstream_id), None)
                if existing and existing["revoked"]:
                    return {"status": "already_withdrawn"}
                if existing:
                    record_id = existing["id"]
                else:
                    if len([id for id, row in experiences.items() if not row["revoked"] and id != previous]) >= 32:
                        return {"status": "scope_capacity_reached"}
                    record = {
                        "dataset_id": dataset_id, "record_id": upstream_id,
                        "source_url": writer["source_url"], "upstream_revision": "sha256:" + content_hash,
                        "source_path": f"model-maven/experiences/{content_hash}.json",
                        "license": "LicenseRef-Local-Review-Only", "license_url": writer["source_url"],
                        "split": "train", "domain": "code", "task": "model_maven_experience",
                        "language": "text", "source_grant_evidence": "urn:model-maven:approved-experience",
                        "source_grant_sha256": grant["sha256"], "allowed_uses": ["audit_content_review"],
                        "access_valid_until": dataset["access_valid_until"], "content": content.decode("utf-8"),
                        "experience_title": document["title"], "experience_outcome": document["outcome"],
                    }
                    chunks = chunk_record(record, max_chars=4096, overlap_chars=0)
                    decision = decide_access({
                        **record, "content_access": dataset["content_access"],
                        "dataset_access_valid_until": dataset["access_valid_until"],
                    }, {}, Purpose.AUDIT_CONTENT_REVIEW, split="train", reviewer_id=local_reviewer_id())
                    if not decision.allowed:
                        return {"status": "authorization_expired_or_denied"}
                    store.ingest_record(record, decision, chunks)
                    record_id = record["id"]
                    experiences[record_id] = {"revoked": False}
                    changed = True

            if previous and previous != record_id and not experiences[previous]["revoked"]:
                store.revoke(previous, "Withdrawn in Model-Maven",
                             "model-maven-withdraw-" + sha(previous.encode()),
                             datetime.now(UTC).isoformat(timespec="seconds"))
                experiences[previous]["revoked"] = True
                changed = True
            active = {id for id, row in experiences.items() if not row["revoked"]}
            next_ids = sorted(set(scope["record_ids"]).difference(experiences) | active)
        if not next_ids:
            return {"status": "withdrawn", "record_id": previous, "snapshot_id": None}
        if not changed and next_ids == sorted(scope["record_ids"]):
            result = {"status": "already_published" if record_id else "withdrawn",
                      "record_id": record_id or previous, "snapshot_id": old["snapshot_id"]}
            if record_id:
                result["document"] = content.decode("utf-8")
            return result
        try:
            updated, publication_id = update_scope(root, db, pin, scope, next_ids)
            if config_path.read_bytes() != original_config:
                return {"status": "pending_reindex", "record_id": record_id or previous}
            config["expected_snapshot_id"] = updated["snapshot_id"]
            sources = config.get("design_sources", [])
            for source in sources:
                if source["topic"] == "experience":
                    source["record_ids"] = sorted(active)
            if not any(source["topic"] == "experience" for source in sources) and active:
                config.setdefault("design_sources", []).append({
                    "label": "Verified project experiences", "topic": "experience", "record_ids": sorted(active),
                })
            result = {
                "status": "published" if record_id else "withdrawn", "record_id": record_id or previous,
                "snapshot_id": updated["snapshot_id"], "index_publication_id": publication_id,
            }
            if record_id:
                result["document"] = content.decode("utf-8")
            pending = {
                "action": action, "request_sha256": sha(encode(request)), "result": result,
                "previous_config_sha256": sha(original_config), "previous_snapshot_id": old["snapshot_id"],
                "config": config, "snapshot": updated,
            }
            replace_json(journal, encode(pending))
            if not finish_publication(journal, config_path, pin, pending, original_config, old):
                return {"status": "pending_reindex", "record_id": record_id or previous}
            return result
        except (OSError, RuntimeError, ValueError, PermissionError):
            return {"status": "pending_reindex", "record_id": record_id or previous}


if __name__ == "__main__":
    try:
        payload = json.loads(sys.stdin.buffer.read(64 * 1024 + 1))
        with contextlib.redirect_stdout(sys.stderr):
            result = edit(sys.argv[1], Path(sys.argv[2]), payload)
    except BlockingIOError:
        result = {"status": "busy"}
    except (OSError, ValueError, KeyError, TypeError):
        result = {"status": "writer_unavailable"}
    print(json.dumps(result))
