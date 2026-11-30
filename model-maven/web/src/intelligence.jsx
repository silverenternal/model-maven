import React, { useEffect, useState } from "react";
import { workspace } from "./api";
import { KnowledgeSources } from "./knowledge";
import { ExperiencePanel, ShareSubgraph, TaskDecisions } from "./experience";

const activeStates = new Set(["queued", "running"]);
const activeEvidence = new Set(["accepted", "queued", "running", "quotes", "implementation", "history"]);
const taskFromUrl = () => new URLSearchParams(location.search).get("task");
const stable = value => JSON.stringify(value, (_, row) => row && typeof row === "object" && !Array.isArray(row)
  ? Object.fromEntries(Object.keys(row).sort().map(key => [key, row[key]])) : row);
const setTaskUrl = id => {
  const url = new URL(location.href);
  if (id) url.searchParams.set("task", id);
  else url.searchParams.delete("task");
  history.replaceState(null, "", url);
};

function References({ data, openSource, runCheck, openActions, request, t }) {
  const relations = data?.relations || [];
  const assessment = data?.decision_assessment;
  const next = assessment?.suggested_next_check || data?.next_check || data?.next || data?.recommendation;
  const sources = data?.evidence || data?.citations || [];
  const status = data?.status;
  const measurement = data?.decision_observation;
  return <div className="evidence-view">
    {status && <p role="status">{t("evidenceStatus")} · {t("evidence_" + status) === "evidence_" + status ? status : t("evidence_" + status)}</p>}
    {measurement?.id && <details>
      <summary>{t("measurementUsed")} · {measurement.id.slice(0, 7)} · {t(measurement.candidate ? "candidate" : "baseline")}</summary>
      <dl className="facts">
        <dt>{t("experimentCheck")}</dt><dd>{measurement.check?.kind} · {measurement.status}</dd>
        {measurement.code && <><dt>{t("diagnose")}</dt><dd>{measurement.code}</dd></>}
        {measurement.updates != null && <><dt>{t("steps")}</dt><dd>{measurement.updates}</dd></>}
        {Object.entries(measurement.metrics || {}).filter(([, value]) => typeof value === "number").map(([name, value]) =>
          <React.Fragment key={name}><dt>{name}</dt><dd>{value}</dd></React.Fragment>)}
        {(measurement.gradient_sample || []).map(item => <React.Fragment key={JSON.stringify([item.definition, item.parameter])}>
          <dt>{item.definition}.{item.parameter}</dt><dd>{t("gradientChange")} · {item.first_gradient} → {item.last_gradient}</dd>
        </React.Fragment>)}
      </dl>
    </details>}
    {next && <p>{t("nextCheck")} <strong>{typeof next === "string" ? t("check_" + next) : next.check || next.action}</strong></p>}
    {runCheck && ["forward", "heldout", "invariance"].includes(next) && <button onClick={() => runCheck(next)}>{t("useRecommendedCheck")}</button>}
    {data?.coverage && <dl className="facts">
      <dt>{t("current_project_requirement")}</dt><dd>{data.coverage.project}</dd>
      <dt>{t("resolved_runtime_implementation")}</dt><dd>{data.coverage.implementation?.status}</dd>
      <dt>{t("comparable_positive_and_negative_runs")}</dt><dd>{data.coverage.history}</dd>
    </dl>}
    {assessment?.missing?.length > 0 && <ul className="compact-list">{assessment.missing.map(gap => <li key={gap}>{t(gap)}</li>)}</ul>}
    {sources.map((entry, i) => {
      const title = entry.label || entry.source_category || entry.record_id || t("evidenceStatus");
      const quote = entry.excerpt || entry.quote || entry.text;
      const binding = relations.flatMap(item => item.observed_bindings || []).find(item =>
        item.source_path === entry.path || item.source_path === entry.source_path);
      const menu = event => openActions?.(event, { title, commands: [
        { id: "quote", label: t("copyCitation"), reason: quote ? null : t("noActions"),
          perform: () => request(t("copyCitation"), () => navigator.clipboard.writeText(quote)) },
        ...(binding ? [{ id: "source", label: t("openVerifiedSource"),
          perform: () => openSource(binding.source_path, binding.source_line, binding.source_sha256) }] : []),
      ] });
      return <blockquote key={entry.id || entry.record_id || i} onContextMenu={menu}>
        <header className="quote-header"><strong>{title}</strong>
          {openActions && <button onClick={menu} aria-label={t("moreActions")} aria-haspopup="menu">···</button>}</header>
        <p>{quote}</p>
      </blockquote>;
    })}
    {relations.flatMap(relation => relation.observed_bindings || []).map((binding, i) =>
      <button key={binding.source_path + i}
        onClick={() => openSource(binding.source_path, binding.source_line, binding.source_sha256)}>
        {t("openVerifiedSource")} · {binding.source_path}:{binding.source_line}
      </button>)}
  </div>;
}

