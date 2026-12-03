import React, { useEffect, useState } from "react";
import { workspace } from "./api";

const training = operation => workspace({ action: "training", operation });
const active = value => ["running", "stopping", "pending"].includes(value);

const SCHEDULER_DEFAULTS = {
  "torch.optim.lr_scheduler:CosineAnnealingLR": "{\"T_max\": 50, \"eta_min\": 0.0001}",
  "torch.optim.lr_scheduler:StepLR": "{\"step_size\": 15, \"gamma\": 0.5}",
  "torch.optim.lr_scheduler:LinearLR": "{\"start_factor\": 0.2, \"total_iters\": 20}",
  "torch.optim.lr_scheduler:OneCycleLR": "{\"max_lr\": 0.01, \"total_steps\": 50}",
};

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

function SchedulerCurve({ series, t }) {
  if (!series?.length) return null;
  const values = series.map(point => typeof point === "number" ? point : Number(point.lr ?? point.learning_rate ?? point[1] ?? 0));
  const low = Math.min(...values);
  const high = Math.max(...values);
  const range = Math.max(1e-12, high - low);
  const sampled = values.length > 56
    ? Array.from({ length: 56 }, (_, idx) => values[Math.floor(idx * (values.length - 1) / 55)])
    : values;
  return <section className="run-metrics">
    <h3>{t("schedulerPreview")}</h3>
    <div className="loss-bars" aria-label={t("schedulerPreview")} role="img">
      {sampled.map((lr, index) => <div key={index} title={`#${index + 1} · lr=${lr.toPrecision(4)}`}
        style={{ height: (10 + 82 * (lr - low) / range) + "%" }} />)}
    </div>
    <p>min {low.toPrecision(4)} → max {high.toPrecision(4)} ({values.length} {t("steps")})</p>
  </section>;
}

