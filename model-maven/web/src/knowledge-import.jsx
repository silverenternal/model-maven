import React, { useState } from "react";
import { workspace } from "./api";

const newId = () => crypto.randomUUID().replaceAll("-", "");
const operate = (operation, parameters) => workspace({ action: "knowledge", operation, parameters }).then(value => value.result || value);
const phases = ["stage", "check", "preflight", "publish"];

export function KnowledgeImport({ scope, request, refresh, t }) {
  const [manifest, setManifest] = useState(null);
  const [listing, setListing] = useState(null);
  const [records, setRecords] = useState(() => [...new Set((scope.groups || []).flatMap(group => group.record_ids))]);
  const [jobs, setJobs] = useState({});
  const [job, setJob] = useState(null);
  const [limit, setLimit] = useState(null);

  function launch(kind, parameters) {
    request(t("knowledgePhase_" + kind), async () => {
      const id = newId();
      setJob({ id, kind, state: "running" });
      setJobs(prior => ({ ...prior, [kind]: id }));
      const result = await operate(kind, { ...parameters, id });
      setJob({ ...result, id, kind });
    });
  }
  function poll() {
    request(t("refreshScope"), async () => setJob({
      ...await operate("status", { id: job.id, kind: job.kind }), id: job.id, kind: job.kind,
    }));
  }
  function browse(next) {
    request(t("discoverRecords"), async () => setListing(await operate("discover", {
      new_only: true, ...(next && { cursor: listing.next_cursor }),
    })));
  }
  const known = [...new Set((scope.groups || []).flatMap(group => group.record_ids))];
  const discovered = new Map((listing?.records || []).map(row => [row.id, row.source_record_id || row.source_path || row.id]));
  const options = [...new Set([...known, ...records, ...discovered.keys()])];
  function nextPhase() {
    const kind = phases[phases.indexOf(job?.kind) + 1];
    if (kind === "check") launch(kind, { stage: jobs.stage });
    if (kind === "preflight") launch(kind, { stage: jobs.stage });
    if (kind === "publish" && window.confirm(t("confirmKnowledge"))) launch(kind, { stage: jobs.stage, preflight: jobs.preflight });
  }

  return <details className="knowledge-sources">
    <summary>{t("importKnowledge")}</summary>
    <div className="command-row">
      <button onClick={() => request(t("importKnowledge"), async () => setManifest(await operate("sources", {})))}>{t("importSources")}</button>
      <button onClick={() => browse(false)}>{t("discoverRecords")}</button>
    </div>
    {manifest && <ul className="compact-list">{(manifest.sources || []).map(source => <li key={source.source_ref}>
      <span>{source.source_path}</span> <button onClick={() => launch("preview", { source_ref: source.source_ref, manifest: manifest.manifest_sha256 })}>{t("knowledgePhase_preview")}</button>
    </li>)}</ul>}
    {job?.kind === "preview" && job.state === "succeeded" && <button onClick={() => {
      if (window.confirm(t("confirmKnowledge"))) launch("commit", { preview: job.id });
    }}>{t("knowledgePhase_commit")} · {job.preview?.record_count}</button>}
    {job?.kind === "commit" && job.state === "succeeded" && <button onClick={() => browse(false)}>{t("discoverRecords")}</button>}
    {!!options.length && <details><summary>{t("scopeRecords")} · {records.length}</summary>
      {options.map(id => <label key={id} className="check-row" title={id}>
        <input type="checkbox" checked={records.includes(id)} onChange={event => {
          setLimit(null);
          if (event.target.checked && records.length >= 16) { setLimit(t("scopeLimit")); return; }
          setRecords(current => event.target.checked ? [...current, id] : current.filter(value => value !== id));
        }} />{discovered.get(id) || id.slice(-12)}
      </label>)}
      {listing?.next_cursor && <button onClick={() => browse(true)}>{t("moreRecords")}</button>}
      {limit && <p className="error" role="alert">{limit}</p>}
      <button disabled={!records.length || records.length > 16} onClick={() => launch("stage", {
        record_ids: records, if_snapshot: scope.snapshot_id,
      })}>{t("knowledgePhase_stage")}</button>
    </details>}
    {job && <div className="result" role="status">
      <strong>{t("knowledgePhase_" + job.kind)} · {job.state || job.status}</strong>
      <button onClick={poll}>{t("refreshScope")}</button>
      {phases.includes(job.kind) && job.kind !== "publish" && job.state === "succeeded" &&
        <button onClick={nextPhase}>{t("knowledgePhase_" + phases[phases.indexOf(job.kind) + 1])}</button>}
      {job.kind === "publish" && job.state === "succeeded" && <form className="form" onSubmit={event => {
        event.preventDefault();
        const data = new FormData(event.currentTarget);
        if (!window.confirm(t("confirmKnowledge"))) return;
        request(t("activateSnapshot"), async () => {
          await operate("activate", { stage: jobs.stage, publication: jobs.publish, if_snapshot: scope.snapshot_id,
            record_ids: records, label: data.get("label").trim(), topic: data.get("topic"),
          });
          setJob(null);
          await refresh();
        });
      }}>
        <label>{t("sourceGroup")}<input name="label" required maxLength={80} /></label>
        <label>{t("sourceTopic")}<select name="topic">
          {["project", "inputs", "components", "training", "method"].map(topic => <option key={topic}>{topic}</option>)}
        </select></label>
        <button className="primary">{t("activateSnapshot")}</button>
      </form>}
      <details><summary>{t("details")}</summary><pre className="technical-result">{JSON.stringify(job, null, 2)}</pre></details>
    </div>}
  </details>;
}