function Candidate({ turn, state, capture, request, apply, knowledge, externalStatus, t }) {
  const [preview, setPreview] = useState(null);
  const [candidate, setCandidate] = useState(0);
  const [adjustments, setAdjustments] = useState({});
  const [checks, setChecks] = useState({});
  const [adjustError, setAdjustError] = useState("");
  const change = turn.proposal?.change;
  const declarations = change?.proposals?.map(item => item.declaration).filter(Boolean) || [];
  const sources = (state.graph.contracts || []).filter(item => item.mode === "required" && item.evidence?.citation?.excerpt);
  const options = change?.action === "contracts" ? [{
    operations: [{ action: "update_graph", changes: { contracts: [
      ...(state.graph.contracts || []).filter(item => !declarations.some(next => next.id === item.id)), ...declarations,
    ] } }],
  }] : Array.isArray(change?.alternatives) ? change.alternatives : [change];
  const current = options[candidate];
  const baseOperations = current?.operations;
  const outdated = turn.canvas_graph !== state.graph_identity;
  const operations = (baseOperations || []).map((op, index) =>
    Object.hasOwn(adjustments, candidate + ":" + index)
      ? { ...op, value: adjustments[candidate + ":" + index] } : op);
  const operationKey = stable([state.revision, capture, operations]);
  const checked = checks[operationKey];
  const trial = (state.graph.objectives || []).length > 0;
  const protectedOutput = [state.graph, preview?.review?.graph].some(graph =>
    (graph?.contracts || []).some(row => row.mode === "required"));

  useEffect(() => {
    if (!capture || !turn.task) return;
    let live = true;
    workspace({ action: "task_candidate_checks", id: turn.task, base: state.revision, capture }).then(data => {
      if (!live) return;
      setChecks(prior => {
        const resumed = {};
        for (const row of data.checks || []) {
          const operationKey = stable([row.base, row.capture, row.operations]);
          resumed[operationKey] = row.report.status === "success" ? { status: "passed", evidence: row.report.data }
            : { status: "failed", message: row.report.diagnostics?.[0]?.message, evidence: row.report.data };
        }
        return { ...prior, ...resumed };
      });
    }).catch(() => {});
    return () => { live = false; };
  }, [capture, state.revision, turn.task, externalStatus]);

  if (!change || !Array.isArray(baseOperations)) return null;

  return <section className="stage-card">
    <h2>{t("candidate")}</h2>
    {outdated && <p role="alert">{t("candidateStale")}</p>}
    {options.length > 1 && <label className="form">{t("candidate")}<select value={candidate} onChange={e => {
      setCandidate(Number(e.target.value)); setPreview(null);
    }}>
      {options.map((item, i) => <option key={i} value={i}>{item.label || String(i + 1)}</option>)}
    </select></label>}
    {declarations.map(item => <blockquote key={item.id}>
      <strong>{item.id} · {item.rule.kind}</strong>
      <p>{item.evidence?.citation?.excerpt}</p>
    </blockquote>)}
    {sources.length > 0 && <details className="evidence-view">
      <summary>{t("requiredEvidence")}</summary>
      {sources.map(item => <blockquote key={item.id}>
        <strong>{item.id} · {item.evidence.citation.source_category || "NewEra"}</strong>
        <p>{item.evidence.citation.excerpt}</p>
      </blockquote>)}
    </details>}
    <ol className="compact-list">{operations.map((operation, i) => <li key={i}>
      <code>{operation.action}</code> {operation.id || operation.node?.id || operation.definition?.id || operation.from?.node}
      {operation.action === "set_parameter" && <label> {operation.definition}.{operation.name}
        <input defaultValue={JSON.stringify(operation.value)} key={candidate + ":" + i} onBlur={event => {
          try {
            const value = JSON.parse(event.currentTarget.value);
            if (typeof value !== typeof operation.value) throw new Error();
            if (JSON.stringify(value) !== JSON.stringify(operation.value)) {
              setAdjustments(prior => ({ ...prior, [candidate + ":" + i]: value }));
              setPreview(null);
            }
            setAdjustError("");
          } catch { setAdjustError(t("parameterType")); }
        }} />
      </label>}
    </li>)}</ol>
    {adjustError && <p role="alert" className="error">{adjustError}</p>}
    <div className="command-row">
      <button disabled={outdated || !!adjustError} onClick={() => request(t("reviewCandidate"), async () => {
        const review = await workspace({ action: "preview_edit", base: state.revision, operations });
        setPreview({ review, revision: state.revision });
      })}>{t("reviewCandidate")}</button>
      <button disabled={outdated || !capture || !!adjustError} onClick={() => {
        if (!window.confirm(t("trust"))) return;
        request(t("verifyCandidate"), async () => {
          try {
            const evidence = await workspace({ action: "check_task_candidate", id: turn.task, base: state.revision, operations, capture, trial });
            setChecks(prior => ({ ...prior, [operationKey]: { status: "passed", evidence } }));
          } catch (error) {
            setChecks(prior => ({ ...prior, [operationKey]: { status: "failed", message: error.message, evidence: error.report?.data } }));
          }
        });
      }}>{t("verifyCandidate")}</button>
    </div>
    {checked?.status === "passed" && <div className="result" role="status">
      <strong>{t("candidatePassed")}</strong> <code>{checked.evidence.input_digest?.slice(0, 12)}</code>
    </div>}
    {checked?.status === "failed" && <p className="error" role="alert">{checked.message}</p>}
    {preview && <div className="result">
      <p>{preview.review.graph.nodes.length} {t("nodes")} · {preview.review.graph.edges.length} {t("links")}</p>
      {preview.review.structural_review?.diagnostics?.map(item => <p key={item.code}>{item.message}</p>)}
      <button className="primary" disabled={outdated || !!adjustError || preview.revision !== state.revision || checked?.status === "failed" || (protectedOutput && checked?.status !== "passed")}
        onClick={() => apply(operations)}>{t("apply")}</button>
      {knowledge?.experience_writer && checked?.status === "passed" && checked.evidence.receipt_id && !outdated &&
        <ShareSubgraph state={state} graph={preview.review.graph} task={turn.task} check={checked.evidence.receipt_id} request={request} t={t} />}
    </div>}
  </section>;
}