export function RunsPanel({ state, request, notify, openActions, capture, t }) {
  const [runs, setRuns] = useState([]);
  const [review, setReview] = useState(null);
  const [migrateReview, setMigrateReview] = useState(null);
  const [create, setCreate] = useState(false);
  const [selected, setSelected] = useState(() => new URLSearchParams(location.search).get("run"));
  const [details, setDetails] = useState(null);
  const [progress, setProgress] = useState([]);
  const [result, setResult] = useState(null);
  const [other, setOther] = useState("");
  const [schedChoice, setSchedChoice] = useState("torch.optim.lr_scheduler:CosineAnnealingLR");
  const [schedParams, setSchedParams] = useState(SCHEDULER_DEFAULTS["torch.optim.lr_scheduler:CosineAnnealingLR"]);
  const [schedCurve, setSchedCurve] = useState(null);
  const [storageInfo, setStorageInfo] = useState(null);
  const [cleanPlan, setCleanPlan] = useState(null);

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
    setDetails(null); setProgress([]); setResult(null); setMigrateReview(null);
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
      { id: "rename", label: t("rename"), perform: () => {
        const nextName = window.prompt(t("runName"), item.name || item.id);
        if (!nextName || !nextName.trim()) return;
        request(t("rename"), async () => { await training({ kind: "rename", run: item.id, name: nextName.trim() }); await load(); });
      } },
      { id: "keep", label: t(item.kept ? "unkeepRun" : "keepRun"), perform: () => request(t("runs"), async () => {
        await training({ kind: "keep", run: item.id, kept: !item.kept });
        await load();
      }) },
      { id: "link", label: t("copyRunLink"), perform: () => request(t("copyRunLink"), () => {
        const url = new URL(location.href);
        url.searchParams.set("run", item.id);
        url.searchParams.set("view", "runs");
        return navigator.clipboard.writeText(url.href);
      }) },
      ...(active(item.status) ? [
        { id: "stop", group: "remove", label: t("stopRun"), perform: () => {
          if (!window.confirm(t("stopAtCheckpoint"))) return;
          request(t("stopRun"), async () => { await training({ kind: "stop", run: item.id, force: false }); await load(); choose(item.id); });
        } },
        { id: "forceStop", group: "remove", label: t("forceStopRun"), perform: () => {
          if (!window.confirm(t("forceStopRun") + "?")) return;
          request(t("forceStopRun"), async () => { await training({ kind: "stop", run: item.id, force: true }); await load(); choose(item.id); });
        } },
      ] : []),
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

  const extractCurve = probeReport => {
    const probe = probeReport?.probes?.[0]?.scheduler_preview || probeReport?.scheduler_preview;
    return probe?.learning_rates || probe?.steps || probe?.lrs || [];
  };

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
          <span>{item.name || item.id}{item.kept ? " ★" : ""}</span><span>{item.status}</span></button>
        <button className="list-more" aria-haspopup="menu" aria-label={t("moreActions")} onClick={event => runMenu(event, item)}>···</button>
      </li>)}</ul> : <p>{t("noRuns")}</p>}
      <div className="command-row">
        <button onClick={() => request(t("runs"), load)}>{t("refreshRuns")}</button>
        <button onClick={() => request(t("runStorage"), async () => setStorageInfo(await training({ kind: "storage", run: selected || null })))}>{t("runStorage")}</button>
      </div>
      {storageInfo && <div className="result">
        <details open><summary>{t("runStorage")}</summary>
          <pre className="technical-result">{JSON.stringify(storageInfo, null, 2)}</pre>
        </details>
      </div>}
      {state.saved_revision === "absent" ? <p>{t("deliverFirst")}</p> : create && <>
        <form className="form" onSubmit={prepare} onChange={() => setReview(null)}>
          <label>{t("runName")}<input name="name" /></label>
          <div className="field-row">
            <label>{t("steps")}<input name="steps" type="number" defaultValue="50" required min="1" max="1000000" /></label>
            <label>{t("checkpointEvery")}<input name="checkpoint" type="number" defaultValue="10" required min="1" max="1000000" /></label>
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

      <details className="knowledge-sources">
        <summary>{t("schedulerPreview")}</summary>
        <form className="form" onSubmit={event => {
          event.preventDefault();
          if (!window.confirm(t("trust"))) return;
          const form = new FormData(event.currentTarget);
          const scheduler = form.get("scheduler").trim();
          const library = scheduler.includes(":") ? scheduler.split(":")[0] : "torch.optim.lr_scheduler";
          request(t("schedulerPreview"), async () => {
            const params = JSON.parse(schedParams || "{}");
            const report = await training({
              kind: "scheduler_preview",
              library,
              scheduler,
              steps: Number(form.get("steps")),
              lr: Number(form.get("lr")),
              params,
            });
            setSchedCurve({ raw: report, points: extractCurve(report) });
          });
        }}>
          <label>{t("scheduler")}
            <select name="scheduler" value={schedChoice} onChange={e => {
              setSchedChoice(e.target.value);
              if (SCHEDULER_DEFAULTS[e.target.value]) setSchedParams(SCHEDULER_DEFAULTS[e.target.value]);
            }}>
              {Object.keys(SCHEDULER_DEFAULTS).map(k => <option key={k} value={k}>{k.split(":").at(-1)}</option>)}
            </select>
          </label>
          <div className="field-row">
            <label>{t("steps")}<input name="steps" type="number" defaultValue="50" min="1" max="10000" required /></label>
            <label>lr<input name="lr" type="number" step="any" defaultValue="0.005" required /></label>
          </div>
          <label>{t("parameters")}<textarea rows={2} value={schedParams} onChange={e => setSchedParams(e.target.value)} /></label>
          <button>{t("previewCurve")}</button>
        </form>
        {schedCurve && <>
          <SchedulerCurve series={schedCurve.points} t={t} />
          <details><summary>{t("details")}</summary><pre className="technical-result">{JSON.stringify(schedCurve.raw, null, 2)}</pre></details>
        </>}
      </details>

      <details className="knowledge-sources">
        <summary>{t("cleanRuns")}</summary>
        <form className="form" onSubmit={event => {
          event.preventDefault();
          const form = new FormData(event.currentTarget);
          const incCkpt = form.get("checkpoints") === "on";
          request(t("cleanRuns"), async () => {
            const res = await training({
              kind: "clean_plan",
              run: selected || null,
              include_logs: form.get("logs") === "on",
              include_progress: form.get("progress") === "on",
              include_checkpoints: incCkpt,
            });
            setCleanPlan({ ...res, releaseCheckpoints: incCkpt });
          });
        }}>
          <label className="check-row"><input type="checkbox" name="logs" defaultChecked />worker.log</label>
          <label className="check-row"><input type="checkbox" name="progress" />progress.jsonl</label>
          {selected && <label className="check-row"><input type="checkbox" name="checkpoints" />checkpoints ({selected.slice(0, 8)})</label>}
          <button>{t("previewClean")}</button>
        </form>
        {cleanPlan && <div className="result">
          <pre className="technical-result">{JSON.stringify(cleanPlan, null, 2)}</pre>
          {(cleanPlan.plan_id || cleanPlan.plan_revision) && <button className="danger" onClick={() => request(t("cleanRuns"), async () => {
            await training({
              kind: "clean_apply",
              plan: cleanPlan.plan_id || cleanPlan.plan_revision,
              release_checkpoints: !!cleanPlan.releaseCheckpoints,
            });
            setCleanPlan(null);
            await load();
          })}>{t("applyClean")}</button>}
        </div>}
      </details>
    </section>

    {record && <section className="stage-card">
      <header className="section-tools">
        <h2>{record.name || selected}</h2>
        <div className="command-row">
          <button type="button" onClick={() => {
            const nextName = window.prompt(t("runName"), record.name || selected);
            if (!nextName?.trim()) return;
            request(t("rename"), async () => {
              await training({ kind: "rename", run: selected, name: nextName.trim() });
              await load();
              setDetails(await training({ kind: "inspect", run: selected }));
            });
          }}>{t("rename")}</button>
          <button type="button" onClick={() => request(t("runs"), async () => {
            await training({ kind: "keep", run: selected, kept: !record.kept });
            await load();
            setDetails(await training({ kind: "inspect", run: selected }));
          })}>{t(record.kept ? "unkeepRun" : "keepRun")}</button>
        </div>
      </header>
      <p role="status">{t("runStatus")} · {record.status}</p>
      {total !== undefined && <div>
        <p>{t("steps")} · {step}{total ? " / " + total : ""}</p>
        {total && <progress value={step} max={total} aria-label={t("steps")} />}
      </div>}
      <MetricSeries progress={progress} t={t} />
      {active(record.status) && <div className="command-row">
        <button className="danger" onClick={() => {
          if (!window.confirm(t("stopAtCheckpoint"))) return;
          request(t("stopRun"), async () => {
            await training({ kind: "stop", run: selected, force: false });
            setDetails(await training({ kind: "inspect", run: selected }));
          });
        }}>{t("stopRun")}</button>
        <button className="danger" onClick={() => {
          if (!window.confirm(t("forceStopRun") + "?")) return;
          request(t("forceStopRun"), async () => {
            await training({ kind: "stop", run: selected, force: true });
            setDetails(await training({ kind: "inspect", run: selected }));
          });
        }}>{t("forceStopRun")}</button>
      </div>}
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
            <label>{t("additionalSteps")}<input name="count" type="number" min="1" max="1000000" defaultValue="25" required /></label>
            <label className="check-row"><input name="state_reset" type="checkbox" />{t("stateReset")}</label>
            <button>{t("resumeRun")}</button>
          </form>

          {state.saved_revision !== "absent" && <form className="form" onSubmit={event => {
            event.preventDefault();
            const fields = new FormData(event.currentTarget);
            const settings = {
              name: fields.get("name")?.trim() || null,
              steps: Number(fields.get("steps")),
              checkpoint_every: Number(fields.get("checkpoint")),
              request_id: crypto.randomUUID(),
              supervision: false,
            };
            request(t("migrateWeights"), async () => {
              const planObj = JSON.parse(fields.get("plan") || "{}");
              const prepared = await training({ kind: "prepare", settings });
              setMigrateReview({ ...prepared, settings, planObj });
            });
          }}>
            <h3>{t("migrateWeights")}</h3>
            <label>{t("runName")}<input name="name" placeholder="migrated-v2" /></label>
            <div className="field-row">
              <label>{t("steps")}<input name="steps" type="number" defaultValue="40" min="1" required /></label>
              <label>{t("checkpointEvery")}<input name="checkpoint" type="number" defaultValue="10" min="1" required /></label>
            </div>
            <label>{t("migrationPlanJson")}<textarea name="plan" rows={2} defaultValue="{}" /></label>
            <button>{t("reviewTraining")}</button>
          </form>}
          {migrateReview && <button className="primary" onClick={() => {
            if (!window.confirm(t("trust"))) return;
            request(t("migrateWeights"), async () => {
              const out = await training({
                kind: "migrate",
                from_run: selected,
                plan: migrateReview.planObj,
                settings: migrateReview.settings,
                revision: migrateReview.plan_revision,
              });
              setMigrateReview(null);
              await load();
              if (out.run_id) choose(out.run_id);
            });
          }}>{t("migrateWeights")} → {t("startTraining")}</button>}

          <form className="form" onSubmit={event => {
            event.preventDefault();
            const fields = new FormData(event.currentTarget);
            if (!window.confirm(t("trust"))) return;
            const prevCount = fields.get("preview_samples")?.trim();
            request(t("evaluateRun"), async () => setResult(await training({
              kind: "evaluate", run: selected, checkpoint, evaluator: fields.get("evaluator").trim(),
              data: fields.get("data").trim(), split: fields.get("split").trim(), samples: Number(fields.get("samples")),
              preview_samples: prevCount ? Number(prevCount) : null,
            })));
          }}>
            <label>{t("evaluator")}<input name="evaluator" required placeholder="project:evaluate" /></label>
            <label>{t("dataFactory")}<input name="data" required placeholder="dataset:validation" /></label>
            <div className="field-row">
              <label>{t("split")}<input name="split" defaultValue="test" required /></label>
              <label>{t("samples")}<input name="samples" required type="number" defaultValue="32" min="1" max="1000000" /></label>
              <label>{t("previewSamples")}<input name="preview_samples" type="number" min="1" max="32" placeholder="8" /></label>
            </div>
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
        {result.predictions_preview && <details open><summary>{t("previewSamples")}</summary>
          <pre className="technical-result">{JSON.stringify(result.predictions_preview, null, 2)}</pre>
        </details>}
        <details><summary>{t("details")}</summary><pre className="technical-result">{JSON.stringify(result, null, 2)}</pre></details>
      </div>}
    </section>}
  </div>;
}
