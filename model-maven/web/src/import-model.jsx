import React, { useEffect, useState } from "react";
import { workspace } from "./api";

export function ImportModel({ state, request, apply, trust, t }) {
  const [defaults, setDefaults] = useState(null);
  const [plan, setPlan] = useState(null);
  const [error, setError] = useState("");
  useEffect(() => {
    workspace({ action: "import_defaults" }).then(setDefaults).catch(error => setError(error.message));
  }, []);
  return <div className="form">
    <p>{t("importScope")}</p>
    {error && <p className="error" role="alert">{error}</p>}
    {defaults && <form className="form" onChange={() => setPlan(null)} onSubmit={event => {
      event.preventDefault();
      const fields = new FormData(event.currentTarget);
      const revision = state.revision;
      let inputs;
      try {
        inputs = { factory: fields.get("factory").trim(), batch: fields.get("batch").trim(),
          arguments: JSON.parse(fields.get("arguments") || "{}"), batch_arguments: JSON.parse(fields.get("batchArguments") || "{}") };
      } catch (failure) { setError(failure.message); return; }
      setError("");
      if (trust()) request(t("previewImport"), async () => {
        try {
          setPlan({ ...await workspace({ action: "preview_import", base: revision, inputs }), revision });
        } catch (failure) {
          setError(failure.message);
        }
      });
    }}>
      <label>{t("modelFactory")}<input required name="factory" defaultValue={defaults.factory || ""} placeholder="model:build" /></label>
      <label>{t("dataFactory")}<input required name="batch" defaultValue={defaults.batch || ""} placeholder="data:batch" /></label>
      <details><summary>{t("parameters")}</summary>
        <label>{t("modelFactory")}<textarea name="arguments" rows={2} defaultValue={JSON.stringify(defaults.arguments || {})} /></label>
        <label>{t("dataFactory")}<textarea name="batchArguments" rows={2} defaultValue={JSON.stringify(defaults.batch_arguments || {})} /></label>
      </details>
      <button className="primary">{t("previewImport")}</button>
    </form>}
    {plan && <section className="form import-review">
      <h3>{t("observedCalls")}</h3>
      <p>{t(plan.eligible ? "importMatched" : "comparisonUnavailable")}</p>
      <div className="import-interface">
        {[["inputs", plan.proof.positional], ["outputs", plan.proof.output_style === "sequence"]].map(([side, ordered]) =>
          <div key={side}><h4>{t(side)}</h4><ol className="compact-list">{(plan.proof[side] || []).map((port, index) =>
            <li key={port}>{ordered && <span>{t("position")} {index + 1} → </span>}<code>{port}</code></li>)}</ol></div>)}
      </div>
      <ImportedCalls params={plan.graph.definitions[0].params} t={t} />
      {plan.proof.diagnostics?.map(issue => <p className="error" role="alert" key={issue.code}>{issue.message}</p>)}
      {plan.revision !== state.revision && <p className="error">{t("stale")}</p>}
      <button disabled={!plan.eligible || plan.revision !== state.revision} onClick={() => {
        const node = plan.graph.nodes.find(node => node.definition === "original").id;
        apply({ action: "import_model", base: plan.revision, plan: plan.id, request_id: crypto.randomUUID() }, node);
      }}>{t("openImportedDraft")}</button>
    </section>}
  </div>;
}

export function ImportedCalls({ params, openSource, change, t }) {
  const { replacements, observed } = params;
  const names = new Map(observed.calls.map(call => [call.id, call.path + " #" + call.index]));
  return <div className="form imported-calls">
    <p>{t("opaqueModel")}</p>
    {observed.truncated && <p className="inline-warning">{t("observedTruncated")}</p>}
    <ol className="compact-list">
      {observed.calls.map(call => <li key={call.id}>
        <strong>{names.get(call.id)}</strong>
        {call.aliases?.length > 1 && <p>{call.aliases.join(" / ")}</p>}
        {call.links?.flatMap(link => (link.prior_outputs || []).map(from => <p key={link.input_path + from.invocation_id}>
          {names.get(from.invocation_id) || from.output_path} → {link.input_path}
        </p>))}
        {call.file && !call.file.startsWith("@") && call.line && openSource &&
          <button onClick={() => openSource(call.file, call.line)}>{t("source")} · {call.file}:{call.line}</button>}
      </li>)}
    </ol>
    {replacements.map((row, index) => <div className="form" key={row.paths[0]}>
      <h3>{row.paths.join(" / ")}</h3>
      {row.file && openSource && <button onClick={() => openSource(row.file, row.line)}>{t("source")} · {row.file}:{row.line}</button>}
      {change && Object.keys(row.params).length > 0 && <form className="form" key={JSON.stringify(row.params)} onSubmit={event => {
        event.preventDefault();
        try {
          const updated = Object.fromEntries(Array.from(new FormData(event.currentTarget), ([name, value]) => [name.slice(row.paths[0].length + 1), JSON.parse(value)]));
          change({ ...params, replacements: replacements.map((entry, position) => position === index ? { ...entry, params: updated } : entry) });
        } catch (error) { change(null, error); }
      }}>
        {Object.entries(row.params).map(([key, value]) => <label key={key}>{key}<input name={row.paths[0] + ":" + key}
          data-parameter={key} defaultValue={JSON.stringify(value)} required /></label>)}
        <button>{t("apply")}</button>
      </form>}
    </div>)}
  </div>;
}

export function ImportComparison({ base, node, capture, trust, request, t }) {
  const [comparison, setComparison] = useState(null);
  return <section className="form import-comparison">
    <button onClick={() => {
      if (trust()) request(t("compareOriginal"), async () => setComparison(await workspace({
        action: "compare_import", base, node, capture,
      })));
    }}>{t("compareOriginal")}</button>
    {comparison && <div className="result">
      <p role="status">{t(comparison.matched ? "sameBatchVerified" : "comparisonUnavailable")}</p>
      {comparison.measurements.map(row => <div className="review-line" key={row.port}>
        <strong>{row.port}</strong> · {row.original_mean ?? "—"} → {row.candidate_mean ?? "—"}
        <p>{t(row.same_values === null ? "comparisonUnavailable" : row.same_values ? "outputUnchanged" : "outputChanged")}</p>
      </div>)}
      {comparison.diagnostics.flat().map((issue, index) => <p role="alert" className="error" key={index}>{issue.message}</p>)}
    </div>}
  </section>;
}