function ExternalAccess({id, sources, request, t}) {
  const [authority, setAuthority] = useState(null);
  return <details className="stage-card">
    <summary>{t("externalAccess")}</summary>
    <form className="form" onSubmit={event => {
      event.preventDefault();
      const inputs = new FormData(event.currentTarget);
      request(t("externalAuthorize"), async () => setAuthority(await workspace({
        action:"authorize_external_task", id, seconds:Number(inputs.get("seconds")),
        checks:Number(inputs.get("checks")), sources:inputs.getAll("source"),
      })));
    }}>
      <div className="field-row">
        <label>{t("timeBudget")}<input name="seconds" type="number" min="30" max="3600" defaultValue="300" required /></label>
        <label>{t("checkBudget")}<input name="checks" type="number" min="0" max="32" defaultValue="0" required /></label>
      </div>
      {(sources || []).map(source => <label key={source} className="check-row">
        <input name="source" type="checkbox" value={source} />{source}
      </label>)}
      <p>{t("externalScope")}</p>
      <div className="command-row">
        <button>{t("externalAuthorize")}</button>
        <button type="button" onClick={() => request(t("copyTaskLink"), () => navigator.clipboard.writeText(location.href))}>
          {t("copyTaskLink")}
        </button>
      </div>
    </form>
    {authority && <div className="command-row">
      <button onClick={() => request(t("copyGrantCommand"), () =>
        navigator.clipboard.writeText("m-model mcp codex --grant " + authority.grant))}>{t("copyGrantCommand")}</button>
      <button onClick={() => request(t("copyMcpConfig"), () =>
        navigator.clipboard.writeText(JSON.stringify(authority.connection.mcp, null, 2)))}>{t("copyMcpConfig")}</button>
      <button onClick={() => request(t("copyCodexConfig"), () =>
        navigator.clipboard.writeText(authority.connection.codex_toml))}>{t("copyCodexConfig")}</button>
      <button onClick={() => request(t("revokeExternalAccess"), async () => {
        await workspace({action:"revoke_external_grant", grant:authority.grant});
        setAuthority(null);
      })}>{t("revokeExternalAccess")}</button>
    </div>}
  </details>;
}

