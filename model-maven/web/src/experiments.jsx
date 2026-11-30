import React, { useEffect, useState } from "react";
import { workspace } from "./api";

export function ExperimentPanel({ graph, state, capture, initialKind, recommendedResult, investigate, request, t }) {
  const [kind, setKind] = useState(initialKind);
  const [result, setResult] = useState(null);
  const [prediction, setPrediction] = useState(false);
  const [candidate, setCandidate] = useState("");
  const [history, setHistory] = useState([]);
  const [comparison, setComparison] = useState(null);
  const [compareError, setCompareError] = useState("");
  const contracts = (graph.contracts || []).filter(item => item.rule.kind === "masked_padding");
  const refresh = () => workspace({ action: "experiment_history" }).then(data => setHistory(data.experiments));
  useEffect(() => { refresh().catch(error => setCompareError(error.message)); }, []);
  useEffect(() => { if (recommendedResult) setResult(recommendedResult); }, [recommendedResult]);
  const completed = history.filter(row => row.status === "success" && row.check.kind === "holdout");
  const parameterOptions = graph.definitions.flatMap(definition => Object.entries(definition.params || {}).map(([name, value]) => ({
    key: JSON.stringify([definition.id, name]), name: definition.id + "." + name, value,
  })));
  const modified = parameterOptions.find(option => option.key === candidate);
  function run(event) {
    event.preventDefault();
    const data = new FormData(event.currentTarget);
    const check = kind === "mechanism"
      ? { kind, updates: Number(data.get("updates")), definitions: data.getAll("definitions") }
      : kind === "holdout" ? { kind, split: data.get("split") }
        : { kind, contract: data.get("contract") };
    const plan = prediction ? {
      hypothesis: data.get("hypothesis"), decision: data.get("decision"),
      resource_axis: t("steps"), heldout_metric: data.get("metric"), independent_group: data.get("group"),
      predictions: [{ signal: data.get("metric"), pointer: data.get("metricPath"), relation: "at_least", threshold: Number(data.get("threshold")) }],
      falsifiers: [{ signal: data.get("metric"), pointer: data.get("metricPath"), relation: "less", threshold: Number(data.get("threshold")) }],
    } : null;
    if (!window.confirm(t("trust"))) return;
    request(t("measureExperiment"), async () => {
      try {
        const operations = [];
        if (modified) {
          const [definition, name] = JSON.parse(modified.key);
          const value = JSON.parse(data.get("candidateValue"));
          if (typeof value !== typeof modified.value) throw new Error(t("parameterType"));
          operations.push({ action: "set_parameter", definition, name, value });
        }
        setResult(await workspace({ action: "measure_experiment", base: state.revision, capture, check, plan, operations }));
      } catch (error) {
        setResult({ ...(error.report?.data || {}), error: error.message });
      }
      await refresh();
    });
  }

  return <section className="stage-card">
    <h2>{t("experiments")}</h2>
    {!capture && <p>{t("captureBeforeExperiment")}</p>}
    <form className="form" onSubmit={run}>
      <label>{t("experimentCheck")}<select value={kind} onChange={event => setKind(event.target.value)}>
        <option value="mechanism">{t("check_mechanism")}</option>
        <option value="holdout">{t("check_heldout")}</option>
        <option value="padding_contract" disabled={!contracts.length}>{t("check_invariance")}</option>
      </select></label>
      {kind === "mechanism" && <>
        <label>{t("component")}<select multiple name="definitions" required size={Math.min(6, Math.max(2, graph.definitions.length))}>
          {graph.definitions.map(def => <option key={def.id}>{def.id}</option>)}
        </select></label>
        <label>{t("steps")}<input name="updates" type="number" min="2" max="5" required /></label>
      </>}
      {kind === "holdout" && <label>{t("split")}<select name="split"><option>val</option><option>test</option></select></label>}
      {kind === "padding_contract" && <label>{t("protected")}<select name="contract" required>{contracts.map(item =>
        <option key={item.id}>{item.id}</option>)}</select></label>}
      <label>{t("candidateParameter")}<select value={candidate} onChange={event => setCandidate(event.target.value)}>
        <option value="">{t("baselineParameters")}</option>
        {parameterOptions.map(option => <option key={option.key} value={option.key}>{option.name}</option>)}
      </select></label>
      {modified && <label>{modified.name}<input key={modified.key} name="candidateValue" defaultValue={JSON.stringify(modified.value)} required /></label>}
      <label className="check-row"><input type="checkbox" checked={prediction} onChange={event => setPrediction(event.target.checked)} />{t("predict")}</label>
      {prediction && <>
        <label>{t("hypothesis")}<input name="hypothesis" maxLength="420" required /></label>
        <label>{t("intent")}<input name="decision" maxLength="280" required /></label>
        <label>{t("independentGroup")}<input name="group" required /></label>
        <label>{t("metric")}<input name="metric" required /></label>
        <div className="field-row">
          <label>{t("observedMetric")}<input name="metricPath" placeholder="/heldout_evaluation/metrics/prediction~1mse" required /></label>
          <label>{t("minThreshold")}<input name="threshold" type="number" step="any" required /></label>
        </div>
      </>}
      <button className="primary" disabled={!capture}>{t("measureExperiment")}</button>
    </form>
    {result && <div className="result">
      {result.error && <p className="error" role="alert">{result.error}</p>}
      {result.input_digest && <code>{result.input_digest.slice(0, 12)}</code>}
      {result.optimizer_updates !== undefined && <p>{t("trial")} · {result.optimizer_updates}</p>}
      {result.initialization_seed_decimal != null && <p>{t("experimentSeed")} · {result.initialization_seed_decimal}</p>}
      {result.mechanism_signals?.map(row => <div className="review-line" key={row.definition + ":" + row.parameter}>
        <strong>{row.definition}.{row.parameter}</strong> · {row.finding}
        {row.activation_intervention?.forward_changed !== undefined && <p>{t("activationIntervention")} · {String(row.activation_intervention.forward_changed)}</p>}
        {row.next && <p>{row.next}</p>}
      </div>)}
      {result.heldout_evaluation?.metrics && <dl className="metrics">
        {Object.entries(result.heldout_evaluation.metrics).map(([name, value]) => <div key={name}><dt>{name}</dt><dd>{value}</dd></div>)}
      </dl>}
      {result.invariance && <p>{t("check_invariance")} · {result.invariance.status}</p>}
      {result.prediction_result?.status && <p>{t("predict")} · {result.prediction_result.status}</p>}
    </div>}
    {history.some(row => row.base === state.revision) && <details>
      <summary>{t("investigateMeasurements")}</summary>
      {history.filter(row => row.base === state.revision).map(row => {
        const check = t({ mechanism: "check_mechanism", holdout: "check_heldout", padding_contract: "check_invariance" }[row.check.kind] || row.check.kind);
        const label = [check, row.check.split, row.candidate ? t("candidate") : t("baseline"), row.status, row.id.slice(0, 7)].filter(Boolean).join(" · ");
        return <button key={row.id} onClick={() => investigate(row, t("measurementQuestion") + " " + label)}>{label}</button>;
      })}
    </details>}
    {completed.length >= 2 && <details>
      <summary>{t("compareHoldouts")}</summary>
      <form className="form" onSubmit={event => {
        event.preventDefault();
        const data = new FormData(event.currentTarget);
        request(t("compareHoldouts"), async () => setComparison(await workspace({ action: "compare_experiments",
          baseline: data.get("baseline"), candidate: data.get("candidate"), metric: data.get("metric"),
          direction: data.get("direction"), minimum_gain: Number(data.get("minimum_gain")),
        })));
      }}>
        {["baseline", "candidate"].map(arm => <label key={arm}>{t(arm)}<select name={arm} required defaultValue="">
          <option value="">{t("choose")}</option>
          {completed.map(row => <option key={row.id} value={row.id}>
            {row.check.split} · {row.candidate ? t("candidate") : t("baseline")} · {row.id.slice(0, 7)}
          </option>)}
        </select></label>)}
        <label>{t("metric")}<select name="metric" required>
          {[...new Set(completed.flatMap(row => Object.keys(row.metrics || {})))].map(metric => <option key={metric}>{metric}</option>)}
        </select></label>
        <label>{t("experimentDirection")}<select name="direction">
          <option value="higher">{t("higher")}</option><option value="lower">{t("lower")}</option>
        </select></label>
        <label>{t("minThreshold")}<input type="number" step="any" min="0" name="minimum_gain" required /></label>
        <button>{t("compareHoldouts")}</button>
      </form>
      {comparison && <p role="status">{t("promotion")} · {comparison.decision} · {comparison.verdict?.status}</p>}
    </details>}
    {compareError && <p className="error" role="alert">{compareError}</p>}
  </section>;
}
