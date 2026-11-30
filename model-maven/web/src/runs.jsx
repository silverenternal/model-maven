import React, { useEffect, useState } from "react";
import { workspace } from "./api";

const training = operation => workspace({ action: "training", operation });
const active = value => ["running", "stopping", "pending"].includes(value);

function MetricSeries({ progress, t }) {
  const rows = progress.filter(row => Number.isFinite(row.loss) && Number.isFinite(row.step));
  if (rows.length < 2) return null;
  const low = Math.min(...rows.map(row => row.loss));
  const high = Math.max(...rows.map(row => row.loss));
  const range = Math.max(1e-9, high - low);
  return <section className="run-metrics">
    <h3>{t("loss")}</h3>
    <div className="loss-bars" aria-label={t("loss")} role="img">
      {rows.slice(-48).map((row, index) => <div key={index} title={row.step + " · " + row.loss}
        style={{ height: (9 + 80 * (row.loss - low) / range) + "%" }} />)}
    </div>
    <p>{t("loss")} · {rows.at(-1).loss.toPrecision(5)}</p>
  </section>;
}

export function RunsPanel({ state, request, notify, openActions, capture, t }) {
  const [runs, setRuns] = useState([]);
  const [review, setReview] = useState(null);
  const [create, setCreate] = useState(false);
  const [selected, setSelected] = useState(() => new URLSearchParams(location.search).get("run"));
  const [details, setDetails] = useState(null);
  const [progress, setProgress] = useState([]);
  const [result, setResult] = useState(null);
  const [other, setOther] = useState("");
  const load = () => workspace({ action: "runs" }).then(value => setRuns(value.runs || []));
  useEffect(() => { load().catch(notify); }, []);
  useEffect(() => {
    if (!selected) return;
    let actual = true;
    let timer;
    const inspect = async () => {
      try {
        const [detail, report] = await Promise.all([
          training({ kind: "inspect", run: selected }), training({ kind: "poll", run: selected }),
        ]);
        if (!actual) return;
        setDetails(detail);
        setProgress(report.progress || []);
        if (active(detail.record?.status)) timer = setTimeout(inspect, 950);
        else await load();
      } catch (error) { if (actual) notify(error); }
    };
    inspect();
    return () => { actual = false; clearTimeout(timer); };
  }, [selected]);

  function choose(id) {
    if (id === selected) return;
    setDetails(null); setProgress([]); setResult(null);
    const url = new URL(location.href);
    if (id) url.searchParams.set("run", id);
    else url.searchParams.delete("run");
    history.replaceState(null, "", url);
    setSelected(id);
  }

  function runMenu(event, item) {
    const title = item.name || item.id;
    openActions?.(event, { title, commands: [
      { id: "open", label: t("details"), perform: () => choose(item.id) },
      { id: "link", label: t("copyRunLink"), perform: () => request(t("copyRunLink"), () => {
        const url = new URL(location.href);
        url.searchParams.set("run", item.id);
        url.searchParams.set("view", "runs");
        return navigator.clipboard.writeText(url.href);
      }) },
      ...(active(item.status) ? [{ id: "stop", group: "remove", label: t("stopRun"), perform: () => {
        if (!window.confirm(t("stopAtCheckpoint"))) return;
        request(t("stopRun"), async () => { await training({ kind: "stop", run: item.id }); await load(); choose(item.id); });
      } }] : []),
    ] });
  }

  function prepare(event) {
    event.preventDefault();
    const fields = new FormData(event.currentTarget);
    const settings = {
      name: fields.get("name").trim() || null, steps: Number(fields.get("steps")),
      checkpoint_every: Number(fields.get("checkpoint")), request_id: crypto.randomUUID(),
      supervision: fields.get("supervision") === "on",
    };
    request(t("reviewTraining"), async () => {
      const prepared = await training({ kind: "prepare", settings });
      setReview({ ...prepared, settings });
    });
  }

  const checkpoint = details?.checkpoint?.sha256;
  const record = details?.record;
  const step = progress.at(-1)?.step ?? details?.checkpoint?.completed_steps ?? 0;
  const total = progress.at(-1)?.total ?? record?.requested_steps;

  return <div className="stage-layout">
    <section className="stage-card">
      <header className="section-tools">
        <h2>{t("runs")}</h2>
        {state.saved_revision !== "absent" && <button className="primary" aria-expanded={create}
          onClick={() => { setCreate(!create); setReview(null); }}>{t("newRun")}</button>}
      </header>
      {runs.length ? <ul className="run-list">{runs.map(item => <li key={item.id}>
        <button aria-pressed={item.id === selected} onClick={() => choose(item.id)} onContextMenu={event => runMenu(event, item)}
          onKeyDown={event => { if (event.key === "ContextMenu" || (event.shiftKey && event.key === "F10")) runMenu(event, item); }}>
          {item.name || item.id}<span>{item.status}</span></button>
        <button className="list-more" aria-haspopup="menu" aria-label={t("moreActions")} onClick={event => runMenu(event, item)}>···</button>
      </li>)}</ul> : <p>{t("noRuns")}</p>}
      <button onClick={() => request(t("runs"), load)}>{t("refreshRuns")}</button>
      {state.saved_revision === "absent" ? <p>{t("deliverFirst")}</p> : create && <>
        <form className="form" onSubmit={prepare} onChange={() => setReview(null)}>
          <label>{t("runName")}<input name="name" /></label>
          <div className="field-row">
            <label>{t("steps")}<input name="steps" type="number" required min="1" max="1000000" /></label>
            <label>{t("checkpointEvery")}<input name="checkpoint" type="number" required min="1" max="1000000" /></label>
          </div>
          <label className="check-row"><input type="checkbox" name="supervision" />{t("applySupervision")}</label>
          <button className="primary">{t("reviewTraining")}</button>
        </form>
        {review && <div className="delivery-review">
          <dl className="facts"><dt>{t("model")}</dt><dd>{review.plan.model}</dd><dt>{t("dataFactory")}</dt><dd>{review.plan.batch}</dd>
            <dt>{t("steps")}</dt><dd>{review.settings.steps}</dd><dt>{t("checkpointEvery")}</dt><dd>{review.settings.checkpoint_every}</dd>
          </dl>
          <button className="primary" onClick={() => {
            if (!window.confirm(t("trust"))) return;
            request(t("startTraining"), async () => {
              const output = await training({ kind: "start", settings: review.settings, revision: review.plan_revision });
              setReview(null);
              setCreate(false);
              await load();
              if (output.run_id) choose(output.run_id);
            });
          }}>{t("startTraining")}</button>
        </div>}
      </>}
    </section>
    {record && <section className="stage-card">
      <h2>{record.name || selected}</h2>
      <p role="status">{t("runStatus")} · {record.status}</p>
      {total !== undefined && <div>
        <p>{t("steps")} · {step}{total ? " / " + total : ""}</p>
        {total && <progress value={step} max={total} aria-label={t("steps")} />}
      </div>}
      <MetricSeries progress={progress} t={t} />
      {active(record.status) && <button className="danger" onClick={() => {
        if (!window.confirm(t("stopAtCheckpoint"))) return;
        request(t("stopRun"), async () => {
          await training({ kind: "stop", run: selected });
          const detail = await training({ kind: "inspect", run: selected });
          setDetails(detail);
        });
      }}>{t("stopRun")}</button>}
      {checkpoint && !active(record.status) && <details>
        <summary>{t("checkpointActions")}</summary>
        <div className="run-actions">
          <form className="form" onSubmit={event => {
            event.preventDefault();
            const fields = new FormData(event.currentTarget);
            if (!window.confirm(t("trust"))) return;
            request(t("resumeRun"), async () => {
              const output = await training({ kind: "resume", run: selected, checkpoint,
                additional_steps: Number(fields.get("count")), request_id: crypto.randomUUID(),
                allow_state_reset: fields.get("state_reset") === "on" });
              await load();
              if (output.run_id) choose(output.run_id);
            });
          }}>
            <label>{t("additionalSteps")}<input name="count" type="number" min="1" max="1000000" required /></label>
            <label className="check-row"><input name="state_reset" type="checkbox" />{t("stateReset")}</label>
            <button>{t("resumeRun")}</button>
          </form>
          <form className="form" onSubmit={event => {
            event.preventDefault();
            const fields = new FormData(event.currentTarget);
            if (!window.confirm(t("trust"))) return;
            request(t("evaluateRun"), async () => setResult(await training({
              kind: "evaluate", run: selected, checkpoint, evaluator: fields.get("evaluator").trim(),
              data: fields.get("data").trim(), split: fields.get("split").trim(), samples: Number(fields.get("samples")),
            })));
          }}>
            <label>{t("evaluator")}<input name="evaluator" required placeholder="project:evaluate" /></label>
            <label>{t("dataFactory")}<input name="data" required placeholder="dataset:validation" /></label>
            <div className="field-row"><label>{t("split")}<input name="split" required /></label>
              <label>{t("samples")}<input name="samples" required type="number" min="1" max="1000000" /></label></div>
            <button>{t("evaluateRun")}</button>
          </form>
          <form className="form" onSubmit={event => {
            event.preventDefault();
            const fields = new FormData(event.currentTarget);
            const sample = fields.get("sample") === "on" ? capture : null;
            if (sample && !window.confirm(t("confirmInferenceSample"))) return;
            request(t("exportRun"), async () => setResult(await training({
              kind: "export", run: selected, checkpoint, destination: fields.get("destination").trim(), sample,
            })));
          }}>
            <label>{t("exportName")}<input name="destination" required /></label>
            {capture && <label className="check-row"><input name="sample" type="checkbox" />{t("includeInferenceSample")}</label>}
            <button>{t("exportRun")}</button>
          </form>
        </div>
      </details>}
      <label className="form">{t("compare")}<select value={other} onChange={event => setOther(event.target.value)}>
        <option value="">{t("choose")}</option>
        {runs.filter(item => item.id !== selected).map(item => <option key={item.id} value={item.id}>{item.name || item.id}</option>)}
      </select></label>
      <button disabled={!other} onClick={() => request(t("compare"), async () => setResult(await training({
        kind: "compare", left: selected, right: other,
      })))}>{t("compare")}</button>
      {result && <div className="result">
        {result.path && <p><strong>{t("exportRun")}</strong> · <code>{result.path}</code></p>}
        {result.inference && <div className="delivery-review" role={result.inference.status === "passed" ? "status" : "alert"}>
          <strong>{t(result.inference.status === "passed" ? "inferenceVerified" : "inferenceFailed")}</strong>
          {result.inference.diagnostic ? <p className="error">{result.inference.diagnostic}</p> : <code>python verify_inference.py</code>}
        </div>}
        {result.metrics && <dl className="metrics">{Object.entries(result.metrics).map(([key, value]) =>
          <div key={key}><dt>{key}</dt><dd>{String(value)}</dd></div>)}</dl>}
        {result.sample_count != null && <p>{t("samples")} · {result.sample_count}</p>}
        <details><summary>{t("details")}</summary><pre className="technical-result">{JSON.stringify(result, null, 2)}</pre></details>
      </div>}
    </section>}
  </div>;
}