export function Intelligence({ state, selection, capture, initialIntent, initialObservation, apply, acceptExternal, edit, openSource, recommendedCheck, request, notify, openActions, t }) {
  const [settings, setSettings] = useState(null);
  const [tasks, setTasks] = useState([]);
  const [id, setId] = useState(taskFromUrl);
  const [turn, setTurn] = useState(null);
  const [provider, setProvider] = useState(null);
  const [retrievalMode, setRetrievalMode] = useState("off");
  const [attachMeasurement, setAttachMeasurement] = useState(true);
  const observation = attachMeasurement ? initialObservation : null;
  const [scope, setScope] = useState(null);
  const [evidence, setEvidence] = useState(null);
  const [job, setJob] = useState(null);
  const [running, setRunning] = useState(false);
  const [sourceEpoch, setSourceEpoch] = useState(0);
  function chooseTask(id) {
    setId(id); setTaskUrl(id); setTurn(null); setEvidence(null); setJob(null);
  }
  function loadTasks() {
    return workspace({ action: "ai_tasks" }).then(data => setTasks(data.journal?.tasks || []));
  }
  useEffect(() => {
    workspace({ action: "ai_settings" }).then(value => {
      setSettings(value);
      setProvider(value.providers.find(item => item.available)?.id || null);
    }).catch(notify);
    loadTasks().catch(notify);
  }, []);
  useEffect(() => {
    if (!id) return;
    let timer;
    let live = true;
    const check = async () => {
      try {
        const result = await workspace({ action: "task_status", id });
        if (!live) return;
        setTurn(result);
        setRunning(activeStates.has(result.status));
        if (activeStates.has(result.status)) timer = setTimeout(check, 750);
        else if (result.status === "ready") timer = setTimeout(check, 2200);
      } catch (error) { if (live) notify(error); }
    };
    check();
    return () => { live = false; clearTimeout(timer); };
  }, [id]);

  useEffect(() => {
    if (!id || !job?.job || !activeEvidence.has(job.status)) return;
    const timer = setTimeout(() => {
      workspace({ action: "task_evidence", id, job: job.job })
        .then(setJob).catch(notify);
    }, 800);
    return () => clearTimeout(timer);
  }, [id, job]);

  function submit(event) {
    event.preventDefault();
    const fields = new FormData(event.currentTarget);
    const checks = Number(fields.get("checks") || 0);
    const permission = t("authorizeAi") + (checks ? "\n" + t("authorizeChecks") + " " + checks : "");
    if (!window.confirm(permission)) return;
    const name = fields.get("model")?.trim();
    const selected = provider === "codex" ? { kind: provider, model: name || null }
      : { kind: provider, model: name, endpoint: fields.get("endpoint").trim() };
    const existing = tasks.find(task => task.id === id);
    const prompt = fields.get("intent").trim();
    const stage = fields.get("stage") || "design";
    const reuse = existing?.intent === prompt && existing?.graph === state.graph_identity;
    request(t("startAi"), async () => {
      const response = await workspace({ action: "start_task", options: {
        base: state.revision, node: selection.node || null, id: reuse ? id : null,
        provider: selected, retrieval: fields.get("retrieval") || "off",
        sources: fields.getAll("source"), stage, checks, observation,
        implementation: fields.get("implementation") === "on", history: fields.get("counterexample") === "on",
        transfer: fields.get("transfer") === "on",
        seconds: Number(fields.get("seconds")), intent: prompt, guidance: fields.get("guidance")?.trim() || null,
      } });
      if (response.task !== id) chooseTask(response.task);
      setTurn(response);
      setRunning(activeStates.has(response.status));
      if (response.task === id && activeStates.has(response.status)) {
        setId(null);
        requestAnimationFrame(() => setId(response.task));
      }
      await loadTasks();
    });
  }
  const active = tasks.find(task => task.id === id);
  const configured = settings?.knowledge?.status === "configured";
  const external = turn?.external_review;
  const externalTurn = external?.state === "review" && turn.status !== "review" ? {
    task: id, id: external.candidate, canvas_graph: external.graph,
    proposal: { change: { operations: external.operations } },
  } : null;

  return <div className="stage-layout ai-layout">
    <section className="stage-card">
      <h2>{t("aiTask")}</h2>
      {tasks.length > 0 && <label className="form">{t("taskHistory")}
        <select value={id || ""} onChange={event => { setAttachMeasurement(false); chooseTask(event.target.value || null); }}>
          <option value="">{t("newTask")}</option>
          {tasks.map(task => <option key={task.id} value={task.id}>{task.intent}</option>)}
        </select>
      </label>}
      {initialObservation && <label className="check-row"><input type="checkbox" checked={attachMeasurement}
        onChange={event => setAttachMeasurement(event.target.checked)} />{t("attachMeasurement")} · {initialObservation.slice(0, 7)}</label>}
      <form className="form" onSubmit={submit} key={id || initialIntent || "new"}>
        <label>{t("intent")}<textarea rows={4} name="intent" defaultValue={active?.intent || initialIntent || ""} maxLength={2048} required /></label>
        {active && <label>{t("stageGuidance")}<input name="guidance" maxLength="1024" /></label>}
        {!active && <button type="button" onClick={event => {
          const fields = new FormData(event.currentTarget.form);
          request(t("saveModelingTask"), async () => {
            const status = await workspace({ action: "save_modeling_task", base: state.revision, node: selection.node || null, intent: fields.get("intent") });
            chooseTask(status.task);
            await loadTasks();
          });
        }}>{t("saveModelingTask")}</button>}
        <label>{t("provider")}<select name="provider" value={provider || ""} onChange={event => setProvider(event.target.value)} required>
          <option value="">{t("choose")}</option>
          {(settings?.providers || []).map(item => <option value={item.id} key={item.id} disabled={!item.available}>
            {item.id === "codex" ? "Codex" : "Ollama"}
          </option>)}
        </select></label>
        {provider === "ollama" && <label>{t("endpoint")}<input name="endpoint" required placeholder="http://127.0.0.1:11434" /></label>}
        <label>{t("providerModel")}<input name="model" required={provider === "ollama"} /></label>
        <label>{t("taskStage")}<select name="stage" defaultValue={observation ? "diagnose" : active?.stage || "design"}>
          <option value="design">{t("design")}</option><option value="compare">{t("compare")}</option>
          <option value="contracts" disabled={!configured}>{t("protected")}</option><option value="diagnose">{t("diagnose")}</option>
        </select></label>
        <div className="field-row">
          <label>{t("timeBudget")}<input type="number" name="seconds" min="30" max="600" defaultValue="150" required /></label>
          <label>{t("checkBudget")}<input type="number" name="checks" min="0" max="12" defaultValue="0" required /></label>
        </div>
        <label>{t("linkedKnowledge")}<select name="retrieval" value={retrievalMode} onChange={event => setRetrievalMode(event.target.value)} disabled={!configured}>
          <option value="off">{t("retrievalOff")}</option>
          <option value="quotes">{t("retrievalQuotes")}</option>
          <option value="linked">{t("retrievalLinked")}</option>
        </select></label>
        {configured && <details><summary>{t("evidenceBranches")}</summary>
          <label className="check-row"><input type="checkbox" name="implementation" defaultChecked />{t("resolved_runtime_implementation")}</label>
          <label className="check-row"><input type="checkbox" name="counterexample" defaultChecked />{t("comparable_positive_and_negative_runs")}</label>
          <label className="check-row"><input type="checkbox" name="transfer" disabled={retrievalMode !== "linked"} />{t("findTaskSubgraph")}</label>
        </details>}
        {configured && (settings.knowledge.sources || []).map(source => <label key={source} className="check-row">
          <input name="source" type="checkbox" value={source} />{source}
        </label>)}
        <footer><button className="primary" disabled={!settings?.enabled || !provider || running}>{t("startAi")}</button></footer>
      </form>
      {turn && <div className="result">
        <div className="review-line">{t("taskStatus")}: <strong>{turn.status}</strong></div>
        {(turn.message || turn.error) && <p>{turn.message || turn.error}</p>}
        {turn.approved_checks && <details><summary>{t("checkBudget")} · {turn.approved_checks.remaining} {t("remaining")}</summary>
          {(turn.approved_checks.jobs || []).map(job => <p key={job.id}>{job.check} · {job.report_status || job.status}
            {job.updates != null && " · " + t("trial") + " " + job.updates}</p>)}
        </details>}
        {id && <code>{id}</code>}
        {id && running && <button onClick={() => request(t("cancel"), async () => {
          setTurn(await workspace({ action: "cancel_task", id }));
        })}>{t("cancel")}</button>}
      </div>}
    </section>
    <div className="ai-stack">
      {id && <ExternalAccess key={id} id={id} sources={settings?.knowledge?.sources} request={request} t={t} />}
      {turn?.status === "review" && <Candidate key={turn.id || id} turn={turn} state={state} capture={capture} request={request} apply={operations => apply(id, operations)} knowledge={settings?.knowledge} t={t} />}
      {external && <section className="stage-card">
        <h2>{t("externalCandidate")}</h2>
        <p><strong>{external.label}</strong></p><p>{external.reason}</p>
        {external.state === "applied" && <p role="status">{t("candidateApplied")}</p>}
        {external.state === "applying" && <button onClick={() => acceptExternal(external, external.applied_operations)}>{t("resumeCandidateApproval")}</button>}
      </section>}
      {externalTurn && <Candidate key={external.candidate} turn={externalTurn} state={state} capture={capture} request={request}
        apply={operations => acceptExternal(external, operations)} knowledge={settings?.knowledge} externalStatus={turn} t={t} />}
      <section className="stage-card">
        <h2>NewEra</h2>
        <p>{configured ? t("knowledgeAvailable") : t("knowledgeUnconfigured")}</p>
        {configured && <div className="command-row">
          <button onClick={() => request(t("testKnowledge"), async () => setScope(await workspace({ action: "check_knowledge" })))}>{t("testKnowledge")}</button>
          {id && <button onClick={() => request(t("research"), async () => {
            setEvidence(await workspace({ action: "task_evidence", id, job: null }));
          })}>{t("research")}</button>}
        </div>}
        {scope && <p role="status">{t("knowledgeAvailable")} · {scope.snapshot_id || scope.status}</p>}
        {configured && (id || observation) && <form className="form" onSubmit={event => {
          event.preventDefault();
          const fields = new FormData(event.currentTarget);
          request(t("research"), async () => {
            const sources = fields.getAll("source");
            if (settings.knowledge.sources?.length && !sources.length) throw new Error(t("chooseResearchSource"));
            let task = id;
            if (!task) {
              const saved = await workspace({ action: "save_modeling_task", base: state.revision, node: selection.node || null, intent: fields.get("question") });
              task = saved.task;
              chooseTask(task);
              await loadTasks();
            }
            const accepted = await workspace({ action: "start_evidence", base: state.revision, id: task,
              node: selection.node || null, question: fields.get("question"), quotes_only: fields.get("mode") === "quotes", sources, observation,
            });
            setJob(accepted);
            setEvidence(await workspace({ action: "task_evidence", id: task, job: null }));
          });
        }}>
          <label>{t("evidenceQuestion")}<input name="question" defaultValue={observation ? initialIntent : ""} required maxLength="420" /></label>
          <label>{t("linkedKnowledge")}<select name="mode" defaultValue="linked"><option value="linked">{t("retrievalLinked")}</option><option value="quotes">{t("retrievalQuotes")}</option></select></label>
          {(settings.knowledge.sources || []).map(source => <label key={source} className="check-row">
            <input name="source" type="checkbox" value={source} />{source}
          </label>)}
          <button>{t("research")}</button>
        </form>}
        {(evidence?.jobs || []).map(item => <button key={item.id || item.job} onClick={() =>
          request(t("research"), async () => setJob(await workspace({ action: "task_evidence", id, job: item.id || item.job })))}>
          {item.decision?.field || item.decision?.id || item.question || item.id || item.job} · {item.phase || item.status}
        </button>)}
        {job?.next && <p role="status">{t("knowledgeNext_" + job.next)}</p>}
        {job?.job && (activeEvidence.has(job.status) || job.next === "retry_or_check_manually") &&
          <button onClick={() => request(t("research"), async () => {
            setJob(await workspace({action:"control_evidence", id, job:job.job, cancel:activeEvidence.has(job.status)}));
          })}>{activeEvidence.has(job.status) ? t("cancel") : t("retryEvidence")}</button>}
        <References data={job?.result || turn?.evidence} openSource={openSource} runCheck={recommendedCheck} openActions={openActions} request={request} t={t} />
        {job?.result?.status === "found" && state.graph.nodes.filter(node => node.kind === "input").length >= 2 &&
          <details><summary>{t("declarePaddingRule")}</summary>
            <form className="form" onSubmit={event => {
              event.preventDefault();
              const fields = new FormData(event.currentTarget);
              let nextContracts;
              request(t("declarePaddingRule"), async () => {
                const key = fields.get("id").trim();
                const left = fields.get("left");
                const right = fields.get("right");
                const declaration = { id: key, mode: "required", rule: { kind: "masked_padding", outputs: fields.getAll("outputs"),
                  padding: { [left]: fields.get("leftMask"), [right]: fields.get("rightMask") },
                  fill: Number(fields.get("fill")), atol: Number(fields.get("tolerance")),
                } };
                const cited = await workspace({ action: "cite_contract", id, job: job.job, evidence: fields.get("citation"), declaration });
                nextContracts = [...(state.graph.contracts || []).filter(row => row.id !== key), cited.declaration];
              }).then(() => {
                if (nextContracts) edit(state.revision, [{ action: "update_graph", changes: { contracts: nextContracts } }]);
              });
            }}>
              <label>{t("id")}<input name="id" required /></label>
              <label>{t("evidenceStatus")}<select name="citation" required>{job.result.evidence.filter(row => row.excerpt).map(row =>
                <option value={row.id} key={row.id}>{row.source_category} · {row.excerpt.slice(0, 68)}</option>)}</select></label>
              {["left", "right"].map(side => <div className="field-row" key={side}>
                <label>{t("input")}<select name={side} required defaultValue=""><option value="">{t("choose")}</option>
                  {state.graph.nodes.filter(row => row.kind === "input").map(row => <option key={row.id}>{row.id}</option>)}
                </select></label>
                <label>{t("maskInput")}<select name={side + "Mask"} required defaultValue=""><option value="">{t("choose")}</option>
                  {state.graph.nodes.filter(row => row.kind === "input").map(row => <option key={row.id}>{row.id}</option>)}
                </select></label>
              </div>)}
              <label>{t("outputs")}<select name="outputs" multiple required>{state.graph.nodes.filter(row => row.kind === "output").map(row => <option value={row.output_name || row.id} key={row.id}>{row.label || row.id}</option>)}</select></label>
              <div className="field-row"><label>{t("paddingFill")}<input name="fill" type="number" step="any" required /></label>
                <label>{t("tolerance")}<input name="tolerance" type="number" step="any" min="0" required /></label></div>
              <button>{t("apply")}</button>
            </form>
          </details>}
        {configured && <KnowledgeSources request={request} t={t} refresh={async () => {
          setSettings(await workspace({ action: "ai_settings" }));
          if (!id) return;
          setTurn(await workspace({ action: "task_status", id }));
          setEvidence(await workspace({ action: "task_evidence", id, job: null }));
          setJob(null);
          setSourceEpoch(value => value + 1);
        }} />}
        {configured && <ExperiencePanel key={id || "new"} state={state} selection={selection} writable={settings.knowledge.experience_writer}
          verified={turn?.evidence}
          request={request} edit={edit} t={t} />}
        {id && <TaskDecisions id={id} state={state} sourceEpoch={sourceEpoch} request={request} t={t} />}
      </section>
    </div>
  </div>;
}
