import React, { useEffect, useState } from "react";
import { workspace } from "./api";

const variants = operation => workspace({ action: "variants", operation });
const pairs = report => ({
  ...(report?.data?.graph_metrics || {}),
  ...(report?.data?.mean_losses || {}),
  ...(report?.data?.mean_metrics || {}),
  ...(report?.data?.heldout_evaluation?.metrics || {}),
});
const numberValue = metric => Number.isFinite(metric?.value ?? metric) ? metric?.value ?? metric : null;

function Measurements({ comparison, graph, locate, t }) {
  const left = pairs(comparison.baseline), right = pairs(comparison.candidate);
  const names = [...new Set([...Object.keys(left), ...Object.keys(right)])];
  return <section className="variant-measurements">
    <p role="status">{t(comparison.matched ? "matchedInputs" : "variantCheckFailed")}</p>
    {[comparison.baseline, comparison.candidate].map((report, index) =>
      report?.diagnostics?.map(diagnostic => <div key={index + diagnostic.code} className="review-line">
        <span>{diagnostic.message}</span>
        {graph.nodes.some(node => node.id === report.data?.possible_node_id) &&
          <button type="button" onClick={() => locate(report.data.possible_node_id)}>{t("locateNode")}</button>}
      </div>))}
    {names.length > 0 && <table>
      <thead><tr><th>{t("metric")}</th><th>{t("baseline")}</th><th>{t("candidate")}</th><th>Δ</th></tr></thead>
      <tbody>{names.map(name => {
        const before = numberValue(left[name]), after = numberValue(right[name]);
        return <tr key={name}><td>{name}</td><td>{before ?? "—"}</td><td>{after ?? "—"}</td>
          <td>{before === null || after === null ? "—" : Number((after - before).toPrecision(5))}</td></tr>;
      })}</tbody>
    </table>}
    {comparison.gate && <p>{t(comparison.gate_ready ? "passedGate" : "heldGate")}</p>}
  </section>;
}

export function VariantPanel({ state, initialOperations, node, capture, request, notify, finish, locate, t }) {
  const [records, setRecords] = useState([]);
  const [selected, setSelected] = useState(null);
  const [review, setReview] = useState(null);
  const def = state.graph.definitions.find(row => row.id === node?.definition);
  useEffect(() => { variants({ kind: "list" }).then(result => setRecords(result.variants)).catch(notify); }, []);
  const record = records.find(row => row.id === selected);
  const stale = record?.base !== state.revision;
  const comparison = record?.comparison;
  const canApply = !stale && comparison?.matched && (!comparison.gate || comparison.gate_ready);

  function save(event) {
    event.preventDefault();
    const values = new FormData(event.currentTarget);
    request(t("saveVariant"), async () => {
      const operations = initialOperations || [{
        action: "update_definition", id: def.id,
        changes: { params: { ...def.params, [values.get("parameter")]: JSON.parse(values.get("value")) } },
      }];
      const result = await variants({ kind: "save", base: state.revision, title: values.get("title"), operations });
      setRecords(previous => [...previous.filter(row => row.id !== result.variant.id), result.variant]);
      setSelected(result.variant.id);
    });
  }

  function measure(event) {
    event.preventDefault();
    if (!capture || !window.confirm(t("trust"))) return;
    const values = new FormData(event.currentTarget);
    const metric = values.get("metric").trim();
    const holdout = metric ? {
      metric, direction: values.get("direction"), minimum_gain: Number(values.get("minimum") || 0),
    } : null;
    request(t("compareVariant"), async () => {
      const result = await variants({ kind: "measure", id: selected, capture, holdout });
      setRecords(previous => previous.map(row => row.id === selected ? { ...row, comparison: result.comparison } : row));
      setReview(null);
    });
  }

  return <div className="variant-panel">
    {(initialOperations || Object.keys(def?.params || {}).length > 0) && <form className="form" onSubmit={save}>
      <label>{t("variantTitle")}<input name="title" required maxLength="100" /></label>
      {!initialOperations && <div className="field-row">
        <label>{t("parameters")}<select name="parameter" aria-label={t("parameters")}>
          {Object.keys(def.params).map(key => <option key={key}>{key}</option>)}
        </select></label>
        <label>{t("variantValue")}<input name="value" required placeholder="JSON" /></label>
      </div>}
      <button>{t("saveVariant")}</button>
    </form>}
    {records.length > 0 && <label className="form">{t("variants")}<select value={selected || ""} onChange={event => {
      setSelected(event.target.value || null); setReview(null);
    }}>
      <option value="">{t("choose")}</option>{records.map(row => <option key={row.id} value={row.id}>{row.title}</option>)}
    </select></label>}
    {record && <>
      <ol className="compact-list">{record.operations.map((op, i) => <li key={i}>
        <code>{op.id || op.node?.id || op.action}</code> {op.changes?.params && JSON.stringify(op.changes.params)}
        {(op.node?.id || op.id) && state.graph.nodes.some(node => node.id === (op.node?.id || op.id)) &&
          <button onClick={() => locate(op.node?.id || op.id)}>{t("locateNode")}</button>}
      </li>)}</ol>
      {stale && <p role="alert" className="error">{t("candidateStale")}</p>}
      {!capture && <p>{t("captureBeforeExperiment")}</p>}
      <form className="form" onSubmit={measure}>
        <details><summary>{t("independentGate")}</summary>
          <div className="form port-loss">
            <label>{t("metric")}<input name="metric" placeholder="accuracy" /></label>
            <div className="field-row">
              <label>{t("experimentDirection")}<select name="direction"><option value="higher">{t("higher")}</option>
                <option value="lower">{t("lower")}</option></select></label>
              <label>{t("minThreshold")}<input name="minimum" type="number" min="0" step="any" /></label>
            </div>
          </div>
        </details>
        <button disabled={!capture || stale}>{t("compareVariant")}</button>
      </form>
      {comparison && <Measurements comparison={comparison} graph={state.graph} locate={locate} t={t} />}
      {!review && <button className="primary" disabled={!canApply} onClick={() => setReview(record.id)}>{t("reviewVariant")}</button>}
      {review === record.id && <div className="delivery-review">
        <p>{record.title} · {record.operations.length} {t("links")}</p>
        <button className="primary" disabled={!canApply} onClick={() => request(t("apply"), async () => {
          const outcome = await variants({ kind: "apply", id: record.id, request_id: crypto.randomUUID() });
          finish(outcome.view);
        })}>{t("apply")}</button>
      </div>}
    </>}
  </div>;
}
