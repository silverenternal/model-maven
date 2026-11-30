import React, { useEffect, useState } from "react";
import { workspace } from "./api";

const history = operation => workspace({ action: "model_history", operation });

export function HistoryPanel({ state, capture, request, apply, openRun, trust, t }) {
  const [points, setPoints] = useState([]);
  const [preview, setPreview] = useState(null);
  const [comparison, setComparison] = useState(null);
  const [error, setError] = useState("");
  const [name, setName] = useState("");
  const load = async () => setPoints((await history({ kind: "list" })).points || []);
  useEffect(() => { load().catch(error => setError(error.message)); }, []);
  function review(id) {
    request(t("restorePreview"), async () => {
      setComparison(null);
      setPreview(await history({ kind: "preview", point: id, base: state.revision }));
    });
  }
  return <div className="version-history">
    <form className="form" onSubmit={event => {
      event.preventDefault();
      request(t("saveVersion"), async () => {
        await history({ kind: "save", base: state.revision, name });
        setName(""); await load();
      });
    }}>
      <label>{t("versionName")}<input required maxLength={160} value={name} onChange={event => setName(event.target.value)} /></label>
      <button>{t("saveVersion")}</button>
    </form>
    {error && <p className="error" role="alert">{error}</p>}
    <ul className="binding-list">
      {points.map(point => <li key={point.id}>
        <button onClick={() => review(point.id)}><strong>{point.name}</strong>
          <time dateTime={new Date(point.saved_at_ms).toISOString()}>{new Date(point.saved_at_ms).toLocaleString()}</time>
        </button>
        {point.has_evidence && !point.evidence_current && <p className="inline-warning">{t("sourceChanged")}</p>}
        {point.runs?.length > 0 && <div className="command-row related-runs">{point.runs.map(run =>
          <button key={run.id} onClick={() => openRun(run.id)}>{run.name || run.id} · {t(run.status)}</button>
        )}</div>}
      </li>)}
    </ul>
    <ExperimentStudy points={points} state={state} capture={capture} request={request}
      apply={apply} openRun={openRun} trust={trust} t={t} />
    {preview && <section className="form version-preview">
      <h3>{preview.name}</h3>
      <p>{preview.node_count} {t("nodes")}</p>
      {preview.changed.length > 0 && <ul className="compact-list">{preview.changed.map(area => <li key={area}>{t(area)}</li>)}</ul>}
      {preview.base !== state.revision && <p className="inline-warning">{t("stale")}</p>}
      <div className="command-row">
        <button disabled={!capture || preview.base !== state.revision} onClick={() => {
          if (trust()) request(t("compareRun"), async () => setComparison(await history({
            kind: "compare", point: preview.id, base: preview.base, capture,
          })));
        }}>{t("compareSameBatch")}</button>
        <button className="primary" disabled={preview.same_graph || preview.base !== state.revision}
          onClick={() => apply({ action: "model_history", operation: { kind: "fork", base: preview.base, point: preview.id, request_id: crypto.randomUUID() } })}>
          {t("forkVersion")}</button>
      </div>
      {comparison && <section className="result">
        <p>{t(comparison.comparable ? "sameBatchVerified" : "comparisonUnavailable")}</p>
        {["baseline", "candidate"].map(side => <div key={side}>
          <h3>{t(side)}</h3>
          {Object.entries(comparison[side].output || {}).map(([port, observed]) =>
            <p key={port}>{port} · {String(observed.mean ?? observed.bytes_sha256?.slice(0, 12) ?? "—")}</p>)}
          {comparison[side].diagnostics?.map(issue => <p className="error" key={issue.code}>{issue.message}</p>)}
        </div>)}
      </section>}
    </section>}
  </div>;
}

function ExperimentStudy({ points, state, capture, request, apply, openRun, trust, t }) {
  const [left, setLeft] = useState("");
  const [right, setRight] = useState("");
  const [study, setStudy] = useState(null);
  const [replay, setReplay] = useState(null);
  const record = study?.record;
  const experiment = record?.experiment;
  const baseline = left || points[1]?.id || "";
  const candidate = right || points[0]?.id || "";

  function download() {
    const file = new Blob([JSON.stringify(record, null, 2) + "\n"], { type: "application/json" });
    const url = URL.createObjectURL(file);
    const link = document.createElement("a");
    link.href = url;
    link.download = "model-experiment-" + record.identity.slice(0, 12) + ".json";
    link.click();
    setTimeout(() => URL.revokeObjectURL(url), 0);
  }

  return <section className="form experiment-study">
    <h3>{t("experimentRecord")}</h3>
    {points.length > 1 && <div className="field-row">
      {[["baseline", baseline, setLeft], ["candidate", candidate, setRight]].map(([side, selected, set]) =>
        <label key={side}>{t(side)}<select aria-label={t(side)} value={selected} onChange={event => set(event.target.value)}>
          {points.map(point => <option key={point.id} value={point.id}>{point.name}</option>)}
        </select></label>)}
    </div>}
    <div className="command-row">
      <button disabled={points.length < 2 || baseline === candidate || !capture} onClick={() => {
        if (!trust()) return;
        setReplay(null);
        request(t("measureExperiment"), async () => setStudy(await history({ kind: "export_study", left: baseline, right: candidate, capture })));
      }}>{t("buildExperimentRecord")}</button>
    </div>
    <label className="form">{t("openExperimentRecord")}<input type="file" accept=".json,application/json" onChange={event => {
      const file = event.target.files[0];
      if (!file) return;
      setReplay(null);
      request(t("openExperimentRecord"), async () => {
        if (file.size > 257 * 1024) throw new Error(t("comparisonUnavailable"));
        setStudy(await history({ kind: "open_study", record: JSON.parse(await file.text()) }));
      });
    }} /></label>
    {experiment && <div className="form">
      <p>{t("observed")} · {experiment.input.digest.slice(0, 12)} · PyTorch {experiment.runtime.pytorch}</p>
      {study.issues.map(issue => <p className="inline-warning" role="status" key={issue}>{t("studyIssue_" + issue)}</p>)}
      <div className="study-comparison">
        {experiment.versions.map((version, index, versions) => {
          const otherComponents = new Map(versions[1 - index].components.map(row => [row.id, row]));
          const changed = version.components.filter(row => otherComponents.get(row.id)?.parameters !== row.parameters ||
            otherComponents.get(row.id)?.factory !== row.factory);
          return <article className="result" key={version.id}>
            <h4>{version.name}</h4>
            <p>{version.nodes} {t("nodes")} · {version.edges} {t("links")}</p>
            <p>{version.data.factory || "—"} · {version.data.split || t("allRows")}</p>
            <p>{t("optimizer")} · {version.training.optimizer || "—"}</p>
            {changed.map(row => <p key={row.id}>{row.id} · {row.factory}</p>)}
            {version.runs.map(run => <div key={run.id} className="review-line">
              <button onClick={() => openRun(run.id)}>{run.name || run.id}</button>
              <span>{t("loss")} · {run.loss ?? "—"} · {t("steps")} {run.steps ?? "—"}</span>
            </div>)}
            <button disabled={!study.available_versions.includes(version.id)}
              onClick={() => apply({ action: "model_history", operation: {
                kind: "fork", base: state.revision, point: version.id, request_id: crypto.randomUUID(),
              } })}>{t("forkVersion")}</button>
          </article>;
        })}
      </div>
      <div className="command-row">
        <button onClick={download}>{t("downloadExperimentRecord")}</button>
        <button disabled={!study.can_replay} onClick={() => {
          if (trust()) request(t("replay"), async () => setReplay(await workspace({
            action: "verify_batch", base: state.revision, capture: experiment.input.capture, trial: false,
          })));
        }}>{t("checkDraftOnExperiment")}</button>
      </div>
      {replay?.input_digest && <p role="status">{t("sameBatchVerified")} · {replay.input_digest.slice(0, 12)}</p>}
    </div>}
  </section>;
}
