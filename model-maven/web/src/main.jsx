import React, { useCallback, useEffect, useMemo, useRef, useState } from "react";
import { createRoot } from "react-dom/client";
import { Canvas, Orbit, edgeKey, operatorDragType } from "./canvas";
import { CardSubmit, CommandSearch, ContextMenu, QuickCard, anchor, clearCardDraft, restoreFocus } from "./actions";
import { CodeEditor } from "./editor";
import { Intelligence } from "./intelligence";
import { ImportComparison, ImportModel, ImportedCalls } from "./import-model";
import { HistoryPanel } from "./history";
import { RunsPanel } from "./runs";
import { DataSources } from "./data-sources";
import { InputPort, OutputPort } from "./port-details";
import { ExperimentPanel } from "./experiments";
import { VariantPanel } from "./variants";
import { SubgraphLibrary } from "./subgraph-library";
import { EnvironmentPanel } from "./environment";
import { AugmentSection, CliToolboxDialog, PlaygroundDialog, SupervisionSection } from "./cli-toolbox";
import { bootstrap, workspace } from "./api";
import { FactoryChoice, TypedParameters, factoryParameters, readFactoryParameters } from "./runtime-choice";
import { reconcileEdit } from "./edit-conflict";
import { locale } from "./strings";
import "./styles.css";

const structural = ["input", "output", "add", "concat", "clone", "call"];
const workflow = ["design", "data", "checks", "runs"];
const stages = [...workflow, "delivery", "ai"];
const labelFactory = value => value?.split(":").at(-1);
const portName = ({ node, port }) => node + "." + port;
const requestId = () => crypto.randomUUID();
const list = text => text.split(",").map(part => part.trim()).filter(Boolean);
const stringify = value => JSON.stringify(value, null, 2);
const jsonObject = text => {
  const value = JSON.parse(text || "{}");
  if (!value || typeof value !== "object" || Array.isArray(value)) throw new Error("Expected a JSON object.");
  return value;
};
const portValue = (node, port) => JSON.stringify({ node, port });
const noSelection = [];
const cardKey = (project, target) => "maven.fields." + JSON.stringify([project, target.node, target.port,
  target.direction, target.edge && edgeKey(target.edge)]);
const projectName = path => path.split(/[\\/]/).filter(Boolean).at(-1) || path;

function StarterNetwork({ add, t }) {
  return <div className="starter-network" role="group" aria-label={t("startStructure")}>
    {["input", "operator", "output"].map(kind => <button key={kind} type="button" className={"starter-part part-" + kind}
      onClick={() => add(kind)}>
      <span className="tensor-stack" aria-hidden="true"><i /><i /><i /></span>
      <span className="part-label">{t(kind === "operator" ? "operators" : kind)} <span aria-hidden="true">↗</span></span>
    </button>)}
  </div>;
}

function savedLayout(project) {
  try { return JSON.parse(localStorage.getItem("maven.layout." + project)) || {}; }
  catch { return {}; }
}

function linkedStage(link) {
  const view = link.get("view");
  if (stages.includes(view)) return view;
  if (link.has("run")) return "runs";
  if (link.has("task")) return "ai";
  if (link.has("node")) return "design";
  return null;
}

function Dialog({ title, close, children, t }) {
  const dialog = useRef(null);
  const heading = React.useId();
  useEffect(() => {
    const previous = document.activeElement;
    const current = dialog.current;
    current.showModal();
    return () => {
      if (current.open) current.close();
      if (previous instanceof HTMLElement && previous.isConnected) restoreFocus(previous);
    };
  }, []);
  return <dialog ref={dialog} className="dialog" aria-labelledby={heading} onCancel={event => { event.preventDefault(); close(); }}>
    <header><h2 id={heading}>{title}</h2><button className="icon" aria-label={t("close")} onClick={close}>×</button></header>
    {children}
  </dialog>;
}

function StageView({ docked, title, full, close, children, t }) {
  if (!docked) return children;
  return <aside className="decision-drawer stage-drawer" aria-label={title}>
    <header><h2>{title}</h2><div className="command-row">
      <button onClick={full}>{t("openFullReview")}</button>
      <button className="icon" aria-label={t("close")} onClick={close}>×</button>
    </div></header>
    {children}
  </aside>;
}

function NewBlock({ choice, graph, insert, replace, close, submit, t }) {
  const kind = choice.kind || "call";
  const [shared, setShared] = useState("");
  const [inputs, setInputs] = useState(replace?.inputs?.join(",") || (["add", "concat"].includes(kind) ? "left,right" : "value"));
  const [outputs, setOutputs] = useState(replace?.outputs?.join(",") || "value");
  function save(event) {
    event.preventDefault();
    const form = new FormData(event.currentTarget);
    const id = replace?.id || form.get("id").trim();
    const node = { id, kind, inputs: list(form.get("inputs") || ""), outputs: list(form.get("outputs") || "") };
    if (form.get("label")?.trim()) node.label = form.get("label").trim();
    let operations = [];
    if (kind === "call") {
      node.call_style = replace?.call_style || "positional";
      let definition = id + "_module";
      for (let suffix = 2; graph.definitions.some(row => row.id === definition); suffix++) definition = id + "_module_" + suffix;
      node.definition = shared || definition;
      if (!shared) {
        const params = { ...choice.initial };
        for (const [key, value] of Object.entries(choice.params || {})) {
          const raw = form.get("parameter:" + key)?.trim();
          if (raw) params[key] = JSON.parse(raw);
          else if (value.required) throw new Error("Enter " + key + ".");
        }
        if (form.get("params")) Object.assign(params, jsonObject(form.get("params")));
        operations.push({ action: "add_definition", definition: { id: node.definition, factory: form.get("factory").trim(), params } });
      }
    }
    operations.push(replace
      ? { action: "update_node", id, changes: { definition: node.definition } }
      : { action: "add_node", node });
    if (insert) {
      const input = node.inputs.length === 1 ? node.inputs[0] : form.get("wireInput");
      const output = node.outputs.length === 1 ? node.outputs[0] : form.get("wireOutput");
      if (!input || !output) throw new Error(t("chooseInsertPorts"));
      operations.push({ action: "disconnect", ...insert },
        { action: "connect", from: insert.from, to: { node: id, port: input } },
        { action: "connect", from: { node: id, port: output }, to: insert.to });
    }
    submit(operations, id);
  }
  const defaultName = (choice.name || kind).replace(/\W/g, "_").toLowerCase();
  let uniqueName = defaultName;
  for (let suffix = 2; graph.nodes.some(node => node.id === uniqueName || node.definition === uniqueName + "_module") ||
    graph.definitions.some(definition => definition.id === uniqueName + "_module"); suffix++) uniqueName = defaultName + "_" + suffix;
  const defaults = choice.initial || {};
  const sharedUses = replace && graph.nodes.filter(node => node.definition === replace.definition).length;
  return <Dialog title={t(replace ? "replaceOperator" : "newNode") + " · " + (choice.name || t(kind))} close={close} t={t}>
    <form onSubmit={event => { try { save(event); } catch (error) { event.preventDefault(); submit(null, null, error); } }} className="form">
      {insert && <p className="route-preview">{portName(insert.from)} → {t("newNode")} → {portName(insert.to)}</p>}
      {replace && <p className="route-preview">{replace.label || replace.id} · {t("replacementScope")} {sharedUses}</p>}
      {!replace && <label>{t("id")}<input name="id" defaultValue={uniqueName} required autoFocus /></label>}
      <details className="advanced-fields" open={!insert && !replace}><summary>{t("graphPorts")}</summary>
      {!replace && <label>{t("label")}<input name="label" /></label>}
      <div className="field-row">
        {!replace && kind !== "input" && <label>{t("inputs")}<input name="inputs" value={inputs} onChange={event => setInputs(event.target.value)} required /></label>}
        {!replace && kind !== "output" && <label>{t("outputs")}<input name="outputs" value={outputs} onChange={event => setOutputs(event.target.value)} required /></label>}
      </div>
      </details>
      {insert && <div className="field-row">
        {list(inputs).length > 1 && <label>{t("insertInput")}<select name="wireInput" required>
          <option value="">{t("choose")}</option>{list(inputs).map(port => <option key={port}>{port}</option>)}
        </select></label>}
        {list(outputs).length > 1 && <label>{t("insertOutput")}<select name="wireOutput" required>
          <option value="">{t("choose")}</option>{list(outputs).map(port => <option key={port}>{port}</option>)}
        </select></label>}
      </div>}
      {kind === "call" && <details className="advanced-fields"><summary>{t("sharing")}</summary><label>{t("sharing")}<select value={shared} onChange={e => setShared(e.target.value)}>
        <option value="">{t("share")}</option>
        {graph.definitions.map(def => <option key={def.id}>{def.id}</option>)}
      </select></label></details>}
      {kind === "call" && !shared && <>
        <label>{t("component")}<input name="factory" defaultValue={choice.factory || ""} placeholder="module:Constructor" required readOnly={!!choice.factory && !!insert} /></label>
        {Object.entries(choice.params || {}).map(([key, value]) => <label key={key}>{key}
          <input name={"parameter:" + key} placeholder={value.default !== undefined ? JSON.stringify(value.default) : "JSON"} required={!!value.required} />
        </label>)}
        {Object.keys(defaults).length > 0 && <p className="template-parameters">
          {Object.entries(defaults).map(([name, value]) => <span key={name}>{name} <strong>{JSON.stringify(value)}</strong></span>)}
        </p>}
        <label>{t("parameters")}<textarea name="params" placeholder="{}" rows={insert ? 2 : 3} /></label>
      </>}
      <footer><button type="button" onClick={close}>{t("cancel")}</button><button className="primary">{t(replace ? "replaceOperator" : "addNode")}</button></footer>
    </form>
  </Dialog>;
}

function WireEditor({ graph, selected, endpoint, change, close, t }) {
  const from = graph.nodes.flatMap(node => node.outputs.map(port => [portValue(node.id, port), node.id + " · " + port]));
  const to = graph.nodes.flatMap(node => node.inputs.map(port => [portValue(node.id, port), node.id + " · " + port]));
  const defaults = selected || (endpoint ? { [endpoint.direction === "out" ? "from" : "to"]: { node: endpoint.node, port: endpoint.port } } : {});
  return <Dialog title={selected ? t("reconnect") : t("connect")} close={close} t={t}>
    <form className="form" onSubmit={event => {
      event.preventDefault();
      const data = new FormData(event.currentTarget);
      const newEdge = { from: JSON.parse(data.get("from")), to: JSON.parse(data.get("to")) };
      const ops = selected ? [{ action: "disconnect", ...selected }] : [];
      change([...ops, { action: "connect", ...newEdge }]);
    }}>
      <label>{t("from")}<select name="from" required defaultValue={defaults.from ? JSON.stringify(defaults.from) : ""}>
        <option value="">{t("choose")}</option>{from.map(([value, label]) => <option value={value} key={value}>{label}</option>)}
      </select></label>
      <label>{t("to")}<select name="to" required defaultValue={defaults.to ? JSON.stringify(defaults.to) : ""}>
        <option value="">{t("choose")}</option>{to.map(([value, label]) => <option value={value} key={value}>{label}</option>)}
      </select></label>
      <footer><button className="primary">{t("apply")}</button></footer>
    </form>
  </Dialog>;
}

function BranchEditor({ graph, copy, initialNodes = [], close, edit, t }) {
  return <Dialog title={t(copy ? "copyBranch" : "addGroup")} close={close} t={t}>
    <form className="form" onSubmit={event => {
      event.preventDefault();
      const fields = new FormData(event.currentTarget);
      const id = fields.get("id").trim();
      const selected = new Set(fields.getAll("nodes"));
      if (!selected.size) return edit(null, new Error(t("selectBranch")));
      if (!copy) return edit([{ action: "add_group", group: { id, nodes: [...selected] } }]);
      const operations = [...selected].map(node => ({ action: "copy_node", id: node, new_id: id + "_" + node }));
      if (fields.get("independent")) {
        const definitions = new Set(graph.nodes.filter(node => selected.has(node.id)).flatMap(node =>
          [node.definition, ...(node.dtype_definitions || [])].filter(Boolean)));
        for (const definition of graph.definitions.filter(row => definitions.has(row.id))) {
          operations.unshift({ action: "add_definition", definition: { ...definition, id: id + "_" + definition.id } });
        }
        for (const node of graph.nodes.filter(row => selected.has(row.id) && row.definition)) {
          const changes = { definition: id + "_" + node.definition };
          if (node.dtype_definitions) changes.dtype_definitions = node.dtype_definitions.map(name => id + "_" + name);
          operations.push({ action: "update_node", id: id + "_" + node.id, changes });
        }
      }
      for (const edge of graph.edges) {
        if (selected.has(edge.from.node) && selected.has(edge.to.node)) {
          operations.push({ action: "connect",
            from: { ...edge.from, node: id + "_" + edge.from.node },
            to: { ...edge.to, node: id + "_" + edge.to.node },
          });
        }
      }
      edit(operations);
    }}>
      <label>{t("id")}<input name="id" required /></label>
      {copy && <label className="check-row"><input type="checkbox" name="independent" />{t("independentCopy")}</label>}
      <div className="node-checklist">{graph.nodes.map(node => <label key={node.id} className="check-row">
        <input type="checkbox" name="nodes" value={node.id} defaultChecked={initialNodes.includes(node.id)} />{node.label || node.id}
      </label>)}</div>
      <footer><button className="primary">{t(copy ? "copyBranch" : "addGroup")}</button></footer>
    </form>
  </Dialog>;
}

function Inspection({ graph, selection, edit, showWire, showOrder, fields, preview, observed, inspect, impact, openSource, handOff, compact = false, t }) {
  const definitionForm = React.useId();
  const [inlineError, setInlineError] = useState("");
  const node = graph.nodes.find(node => node.id === selection.node);
  const edge = graph.edges.find(edge => selection.edge && edgeKey(edge) === edgeKey(selection.edge));
  const definition = node && graph.definitions.find(def => def.id === node.definition);
  if (edge) return <section className="inspector">
    <div className="panel-title"><h2>{t("connection")}</h2></div>
    <dl className="facts"><dt>{t("from")}</dt><dd>{edge.from.node}.{edge.from.port}</dd><dt>{t("to")}</dt><dd>{edge.to.node}.{edge.to.port}</dd></dl>
    {observed?.graph_port_shapes?.[edge.from.node]?.[edge.from.port] && <dl className="facts tensor-facts">
      <dt>{t("observedShape")}</dt><dd>[{observed.graph_port_shapes[edge.from.node][edge.from.port].join(", ")}]</dd>
    </dl>}
    <div className="panel-actions"><button onClick={() => showWire(edge)}>{t("reconnect")}</button>
      <button onClick={() => handOff(edge.to.node, edge.from.node + "." + edge.from.port + " → " + edge.to.node + "." + edge.to.port)}>{t("externalHandoff")}</button>
      <button className="danger" onClick={() => edit([{ action: "disconnect", ...edge }])}>{t("removeLink")}</button></div>
  </section>;
  return <section className="inspector">
    <div className="panel-title"><h2>{node?.label || node?.id || t("selected")}</h2></div>
    {!node ? <p className="panel-empty">{t("selectHint")}</p> : <>
      <div className="selected-kind"><span className={"kind-pill " + node.kind}>{t(node.kind) || node.kind}</span></div>
      {!compact && <div className="panel-actions"><button onClick={() => handOff(node.id, node.label || node.id)}>{t("externalHandoff")}</button></div>}
      {(!compact || !definition) && <form className="form inspector-form" key={node.id + JSON.stringify(node)} onSubmit={event => {
        event.preventDefault();
        const form = new FormData(event.currentTarget);
        const changes = { label: form.get("label")?.trim() || null };
        if (form.get("inputs") !== null) changes.inputs = list(form.get("inputs"));
        if (form.get("outputs") !== null) changes.outputs = list(form.get("outputs"));
        if (node.kind === "input") {
          try {
            const nextFields = Object.fromEntries((changes.outputs || node.outputs)
              .map(port => [port, form.get("field:" + port)])
              .filter(([, field]) => field));
            if (fields) changes.data_fields = nextFields;
            const shape = form.get("shape").trim();
            const raw = shape ? JSON.parse(shape) : null;
            if (raw && (!Array.isArray(raw) || raw.some(item => item !== null && (!Number.isSafeInteger(item) || item < 1)))) {
              throw new Error(t("invalidShape"));
            }
            const port = node.outputs[0];
            if (raw) changes.output_shapes = { ...(node.output_shapes || {}), [port]: raw };
            if (form.get("dtype").trim()) changes.output_dtypes = { ...(node.output_dtypes || {}), [port]: form.get("dtype").trim() };
          } catch (error) { return edit(null, error); }
        }
        edit([{ action: "update_node", id: node.id, changes }]);
      }}>
        <label>{t("label")}<input name="label" defaultValue={node.label || ""} /></label>
        {node.inputs.length > 0 && <label>{t("inputs")}<input name="inputs" defaultValue={node.inputs.join(",")} /></label>}
        {node.outputs.length > 0 && <label>{t("outputs")}<input name="outputs" defaultValue={node.outputs.join(",")} /></label>}
        {node.kind === "input" && <>
          <label>{t("shape")}<input name="shape" placeholder="[null, null, 2]" defaultValue={node.output_shapes?.[node.outputs[0]] ? JSON.stringify(node.output_shapes[node.outputs[0]]) : ""} /></label>
          <label>{t("dtype")}<input name="dtype" placeholder="float32" defaultValue={node.output_dtypes?.[node.outputs[0]] || ""} /></label>
          {graph.data && <button type="button" onClick={preview}>{t("readFields")}</button>}
          {fields && node.outputs.map(port => <label key={port}>{t("boundField")} · {port}
            <select name={"field:" + port} defaultValue={node.data_fields?.[port] || ""}>
              <option value="">{t("usePortName")}</option>
              {node.data_fields?.[port] && !fields.inputs?.[node.data_fields[port]] &&
                <option>{node.data_fields[port]}</option>}
              {Object.entries(fields.inputs || {}).map(([name, spec]) => <option key={name} value={name}>{name} · {spec.dtype} [{spec.shape.join(", ")}]</option>)}
            </select>
          </label>)}
        </>}
        <button>{t("apply")}</button>
      </form>}
      {node.kind === "output" && <form className="form inspector-form" key={node.id + JSON.stringify(node.draft_rules)} onSubmit={event => {
        event.preventDefault();
        const form = new FormData(event.currentTarget);
        const port = node.inputs[0];
        const prior = (node.draft_rules?.[port] || []).filter(rule => rule.kind !== "finite");
        const mode = form.get("finite");
        const rules = mode ? [...prior, { kind: "finite", mode }] : prior;
        edit([{ action: "update_node", id: node.id, changes: {
          semantics: form.get("semantic").trim() ? { [port]: form.get("semantic").trim() } : null,
          draft_rules: rules.length ? { ...node.draft_rules, [port]: rules } : null,
        } }]);
      }}>
        <h3>{t("guard")}</h3>
        <label>{t("semantic")}<input name="semantic" defaultValue={node.semantics?.[node.inputs[0]] || ""} /></label>
        <label>{t("finite")}<select name="finite" defaultValue={node.draft_rules?.[node.inputs[0]]?.find(rule => rule.kind === "finite")?.mode || ""}>
          <option value="">{t("choose")}</option><option value="observe">{t("observe")}</option><option value="require">{t("require")}</option>
        </select></label>
        {observed?.supervision?.rules?.filter(rule => rule.port === "outputs[" + JSON.stringify(node.output_name || node.id) + "]").map(rule =>
          <div key={rule.rule_id} className="review-line">{rule.kind} · {t("evaluatedSteps")} {rule.steps_observed} · {t("violations")} {rule.violation_count}</div>)}
        <button>{t("apply")}</button>
      </form>}
      {definition?.factory === "model_maven:imported_model" && <section className="inspector-form">
        <ImportedCalls params={definition.params} openSource={openSource} t={t}
          change={(params, error) => edit(params && [{ action: "update_definition", id: definition.id, changes: { params } }], error)} />
      </section>}
      {definition && definition.factory !== "model_maven:imported_model" && <form id={definitionForm} className="form inspector-form" key={definition.id + JSON.stringify(definition.params)} onSubmit={event => {
        event.preventDefault();
        const form = new FormData(event.currentTarget);
        try {
          const extras = jsonObject(form.get("params"));
          const params = {};
          for (const [key, current] of Object.entries(definition.params || {})) {
            const raw = form.get("parameter:" + key);
            if (raw === null) continue;
            params[key] = typeof current === "string" ? String(raw) : JSON.parse(raw);
          }
          setInlineError("");
          edit([{ action: "update_definition", id: definition.id, changes: { params: { ...params, ...extras } } }]);
        } catch (error) { setInlineError(error.message); }
      }}>
        <h3>{t("parameters")}</h3><code>{definition.factory}</code>
        {Object.entries(definition.params || {}).map(([key, value]) => <label key={key}>{key}
          {typeof value === "boolean" ? <select name={"parameter:" + key} defaultValue={String(value)}><option>true</option><option>false</option></select>
            : <input name={"parameter:" + key} type={typeof value === "number" ? "number" : "text"}
              step="any" defaultValue={typeof value === "string" ? value : JSON.stringify(value)} />}
        </label>)}
        {compact ? <details className="advanced-fields"><summary>{t("advancedOptions")}</summary>
          <label>{t("additionalParameters")}<textarea name="params" rows={2} placeholder="{}" /></label>
        </details> : <label>{t("additionalParameters")}<textarea name="params" rows={2} placeholder="{}" /></label>}
        {inlineError && <p role="alert" className="error">{inlineError}</p>}
        {compact ? <CardSubmit form={definitionForm} className="primary">{t("apply")}</CardSubmit> : <button>{t("apply")}</button>}
      </form>}
      {definition && <details className="inspector-form" open={!compact}><summary>{t("affectedBlocks")}</summary>
        <button onClick={() => inspect(node.id)}>{t("inspectImpact")}</button>
        {impact?.selection === node.id && <div className="result">
          <p>{t("affectedBlocks")} · {(impact.affected_nodes || []).length}</p>
          {Object.values(impact.observed_factories || {}).map(item => <button key={item.path + item.line}
            onClick={() => openSource(item.path, item.line, item.sha256)}>{t("openVerifiedSource")} · {item.path}:{item.line}</button>)}
        </div>}
      </details>}
      <div className="panel-actions">
        <button onClick={() => showWire(null)}>{t("connect")}</button>
        {node.kind === "call" && <button onClick={() => showOrder(node.id)}>{t("moveBefore")}</button>}
        <button className="danger" onClick={() => {
          if (window.confirm(t("confirmRemove"))) edit([{ action: "remove_node", id: node.id, cascade: true }]);
        }}>{t("delete")}</button>
      </div>
    </>}
  </section>;
}

function RunSummary({ result, t, locate, upstream }) {
  if (!result) return null;
  const entries = Object.entries({
    ...(result.graph_metrics || {}), ...(result.mean_metrics || {}), ...(result.mean_losses || {}),
  });
  return <div className="result">
    {result.diagnostic && <p className="error" role="alert">{result.diagnostic}</p>}
    {result.diagnostic && locate && <div className="command-row">
      <button className="primary" onClick={locate}>{t("locateFailure")} · {result.possible_node_id}</button>
      {upstream && <button onClick={upstream.perform}>{t("inspectProducer")} · {upstream.id}</button>}
    </div>}
    {result.input_digest && <div className="result-header"><span className={result.diagnostic ? "status-light off" : "success-dot"} />{t("observed")}
      <code title={result.input_digest}>{result.input_digest.slice(0, 12)}</code>
    </div>}
    {entries.length > 0 && <dl className="metrics">{entries.map(([key, metric]) =>
      <div key={key}><dt>{key}</dt><dd>{(metric?.value ?? metric)?.toString()}</dd></div>
    )}</dl>}
    {Object.keys(result.target_observations || {}).length > 0 && <dl className="facts">
      {Object.entries(result.target_observations).map(([key, value]) =>
        <React.Fragment key={key}><dt>{key}</dt><dd>{value.dtype} [{value.shape?.join(", ")}]</dd></React.Fragment>)}
    </dl>}
    {result.contract_review?.map(item => <div className="review-line" key={item.id}>{item.id} <strong>{item.status}</strong></div>)}
    {result.optimizer_updates !== undefined && <span className="review-line">{t("trial")} · {result.optimizer_updates}</span>}
  </div>;
}

function DataPanel({ graph, edit, observed, fields, preview, capture, catalog, schedulers, discover, selectNode, request, busy, t }) {
  const [message, setMessage] = useState("");
  const [trainingEdit, setTrainingEdit] = useState(null);
  const [optimizer, setOptimizer] = useState(graph.training?.optimizer?.factory || "");
  const targets = Object.keys(fields?.targets || observed?.target_observations || {});
  const outputs = graph.nodes.filter(node => node.kind === "output");
  const inputs = graph.nodes.filter(node => node.kind === "input");
  const [objective, setObjective] = useState(null);
  const [schedule, setSchedule] = useState(graph.training?.scheduler?.factory || "");
  const optimizerParams = factoryParameters(catalog.find(item => item.reference === optimizer), ["params"]);
  const schedulerParams = factoryParameters(schedulers.find(item => item.reference === schedule), ["optimizer"]);
  const bindings = inputs.flatMap(node => node.outputs.map(port => ({ node: node.id, port,
    field: node.data_fields?.[port] || (node.outputs.length === 1 ? node.id : node.id + "." + port),
    explicit: !!node.data_fields?.[port],
  })));
  const [editSources, setEditSources] = useState(false);
  const [editObjective, setEditObjective] = useState(false);
  const selectedLoss = graph.objectives?.[objective];
  const missing = fields ? inputs.flatMap(node => node.outputs.map(port => {
    const name = node.data_fields?.[port] || (node.outputs.length === 1 ? node.id : node.id + "." + port);
    const spec = fields.inputs?.[name];
    const shape = node.output_shapes?.[port];
    const dtype = node.output_dtypes?.[port];
    const issue = !spec ? t("missingDataField") : (shape && (shape.length !== spec.shape.length || shape.some((dim, i) => dim !== null && dim !== spec.shape[i]))) ||
      (dtype && dtype !== spec.dtype) ? t("incompatibleDataField") : null;
    return issue ? { node: node.id, port, name, issue } : null;
  }).filter(Boolean)) : [];
  return <div className="stage-layout"><section className="stage-card">
    <h2>{t("bindingOverview")}</h2>
    <p>{graph.data?.factory || t("noData")}</p>
    <ul className="binding-list">{bindings.map(({ node, port, field, explicit }) => {
      const issue = missing.find(item => item.node === node && item.port === port);
      const connected = graph.data && !issue && (explicit || fields?.inputs?.[field]);
      return <li key={node + ":" + port}><button onClick={() => selectNode(node, port)}>
        <strong>{node}.{port}</strong><span>{issue?.issue || (connected ? field : t("bindingNeeded"))}</span>
      </button></li>;
    })}</ul>
    <div className="command-row"><button type="button" className="primary" onClick={capture} disabled={!graph.data || busy}>{t("inspectData")}</button>
      <button type="button" aria-expanded={editSources} onClick={() => setEditSources(!editSources)}>{t("dataSource")}</button></div>
    {editSources && <div className="form">
    <DataSources graph={graph} request={request} edit={edit} t={t} />
    <form className="form" key={JSON.stringify(graph.data)} onSubmit={event => {
      event.preventDefault();
      const fields = new FormData(event.currentTarget);
      try {
        edit([{ action: "update_graph", changes: { data: {
          factory: fields.get("factory").trim(), ...(fields.get("binding") ? { binding: fields.get("binding") } : {}), params: jsonObject(fields.get("params")),
        } } }]);
        setMessage("");
      } catch (error) { setMessage(error.message); }
    }}>
      <label>{t("dataFactory")}<input name="factory" required placeholder="dataset:batch" defaultValue={graph.data?.factory || ""} /></label>
      <div className="field-row">
        <label>{t("binding")}<select name="binding" defaultValue={graph.data?.binding || "envelope"}>
          <option>envelope</option><option value="">{t("bindingAuto")}</option><option>single-raw</option><option>single</option><option>args</option><option>kwargs</option>
        </select></label>
      </div>
      <label>{t("parameters")}<textarea name="params" rows={4} defaultValue={stringify(graph.data?.params || {})} /></label>
      {message && <p className="error" role="alert">{message}</p>}
      <footer><button type="submit" disabled={busy}>{t("editBinding")}</button></footer>
    </form></div>}
    <details open={!!fields}>
      <summary>{t("dataFields")}</summary>
      <button onClick={preview} disabled={!graph.data || busy}>{t("readFields")}</button>
      {fields && <dl className="facts">
        {Object.entries(fields.inputs || {}).map(([name, spec]) => <React.Fragment key={name}>
          <dt>{name}</dt><dd>{spec.dtype} [{spec.shape.join(", ")}]
            {!graph.nodes.some(node => node.id === name) && <button onClick={() => edit([{ action: "add_node", node: {
              id: name, kind: "input", inputs: [], outputs: ["value"],
              output_shapes: { value: spec.shape.map((dim, i) => i === 0 ? null : dim) },
              output_dtypes: { value: spec.dtype },
            } }])}>{t("addPort")}</button>}
          </dd>
        </React.Fragment>)}
      </dl>}
    </details>
    {missing.length > 0 && <ul className="compact-list" aria-label={t("dataFields")}>{missing.map(issue =>
      <li key={issue.node + ":" + issue.port}><button onClick={() => selectNode(issue.node)}>
        {issue.node}.{issue.port} · {issue.issue} ({issue.name})
      </button></li>)}</ul>}
    <RunSummary result={observed} t={t} />
    <AugmentSection request={request} t={t} />
  </section><section className="stage-card">
    <h2>{t("trainingSettings")}</h2>
    <div className="command-row">
      <button type="button" aria-expanded={editObjective} onClick={() => { setEditObjective(!editObjective); setObjective(null); }}>{t("objective")}</button>
    </div>
    {editObjective && <form className="form" key={objective ?? "new"} onSubmit={event => {
      event.preventDefault();
      const fields = new FormData(event.currentTarget);
      try {
        const value = {
          output: fields.get("output"), target: fields.get("target").trim(), loss: fields.get("loss").trim(),
          loss_params: jsonObject(fields.get("params")), weight: Number(fields.get("weight")),
        };
        const operations = objective === null ? [{ action: "add_objective", objective: value }] : [{
          action: "update_graph", changes: { objectives: graph.objectives.map((row, i) => i === objective ? value : row) },
        }];
        edit(operations, null, () => { setObjective(null); setEditObjective(false); });
      } catch (error) { setMessage(error.message); }
    }}>
      <label>{t("modelOutput")}<select name="output" required defaultValue={selectedLoss?.output}>{outputs.map(node => <option key={node.id}>{node.id}</option>)}</select></label>
      <label>{t("labelTarget")}<input name="target" list="observed-targets" required defaultValue={selectedLoss?.target} /></label>
      <datalist id="observed-targets">{targets.map(name => <option key={name} value={name} />)}</datalist>
      <label>{t("loss")}<input name="loss" list="available-losses" required placeholder="mse / losses:custom_loss" defaultValue={selectedLoss?.loss} /></label>
      <datalist id="available-losses"><option value="cross_entropy" /><option value="mse" /></datalist>
      <label>{t("parameters")}<textarea name="params" placeholder="{}" rows={2} defaultValue={selectedLoss?.loss_params ? stringify(selectedLoss.loss_params) : ""} /></label>
      <input type="hidden" name="weight" value={selectedLoss?.weight ?? 1} />
      <button disabled={!outputs.length}>{t(objective === null ? "objective" : "apply")}</button>
      {objective !== null && <button type="button" onClick={() => setObjective(null)}>{t("cancel")}</button>}
    </form>}
    <ol className="compact-list">{(graph.objectives || []).map((item, i) => <li key={i}>
      <button onClick={() => { setObjective(i); setEditObjective(true); }}>{item.output} → {item.loss} · {item.target}</button>
      <button className="danger" onClick={() => edit([{ action: "update_graph", changes: { objectives: graph.objectives.filter((_, row) => row !== i) } }], null, () => setObjective(null))}>{t("delete")}</button>
    </li>)}</ol>
    <button className="configuration-row" aria-expanded={trainingEdit === "optimizer"} onClick={() => {
      setOptimizer(graph.training?.optimizer?.factory || ""); setTrainingEdit(trainingEdit === "optimizer" ? null : "optimizer");
    }}><span>{t("optimizer")}</span><strong>{labelFactory(graph.training?.optimizer?.factory) || t("choose")}</strong></button>
    {trainingEdit === "optimizer" && <form className="form" key={JSON.stringify(graph.training)} onSubmit={event => {
      event.preventDefault();
      const fields = new FormData(event.currentTarget);
      try {
        edit([{ action: "update_graph", changes: { training: {
          ...(graph.training || {}), mode: graph.training?.mode || "managed-step",
          optimizer: { factory: optimizer, params: readFactoryParameters(fields, optimizerParams, jsonObject(fields.get("params"))) },
        } } }], null, () => setTrainingEdit(null));
      } catch (error) { setMessage(error.message); }
    }}>
      <FactoryChoice caption={t("optimizer")} items={catalog} selected={optimizer} choose={setOptimizer}
        discover={() => discover("optimizer")} field="factory" t={t} />
      <TypedParameters key={optimizer} items={optimizerParams} initial={graph.training?.optimizer?.factory === optimizer ? graph.training.optimizer.params : {}} t={t} />
      <details><summary>{t("additionalParameters")}</summary><label>{t("parameters")}<textarea rows={2} name="params"
        defaultValue={stringify(graph.training?.optimizer?.params || {})} /></label></details>
      <footer><button disabled={!optimizer}>{t("apply")}</button></footer>
    </form>}
    <button className="configuration-row" aria-expanded={trainingEdit === "scheduler"} onClick={() => {
      setSchedule(graph.training?.scheduler?.factory || ""); setTrainingEdit(trainingEdit === "scheduler" ? null : "scheduler");
    }}><span>{t("scheduler")}</span><strong>{labelFactory(graph.training?.scheduler?.factory) || t("choose")}</strong></button>
    {trainingEdit === "scheduler" && <form className="form" key={JSON.stringify(graph.training?.scheduler)} onSubmit={event => {
      event.preventDefault();
      const fields = new FormData(event.currentTarget);
      const factory = fields.get("schedule").trim();
      const timing = fields.get("timing");
      try {
        const scheduler = factory ? { factory, event: timing, params: readFactoryParameters(fields, schedulerParams, jsonObject(fields.get("params"))),
          ...(timing !== "update" && { metric: fields.get("metric").trim() }),
          ...(timing === "validation" && { validation_split: "validation" }),
        } : undefined;
        const training = { ...graph.training, mode: graph.training?.mode || "managed-step", scheduler };
        edit([{ action: "update_graph", changes: { training } }], null, () => setTrainingEdit(null));
      } catch (error) { setMessage(error.message); }
    }}>
      <FactoryChoice caption={t("scheduler")} items={schedulers} selected={schedule} choose={setSchedule}
        discover={() => discover("scheduler")} field="schedule" t={t} />
      <TypedParameters key={schedule} items={schedulerParams} initial={graph.training?.scheduler?.factory === schedule ? graph.training.scheduler.params : {}} t={t} />
      <label>{t("scheduleEvent")}<select name="timing" defaultValue={graph.training?.scheduler?.event || "update"}>
        {["update", "metric", "validation"].map(value => <option key={value}>{value}</option>)}
      </select></label>
      <label>{t("metric")}<input name="metric" defaultValue={graph.training?.scheduler?.metric || ""} /></label>
      <details><summary>{t("additionalParameters")}</summary><label>{t("parameters")}<textarea rows={2} name="params" defaultValue={stringify(graph.training?.scheduler?.params || {})} /></label></details>
      <footer><button type="button" onClick={() => discover("scheduler")}>{t("discovery")}</button><button>{t("apply")}</button></footer>
    </form>}
  </section></div>;
}

function App() {
  const [language, setLanguage] = useState(() => localStorage.getItem("maven.language") || "auto");
  const [typography, setTypography] = useState(() => localStorage.getItem("maven.typography") || "standard");
  const [motion, setMotion] = useState(() => localStorage.getItem("maven.motion") || "system");
  const [theme, setTheme] = useState(() => localStorage.getItem("maven.theme") || "system");
  const [systemDark, setSystemDark] = useState(() => matchMedia("(prefers-color-scheme: dark)").matches);
  const appearance = theme === "system" ? (systemDark ? "dark" : "light") : theme;
  const [languageCode, strings] = locale(language);
  const t = key => strings[key] || key;
  const [state, setState] = useState(null);
  const link = useRef(new URLSearchParams(location.search));
  const [stage, setStage] = useState(() => linkedStage(link.current) || "design");
  const [handoff, setHandoff] = useState({});
  const [experimentKind, setExperimentKind] = useState("mechanism");
  const [recommendedResult, setRecommendedResult] = useState(null);
  const [selection, setSelection] = useState(() => ({ node: new URLSearchParams(location.search).get("node") }));
  const [reveal, setReveal] = useState(null);
  const [status, setStatus] = useState(null);
  const [pending, setPending] = useState("");
  const [disconnected, setDisconnected] = useState(false);
  const [dialog, setDialog] = useState(null);
  const [menu, setMenu] = useState(null);
  const [details, setDetails] = useState(null);
  const [stageDrawer, setStageDrawer] = useState(null);
  const [decisionDrawer, setDecisionDrawer] = useState(() => link.current.get("view") === "design" && link.current.has("task"));
  const [decisionView, setDecisionView] = useState("review");
  const [conflict, setConflict] = useState(null);
  const [orbit, setOrbit] = useState(true);
  const [palette, setPalette] = useState(false);
  const [inspector, setInspector] = useState(false);
  const [orderMode, setOrderMode] = useState(false);
  const [selectionMode, setSelectionMode] = useState(false);
  const [collapsed, setCollapsed] = useState([]);
  const [source, setSource] = useState(null);
  const [fileText, setFileText] = useState("");
  const [previewWidth, setPreviewWidth] = useState(42);
  const [observed, setObserved] = useState(null);
  const [impact, setImpact] = useState(null);
  const [fields, setFields] = useState(null);
  const [capture, setCapture] = useState(null);
  const [runtimeRows, setRuntimeRows] = useState([]);
  const [optimizers, setOptimizers] = useState([]);
  const [schedulers, setSchedulers] = useState([]);
  const [operatorQuery, setOperatorQuery] = useState("");
  const [delivery, setDelivery] = useState(null);
  const [undoReview, setUndoReview] = useState(null);
  const [recentRun, setRecentRun] = useState(null);
  const [filename, setFilename] = useState("model_graph.py");
  const sequence = useRef(null);
  const live = useRef(false);
  const actionBusy = useRef(false);
  const trustedRuntime = useRef(false);
  const current = useRef(null);
  const project = state?.project_id;
  const graph = state?.graph;
  useEffect(() => {
    if (!state?.saved_revision || state.saved_revision === "absent" || !graph?.data) return;
    let active = true;
    let timer;
    const load = async () => {
      try {
        const data = await workspace({ action: "runs" });
        if (!active) return;
        const run = (data.runs || []).find(item => ["pending", "running", "stopping", "completed", "failed"].includes(item.status));
        setRecentRun(run || null);
        if (run && ["pending", "running", "stopping"].includes(run.status)) timer = setTimeout(load, 1800);
      } catch { /* Run details remain available from the Runs view. */ }
    };
    timer = setTimeout(load, 180);
    return () => { active = false; clearTimeout(timer); };
  }, [state?.saved_revision, graph?.data?.factory, stage]);
  const accept = useCallback(next => {
    if (current.current && next.sequence < current.current.sequence && next.saved_revision === current.current.saved_revision) return;
    const graph = { ...next.graph, nodes: next.graph.nodes.map(node => ({ inputs: [], outputs: [], ...node })) };
    const view = { ...next, graph };
    current.current = view;
    sequence.current = next.sequence;
    setState(view);
  }, []);
  function failure(error) {
    setStatus({ message: error.message === "LOCAL_SESSION_REQUIRED" ? t("session") : error.message, error: true });
  }

  useEffect(() => { document.documentElement.lang = languageCode; localStorage.setItem("maven.language", language); }, [languageCode, language]);
  useEffect(() => {
    const system = matchMedia("(prefers-color-scheme: dark)");
    const change = event => setSystemDark(event.matches);
    system.addEventListener("change", change);
    return () => system.removeEventListener("change", change);
  }, []);
  useEffect(() => { document.documentElement.dataset.theme = appearance; }, [appearance]);
  useEffect(() => { localStorage.setItem("maven.theme", theme); }, [theme]);
  useEffect(() => {
    document.documentElement.dataset.typography = typography;
    document.documentElement.dataset.motion = motion;
    localStorage.setItem("maven.typography", typography);
    localStorage.setItem("maven.motion", motion);
  }, [typography, motion]);
  function reload() { return workspace().then(accept); }

  useEffect(() => {
    live.current = true;
    let stream;
    function connect(after) {
      stream?.close();
      stream = new EventSource("/api/events?after=" + after);
      const refresh = event => {
        if (event.type === "edit" && Number(event.lastEventId) <= sequence.current) return;
        workspace().then(next => { if (live.current) accept(next); }).catch(failure);
      };
      stream.addEventListener("edit", refresh);
      stream.addEventListener("refresh", refresh);
      stream.addEventListener("unavailable", () => setDisconnected(true));
      stream.onopen = () => setDisconnected(false);
      stream.onerror = () => setDisconnected(true);
    }
    const offline = () => setDisconnected(true);
    function reconnect() {
      workspace().then(next => {
        if (!live.current) return;
        accept(next);
        connect(next.sequence);
      }).catch(failure);
    }
    window.addEventListener("offline", offline);
    window.addEventListener("online", reconnect);
    bootstrap().then(() => workspace()).then(initial => {
      if (!live.current) return;
      const layout = savedLayout(initial.project_id);
      setPalette(layout.palette ?? false);
      setInspector(layout.inspector ?? false);
      setOrbit(layout.orbit ?? true);
      setCollapsed(Array.isArray(layout.collapsed) ? layout.collapsed : []);
      setPreviewWidth(layout.previewWidth ?? 42);
      if (!linkedStage(link.current) && stages.includes(layout.stage)) setStage(layout.stage);
      const recovered = link.current.get("node") || layout.node;
      if (typeof recovered === "string" && initial.graph.nodes.some(node => node.id === recovered)) {
        setSelection(link.current.has("node") ? { node: recovered } : layout.selection || { node: recovered });
        if (link.current.has("node")) setReveal({ node: recovered });
      }
      if (!recovered && !linkedStage(link.current) && layout.selection?.edge) setSelection(layout.selection);
      accept(initial);
      if (layout.source?.kind === "generated") {
        workspace({ action: "generate", base: initial.revision }).then(result => {
          if (live.current) setSource({ kind: "generated", text: result.source, map: result.node_lines, revision: initial.revision });
        }).catch(() => {});
      } else if (layout.source?.kind === "file") {
        workspace({ action: "open_source", file: layout.source.file }).then(result => {
          if (!live.current) return;
          setSource({ kind: "file", file: result.file || layout.source.file, text: result.source, revision: result.revision, line: layout.source.line });
          setFileText(result.source);
        }).catch(() => {});
      }
      setCapture(localStorage.getItem("maven.capture." + initial.project_id) || null);
      workspace({ action: "latest_capture" }).then(result => {
        if (live.current && result.capture) {
          setCapture(result.capture);
          if (result.observation) setObserved(previous => previous ?? result.observation);
        }
      }).catch(() => {});
      connect(initial.sequence);
    }).catch(failure);
    return () => {
      live.current = false;
      stream?.close();
      window.removeEventListener("offline", offline);
      window.removeEventListener("online", reconnect);
    };
  }, [accept]);

  useEffect(() => {
    if (!project) return;
    try {
      localStorage.setItem("maven.layout." + project, JSON.stringify({
        stage, orbit, palette, inspector, collapsed, previewWidth, selection, node: selection.node,
        source: source && { kind: source.kind, file: source.file, line: source.line },
      }));
    } catch { /* The current layout remains usable in this tab. */ }
    const url = new URL(location.href);
    url.searchParams.set("view", stage);
    history.replaceState(null, "", url);
  }, [project, stage, orbit, palette, inspector, collapsed, previewWidth, selection, source]);

  const select = useCallback(next => {
    setSelection(next);
    const url = new URL(location.href);
    if (next.node) url.searchParams.set("node", next.node);
    else url.searchParams.delete("node");
    history.replaceState(null, "", url);
  }, []);

  const openMenu = useCallback((event, target, trigger) => {
    if (event.type === "contextmenu" && event.target.closest("input, textarea, select, [contenteditable=true]")) return;
    event.preventDefault();
    event.stopPropagation();
    if (target.node || target.edge || target.nodes) select(target);
    const origin = trigger || event.target.closest("button, .react-flow__node, .react-flow__edge") || event.currentTarget;
    setMenu({ target, point: anchor(event, origin) });
  }, [select]);

  const openDetails = useCallback((event, target, trigger) => {
    event.preventDefault();
    event.stopPropagation();
    select(target);
    const origin = trigger || event.target.closest("button, .react-flow__node, .react-flow__edge") || event.currentTarget;
    setDetails({ target, point: anchor(event, origin), base: current.current.revision, graph: current.current.graph });
  }, [select]);

  function closeDetails(focus = true) {
    const trigger = details.point.trigger;
    setDetails(null);
    if (focus) restoreFocus(trigger);
  }

  useEffect(() => {
    function shortcut(event) {
      if (!(event.metaKey || event.ctrlKey) || event.altKey || event.key.toLowerCase() !== "k" ||
          event.target.closest("input, textarea, select, [contenteditable=true]")) return;
      event.preventDefault();
      setMenu(null);
      setDialog({ type: "commands" });
    }
    window.addEventListener("keydown", shortcut);
    return () => window.removeEventListener("keydown", shortcut);
  }, []);

  function revealNode(next) {
    setStageDrawer(null);
    select(next);
    setReveal(next);
    setStage("design");
  }

  async function run(label, action) {
    if (actionBusy.current) return;
    actionBusy.current = true;
    setStatus(null);
    setPending(label);
    try { return await action(); }
    catch (error) { failure(error); }
    finally { actionBusy.current = false; setPending(""); }
  }

  function executeEdit(operation, done, prior = current.current.graph) {
    return run(t("pending"), async () => {
      try {
        const result = await workspace(operation);
        accept(result.view);
        setConflict(null);
        setDelivery(null);
        setDialog(null);
        setStatus({ message: t("saved") });
        if (done) done(result.view);
      } catch (error) {
        if (error.report?.data?.view && operation.action === "edit") {
          setConflict({ view: error.report.data.view, operation, done, prior, decisions: {} });
        } else throw error;
      }
    });
  }

  function edit(operations, error, done, base = current.current.revision, prior = current.current.graph) {
    if (error) return failure(error);
    return executeEdit({ action: "edit", base, request_id: requestId(), operations }, done, prior);
  }
  function setHistory(action) {
    return executeEdit({ action, base: current.current.revision, request_id: requestId() });
  }
  function trustRuntime() {
    if (!trustedRuntime.current) trustedRuntime.current = window.confirm(t("trustSession"));
    return trustedRuntime.current;
  }
  function verify(trial = false, useCaptured = false) {
    if (!trustRuntime()) return;
    return run(trial ? t("trial") : t("probe"), async () => {
      const { revision, graph_identity } = current.current;
      let result;
      try {
        result = await workspace({ action: useCaptured || trial ? "verify_batch" : "capture_batch",
          base: revision, ...(useCaptured || trial ? { capture, trial } : {}) });
      } catch (error) {
        setObserved({ ...error.report?.data, diagnostic: error.message, graph_identity });
        throw error;
      }
      setObserved(result);
      if (result.capture) {
        setCapture(result.capture);
        localStorage.setItem("maven.capture." + state.project_id, result.capture);
      }
      return result;
    });
  }
  function previewData() {
    if (!trustRuntime()) return;
    return run(t("readFields"), async () => {
      const result = await workspace({ action: "preview_data", base: current.current.revision });
      setFields({ ...result.fields, binding: current.current.graph.data });
    });
  }
  function startRecommended(check) {
    setRecommendedResult(null);
    if (check === "forward") {
      setStage("checks");
      if (capture) verify(false, true);
      return;
    }
    const graph = current.current.graph;
    const weights = graph.data?.params?.split_weights;
    const splits = ["val", "test"].filter(name => Number(weights?.[name]) > 0);
    const contracts = (graph.contracts || []).filter(row => row.rule.kind === "masked_padding" && row.mode === "required");
    const direct = check === "heldout" && splits.length === 1 ? { kind: "holdout", split: splits[0] }
      : check === "invariance" && contracts.length === 1 ? { kind: "padding_contract", contract: contracts[0].id } : null;
    setExperimentKind(check === "heldout" ? "holdout" : "padding_contract");
    if (!direct || !capture) { setStage("checks"); return; }
    if (!window.confirm(t("trust"))) return;
    setStage("checks");
    return run(t("measureExperiment"), async () => {
      try {
        setRecommendedResult(await workspace({ action: "measure_experiment", base: current.current.revision, capture, check: direct }));
      } catch (error) {
        setRecommendedResult({ ...(error.report?.data || {}), error: error.message });
      }
    });
  }
  function reorder(node, anchor) {
    if (!anchor) return setDialog({ type: "order", node });
    const operations = [{ action: "move_before", node, anchor }];
    return previewChange(operations, t("reorder"), { type: "review-order" });
  }
  function previewChange(operations, title, options = {}) {
    const base = options.base || current.current.revision;
    return run(title, async () => {
      const result = await workspace({ action: "preview_edit", base, operations });
      setDialog({ type: "preview-edit", title, operations, preview: result.graph.edges, base, ...options });
    });
  }
  function showGenerated(force = false) {
    if (source?.kind === "generated" && !force) return setSource(null);
    return run(t("previewSource"), async () => {
      const base = current.current.revision;
      const result = await workspace({ action: "generate", base });
      setSource({ kind: "generated", text: result.source, map: result.node_lines, revision: base });
    });
  }
  function showFile(name, line, expected) {
    return run(t("openFile"), async () => {
      const result = await workspace({ action: "open_source", file: name });
      if (expected && expected !== result.revision) throw new Error(t("sourceChanged"));
      setSource({ kind: "file", file: name, text: result.source, revision: result.revision, line });
      setFileText(result.source);
      setDialog(null);
      setStage("design");
    });
  }
  function showCatalog(library, category, returnTo) {
    if (!window.confirm(t("trust"))) return;
    return run(t("discovery"), async () => {
      const result = await workspace({ action: "catalog", library, category });
      if (category === "optimizer" || category === "scheduler") {
        const items = (result.probes || []).flatMap(probe => category === "optimizer"
          ? probe.optimizer_catalog?.optimizers || [] : probe.scheduler_catalog?.schedulers || []);
        (category === "optimizer" ? setOptimizers : setSchedulers)(items);
        setDialog(null);
        return;
      }
      setRuntimeRows((result.probes || []).flatMap(probe => probe.operators || probe.operator_catalog?.operators || []).map(row => ({
        kind: "call", name: row.id || row.name || row.factory, factory: row.reference || row.entrypoint || row.factory,
        params: Object.fromEntries((row.signature?.parameters || []).filter(parameter =>
          ["POSITIONAL_OR_KEYWORD", "KEYWORD_ONLY"].includes(parameter.kind),
        ).map(parameter => [parameter.name, parameter])),
      })).filter(row => row.factory));
      setDialog(returnTo || null);
    });
  }

  function showStage(next) {
    setStageDrawer(null);
    setStage(next);
  }
  function handOff(node, label, inCanvas = false, measurement = null) {
    const target = new URL(location.href);
    target.searchParams.delete("task");
    history.replaceState(null, "", target);
    select({ node });
    setHandoff({ intent: measurement ? label : t("externalReviewFocus") + " " + label, measurement, base: state.revision });
    if (inCanvas) { setStageDrawer(null); setDetails(null); setDecisionView("review"); setDecisionDrawer(true); setStage("design"); }
    else setStage("ai");
  }

  function reviewDelivery() {
    return run(t("reviewDelivery"), async () => setDelivery(await workspace({
      action: "review_delivery", base: state.revision, source: filename,
    })));
  }

  function confirmDelivery() {
    return run(t("deliver"), async () => {
      const result = await workspace({
        action: "confirm_delivery", base: state.revision, source: filename, plan: delivery.plan_revision,
        capture: delivery.plan.protection_required ? capture : null,
      });
      if (result.view) accept(result.view);
      setDelivery(null);
      setStatus({ message: t("deliver") + " ✓" });
    });
  }

  const availableOperators = useMemo(() => [
    ...structural.map(kind => ({ kind, name: t(kind) })), ...runtimeRows,
  ], [strings, runtimeRows]);
  const displayedOperators = useMemo(() => availableOperators.filter(value =>
    value.name.toLocaleLowerCase().includes(operatorQuery.toLocaleLowerCase())), [availableOperators, operatorQuery]);

  function pickOperator(insert, replace = null) {
    setDialog({ type: "operator", insert, replace, base: current.current.revision });
  }

  function insertOperator(id, edge) {
    const choice = availableOperators.find(operator => (operator.factory || operator.kind) === id);
    if (!choice) return;
    if (edge && ["input", "output"].includes(choice.kind)) return failure(new Error(t("cannotInsertPort")));
    setDialog({ type: "block", choice, insert: edge, base: current.current.revision });
  }

  function actionsFor(target, point) {
    if (target.commands) return target.commands;
    const actions = [];
    const action = (id, perform, group = "edit", reason) => actions.push({ id, label: t(id), perform, group, reason });
    const node = graph.nodes.find(item => item.id === target.node);
    if ((target.node && !node) || (target.port && !node?.[target.direction === "out" ? "outputs" : "inputs"]?.includes(target.port))) {
      action("details", () => {}, "edit", t("objectChanged"));
      return actions;
    }
    const edge = graph.edges.find(item => target.edge && edgeKey(item) === edgeKey(target.edge));
    if (target.edge && !edge) {
      action("tensorDetails", () => {}, "edit", t("objectChanged"));
      return actions;
    }
    const chosen = target.nodes?.filter(id => graph.nodes.some(node => node.id === id));
    const busy = pending ? t("pending") : disconnected ? t("disconnected") : null;
    const inspect = () => setDetails({ target, point, base: state.revision, graph });
    if (chosen?.length > 1) {
      action("addGroup", () => setDialog({ type: "branch", copy: false, nodes: chosen }), "edit", busy);
      action("copyBranch", () => setDialog({ type: "branch", copy: true, nodes: chosen }), "edit", busy);
      action("subgraphLibrary", () => setDialog({ type: "library", nodes: chosen }), "edit", busy);
      action("removeSelection", () => previewChange(chosen.map(id => ({ action: "remove_node", id, cascade: true })), t("removeSelection")), "remove", busy);
    } else if (target.port && node) {
      if (node.kind === "input") action("bindPort", inspect, "edit", busy);
      else if (node.kind === "output") action("guard", inspect, "edit", busy);
      else action("tensorDetails", inspect);
      action("connect", () => setDialog({ type: "wire", endpoint: target }), "edit", busy);
    } else if (node) {
      action("editBlock", inspect, "edit", busy);
      if (node.kind === "call") action("replaceOperator", () => pickOperator(null, node), "edit", busy);
      action("selectBlocks", () => setSelectionMode(true), "select");
      action("copyBranch", () => setDialog({ type: "branch", copy: true, nodes: [node.id] }), "edit", busy);
      action("connect", () => setDialog({ type: "wire", endpoint: { node: node.id, port: node.outputs[0] || node.inputs[0], direction: node.outputs.length ? "out" : "in" } }), "edit", busy);
      if (node.definition) action("variants", () => {
        setDetails(null); setStageDrawer(null); setDecisionView("variants"); setDecisionDrawer(true);
      }, "edit", busy);
      if (node.kind === "call") action("moveBefore", () => reorder(node.id), "edit", busy);
      action("source", showGenerated, "navigate");
      action("externalHandoff", () => handOff(node.id, node.label || node.id, true), "navigate", busy);
      action("delete", () => previewChange([{ action: "remove_node", id: node.id, cascade: true }], t("delete")), "remove", busy);
    } else if (edge) {
      if (observed?.graph_identity === state.graph_identity && observed.diagnostic && observed.possible_node_id === edge.to.node) {
        action("inspectProducer", () => {
          revealNode({ node: edge.from.node });
          const element = document.querySelector('[data-id="' + CSS.escape(edge.from.node) + '"]');
          setDetails({ target: { node: edge.from.node }, point: element ? anchor({}, element) : point, base: state.revision, graph });
        }, "repair", busy);
        if (capture) action("replay", () => verify(false, true), "repair", busy);
      }
      action("insertOperator", () => pickOperator(edge), "edit", busy);
      action("tensorDetails", inspect);
      action("reconnect", () => setDialog({ type: "wire", edge }), "edit", busy);
      action("externalHandoff", () => handOff(edge.to.node, edge.to.node + "." + edge.to.port, true), "navigate", busy);
      action("removeLink", () => previewChange([{ action: "disconnect", ...edge }], t("removeLink")), "remove", busy);
    } else if (!target.node && !target.edge && !target.nodes) {
      action("addOperator", () => pickOperator(null), "edit", busy);
      action("start", () => setDialog({ type: "block", choice: { kind: "input" } }), "edit", busy);
      if (graph.nodes.length > 1) action("selectBlocks", () => setSelectionMode(true), "select");
      action("undo", () => setHistory("undo"), "edit", busy || (!state.can_undo ? t("nothingToUndo") : null));
      action("redo", () => setHistory("redo"), "edit", busy || (!state.can_redo ? t("nothingToRedo") : null));
      action("variants", () => setDialog({ type: "variants" }));
      action("subgraphLibrary", () => setDialog({ type: "library" }));
    }
    return actions;
  }

  if (!state) return <main className="opening">
    <div className="brand-mark">M</div><h1>Model Maven</h1>
    <p role={status?.error ? "alert" : "status"}>{status?.message || t("loading")}</p>
    {status && <button onClick={() => location.reload()}>{t("retry")}</button>}
  </main>;

  const hasModel = graph.nodes.length > 0;
  const selectedNodes = selection.nodes || (selection.node ? [selection.node] : noSelection);
  const showPalette = stage === "design" && hasModel && palette;
  const showInspector = stage === "design" && hasModel && (inspector || details?.pinned);
  const currentObservation = observed?.graph_identity === state.graph_identity ? observed : null;
  const sharedDefinitions = graph.definitions.filter(definition => graph.nodes.filter(node => node.definition === definition.id).length > 1);
  const currentCheck = observed?.graph_identity === state.graph_identity && !observed.diagnostic;
  const missingInput = graph.data && fields?.binding && stringify(graph.data) === stringify(fields.binding) &&
    graph.nodes.find(node => node.kind === "input" && node.outputs.some(port => {
      const key = node.data_fields?.[port] || (node.outputs.length === 1 ? node.id : node.id + "." + port);
      return !fields.inputs?.[key];
    }));
  const missingMark = graph.nodes.find(node => node.kind === "output" && Object.entries(node.draft_rules || {})
    .some(([port, rules]) => rules.length && !node.semantics?.[port]));
  const delivered = state.saved_revision !== "absent" && !state.has_undelivered_changes;
  const step = !graph.edges.length ? null
    : !graph.data || missingInput ? { title: "bindNext", stage: "data" }
      : currentObservation?.diagnostic ? { title: "checkNext", stage: "checks" }
        : missingMark ? { title: "markOutput", stage: "design" }
          : delivered ? { title: "runNext", stage: "runs" }
            : !currentCheck ? { title: "checkNext", stage: "checks" }
              : { title: "deliverNext", stage: "delivery" };
  const modelStatus = currentObservation?.diagnostic ? "needsRepair"
    : missingMark ? "markOutput" : delivered && ["pending", "running", "stopping"].includes(recentRun?.status) ? "runningState"
      : delivered ? "deliveredState" : currentCheck ? "verifiedState"
      : capture ? "pendingCheck" : "latest";
  function activateNext(event) {
    setDecisionDrawer(false);
    if (step.title === "markOutput") {
      const port = Object.keys(missingMark.draft_rules).find(name => !missingMark.semantics?.[name]);
      revealNode({ node: missingMark.id, port, direction: "in" });
      setDetails({ target: { node: missingMark.id, port, direction: "in" }, base: state.revision, graph, point: anchor(event) });
    } else setStageDrawer(step.stage);
  }
  const actionTitle = target => target.title || (target.nodes ? t("groups")
    : target.port ? target.node + "." + target.port : target.node || (target.edge
      ? target.edge.from.node + "." + target.edge.from.port + " → " + target.edge.to.node + "." + target.edge.to.port : t("model")));
  const workspaceActions = [
    ...stages.filter(value => !workflow.includes(value)).map(value => ({ id: "view-" + value, label: t(value),
      perform: () => showStage(value), group: "navigate" })),
    { id: "palette", label: t("operators"), perform: () => { showStage("design"); setPalette(!palette); }, group: "layout" },
    { id: "inspector", label: t("selected"), perform: () => { showStage("design"); setInspector(!inspector); }, group: "layout" },
    { id: "source", label: t("source"), perform: () => { showStage("design"); showGenerated(); }, group: "layout" },
    { id: "orbit", label: t("orbit"), perform: () => { showStage("design"); setOrbit(!orbit); }, group: "layout" },
    ...[...(graph.groups || []).map(group => [group.id, group.id]), ...sharedDefinitions.map(definition => ["definition:" + definition.id, definition.id])]
      .map(([id, label]) => ({ id: "fold-" + id, label: t(collapsed.includes(id) ? "expandGroup" : "collapseGroup") + " · " + label,
        perform: () => setCollapsed(items => items.includes(id) ? items.filter(item => item !== id) : [...items, id]), group: "layout" })),
    { id: "order", label: t("orderMode"), perform: () => { showStage("design"); setOrderMode(!orderMode); }, group: "layout" },
    { id: "undo", label: t("undo"), perform: () => setHistory("undo"), reason: (!state.can_undo && t("nothingToUndo")) || undefined, group: "edit" },
    { id: "redo", label: t("redo"), perform: () => setHistory("redo"), reason: (!state.can_redo && t("nothingToRedo")) || undefined, group: "edit" },
    { id: "connectCodex", label: t("connectCodex"), group: "project", perform: () => run(t("connectCodex"), async () => {
      const connection = await workspace({ action: "codex_connection" });
      setDialog({ type: "connectCodex", connection });
    }) },
    { id: "playground", label: t("demoPlayground"), perform: () => setDialog({ type: "playground" }), group: "project" },
    { id: "toolbox", label: t("cliToolbox"), perform: () => setDialog({ type: "toolbox" }), group: "project" },
    { id: "import", label: t("importModel"), perform: () => setDialog({ type: "import" }), group: "project" },
    { id: "history", label: t("modelHistory"), perform: () => setDialog({ type: "history" }), group: "edit" },
    { id: "variants", label: t("variants"), perform: () => setDialog({ type: "variants", node: selection.node }), group: "edit" },
    { id: "project", label: t("openProject"), perform: () => setDialog({ type: "project" }), group: "project" },
    { id: "sourceFile", label: t("openFile"), perform: () => setDialog({ type: "source" }), group: "project" },
    { id: "settings", label: t("settings"), perform: () => setDialog({ type: "settings" }), group: "project" },
  ];
  const decisionPanel = <Intelligence key={handoff.measurement || handoff.intent || "task"} state={state} selection={selection} capture={capture} initialIntent={handoff.intent} initialObservation={handoff.base === state.revision ? handoff.measurement : null} apply={(id, operations) => executeEdit({
    action: "apply_task", id, base: current.current.revision, request_id: requestId(), capture, operations,
  })} acceptExternal={(review, operations) => executeEdit({ action: "accept_external_candidate", id: review.task,
    base: review.base, candidate: review.candidate, request_id: review.state === "applying" ? review.applied_request : requestId(), capture, operations,
  })} edit={(base, operations) => executeEdit({ action: "edit", base, request_id: requestId(), operations })} openSource={showFile}
    recommendedCheck={startRecommended} request={run} notify={failure} openActions={openMenu} t={t} />;
  const suggestedOperators = (() => {
    const focus = dialog?.insert ? [dialog.insert.to.node, dialog.insert.from.node] : dialog?.replace ? [dialog.replace.id] : [];
    const used = new Set();
    return focus.flatMap(id => {
      const block = graph.nodes.find(node => node.id === id);
      const definition = graph.definitions.find(item => item.id === block?.definition);
      if (!definition || definition.factory === "model_maven:imported_model" || used.has(definition.factory)) return [];
      used.add(definition.factory);
      return [{ kind: "call", name: labelFactory(definition.factory), factory: definition.factory, initial: definition.params }];
    });
  })();
  const detailNode = details?.graph.nodes.find(node => node.id === details.target.node);
  const failureNode = currentObservation?.diagnostic && graph.nodes.find(node => node.id === observed.possible_node_id);
  const failureInputs = failureNode ? graph.edges.filter(edge => edge.to.node === failureNode.id) : noSelection;

  function openFailure(event, node) {
    revealNode({ node });
    setDetails({ target: { node }, point: { x: innerWidth * .61, y: 170, trigger: event.currentTarget }, base: state.revision, graph });
  }

  function applyDetails(operations, error, done) {
    return edit(operations, error, view => {
      clearCardDraft(cardKey(project, details.target));
      setDetails(previous => previous ? { ...previous, graph: current.current.graph, base: view.revision } : null);
      done?.(view);
    }, details.base, details.graph);
  }

  return <div className="workbench" data-view={stage}>
    <header className="topbar">
      <div className="project">
        <div className="brand-mark" aria-hidden="true">M</div>
        <div><span>Model Maven</span><strong title={state.project}>{projectName(state.project)}</strong></div>
      </div>
      <div className="workspace-heading">
        <h1>{t(stage === "design" ? "model" : stage)}</h1>
        {hasModel && <span className="workspace-meta">
          <span>{graph.nodes.length} {t("nodes")} · {graph.edges.length} {t("links")}</span>
          {selection.node && <span className="selection-crumb" title={selection.node}>{graph.nodes.find(node => node.id === selection.node)?.label || selection.node}</span>}
        </span>}
      </div>
      <div className="top-actions canvas-actions">
        <button aria-label={t("workspaceMenu")} aria-haspopup="menu" onClick={event => openMenu(event, { commands: workspaceActions, title: t("workspaceMenu") })}>{t("workspaceMenu")} <span aria-hidden="true">⌄</span></button>
        <button className="command-trigger" onClick={() => setDialog({ type: "commands" })} aria-label={t("commands")} title={t("commands")}><span aria-hidden="true">⌕</span></button>
        {stage === "design" && (!selection.node || selection.port) && <button
          aria-label={t("moreActions")} aria-haspopup="menu" onClick={event => openMenu(event, selection)}
          onKeyDown={event => {
            if (event.key === "ContextMenu" || (event.shiftKey && event.key === "F10")) openMenu(event, selection);
          }}>···</button>}
        {stage === "design" && hasModel && <>
          {selectionMode && <button aria-pressed="true" onClick={() => setSelectionMode(false)}>{t("finishSelecting")} · {selectedNodes.length}</button>}
          <button onClick={() => pickOperator(null)}>{t("addNode")}</button>
          {step && <button className="primary" onClick={activateNext}>{t(step.title)} <span aria-hidden="true">→</span></button>}
        </>}

      </div>
    </header>
    <div className="workflow-bar">
      <nav aria-label={t("workflowTitle")}>{workflow.map(value =>
        <button key={value} aria-current={stage === value ? "page" : undefined} onClick={() => showStage(value)}>{t(value)}</button>)}</nav>
      {hasModel && <span className="workflow-status" data-warning={!!currentObservation?.diagnostic || !!missingMark}>
        <span className="status-light" aria-hidden="true" />{t(modelStatus)}
      </span>}
    </div>
    <div className="main-layout" data-palette={showPalette} data-inspector={showInspector} data-pinned={!!details?.pinned && stage === "design"}>
      {showPalette && <aside className="palette" aria-label={t("operators")}>
        <div className="panel-title"><h2>{t("operators")}</h2></div>
        <label className="search"><input aria-label={t("search")} placeholder={t("search")} value={operatorQuery} onChange={e => setOperatorQuery(e.target.value)} /></label>
        <div className="operator-list">{displayedOperators.map(item =>
          <button key={item.factory || item.kind} className="operator-option" draggable onDragStart={event => {
            event.dataTransfer.setData(operatorDragType, item.factory || item.kind);
            event.dataTransfer.effectAllowed = "copy";
          }} onClick={() => setDialog({ type: "block", choice: item })}>
            <span aria-hidden="true" className={"operator-icon " + item.kind}>{item.kind === "input" ? "↳" : item.kind === "output" ? "↱" : item.kind === "add" ? "+" : "◇"}</span>{item.name}
          </button>)}
        </div>
        <button className="discover" onClick={() => setDialog({ type: "catalog" })}>{t("discovery")}</button>
        {graph.nodes.length > 0 && <details className="branch-controls">
          <summary>{t("groups")}</summary>
          {(graph.groups || []).map(group => <details key={group.id}>
            <summary>{group.id}</summary>
            {group.nodes.map(id => <button key={id} onClick={() => select({ node: id })}>{id}</button>)}
          </details>)}
          <button onClick={() => setDialog({ type: "branch", copy: false })}>{t("addGroup")}</button>
          <button onClick={() => setDialog({ type: "branch", copy: true })}>{t("copyBranch")}</button>
        </details>}
        <div className="palette-bottom"><button onClick={() => setDialog({ type: "source" })}>{t("openFile")}</button></div>
        <button className="discover" onClick={() => setDialog({ type: "library", nodes: selectedNodes })}>{t("subgraphLibrary")}</button>
      </aside>}
      <main className={stage === "design" ? "workspace-main design-main" : "workspace-main"}>
        {state.saved_changed && <div role="status" className="inline-warning">{t("stale")}</div>}
        <div className="editor-layout" hidden={stage !== "design"} style={{ "--code-width": previewWidth + "%" }}>
            <div className="graph-area">
              {graph.nodes.length ? <>
                <Canvas graph={graph} selected={selection.node} selectedNodes={selectedNodes} projectId={state.project_id} selection={select}
                  reveal={reveal} edit={edit} reorder={reorder} orderMode={orderMode} selectionMode={selectionMode} theme={appearance}
                  openMenu={openMenu} openDetails={openDetails} insertOperator={insertOperator} collapsed={collapsed} failure={failureNode?.id}
                  panelLayout={source ? "source:" + previewWidth : "canvas"} active={stage === "design"} t={t} />
                {!selection.node && !selection.edge && !selection.nodes?.length && recentRun && <div className="canvas-recent-run">
                  <button className="text-button" onClick={() => {
                    const url = new URL(location.href);
                    url.searchParams.set("run", recentRun.id);
                    history.replaceState(null, "", url);
                    showStage("runs");
                  }}><span>{t("lastRun")} · </span><strong>{recentRun.name || recentRun.id}</strong> <span aria-hidden="true">↗</span></button>
                </div>}
                {orderMode && <div className="canvas-instruction">{t("visualOrder")}</div>}
                {!!collapsed.length && <div className="folded-status">
                  <button onClick={() => setCollapsed([])}>{t("expandAll")} · {collapsed.length}</button>
                </div>}
                {orbit && <Orbit graph={graph} projectId={state.project_id} selected={selection.node} select={revealNode} close={() => setOrbit(false)} theme={appearance} t={t} />}
              </> : <div className="canvas-empty" onContextMenu={event => openMenu(event, {})}>
                <div className="starter-content"><div className="empty-intro"><h1>{t("empty")}</h1><p>{t("emptyPrompt")}</p></div>
                <div className="empty-actions">
                  <button className="primary" onClick={() => setDialog({ type: "block", choice: { kind: "input" } })}>{t("start")}</button>
                  <button onClick={() => pickOperator(null)}>{t("addOperator")}</button>
                  <div className="project-links">
                    <button className="text-button" onClick={() => setDialog({ type: "playground" })}>{t("demoPlayground")}</button>
                    <button className="text-button" onClick={() => setDialog({ type: "project" })}>{t("openProject")}</button>
                    <button className="text-button" onClick={() => setDialog({ type: "import" })}>{t("importModel")}</button>
                  </div>
                </div></div>
                <StarterNetwork t={t} add={kind => kind === "operator" ? pickOperator(null) : setDialog({ type: "block", choice: { kind } })} />
              </div>}
            </div>
            {source && <section className="source-pane">
              <header><strong>{source.file || t("source")}</strong>
                <input type="range" min="25" max="72" value={previewWidth} onChange={e => setPreviewWidth(Number(e.target.value))} aria-label={t("fitCode")} />
                <button onClick={() => setSource(null)} aria-label={t("close")}>×</button></header>
              {source.kind === "generated" && source.revision !== state.revision && <div className="inline-warning source-outdated">
                <span>{t("sourceChanged")}</span><button onClick={() => showGenerated(true)}>{t("refreshSource")}</button></div>}
              <CodeEditor source={source.text} editable={source.kind === "file"} change={setFileText} line={source.map?.[selection.node] || source.line} label={source.file || t("source")} />
              {source.kind === "file" && <footer><button disabled={fileText === source.text} onClick={() => run(t("saveFile"), async () => {
                const result = await workspace({ action: "save_source", file: source.file, base: source.revision, source: fileText });
                setSource({ ...source, text: fileText, revision: result.revision });
              })}>{t("saveFile")}</button></footer>}
            </section>}
        </div>
        {(stage === "data" || stageDrawer === "data") && <StageView docked={stageDrawer === "data"} title={t("data")} full={() => showStage("data")} close={() => setStageDrawer(null)} t={t}><DataPanel graph={graph} edit={edit} observed={observed} fields={stringify(graph.data) === stringify(fields?.binding) ? fields : null} preview={previewData} capture={() => verify()} catalog={optimizers} schedulers={schedulers} discover={category => showCatalog(
          category === "optimizer" ? "torch.optim" : "torch.optim.lr_scheduler", category)} selectNode={(node, port) => {
          setStageDrawer(null); revealNode({ node });
          if (port) setDetails({ target: { node, port, direction: "out" }, point: { x: innerWidth - 400, y: 100 }, base: state.revision, graph });
        }} request={run} busy={!!pending} t={t} /></StageView>}
        {stage === "ai" && decisionPanel}
        {(stage === "checks" || stageDrawer === "checks") && <StageView docked={stageDrawer === "checks"} title={t("checks")} full={() => showStage("checks")} close={() => setStageDrawer(null)} t={t}><div className="stage-layout"><section className="stage-card">
          <h2>{t("probe")}</h2>
          <RunSummary result={observed} t={t} locate={failureNode ? event => openFailure(event, failureNode.id) : null}
            upstream={failureInputs.length === 1 ? { id: failureInputs[0].from.node, perform: event => openFailure(event, failureInputs[0].from.node) } : null} />
          <div className="command-row">
            <button className="primary" onClick={() => verify()} disabled={!graph.data || !!pending}>{t("inspectData")}</button>
            <button onClick={() => verify(false, true)} disabled={!capture || !!pending}>{t("replay")}</button>
            <button onClick={() => verify(true)} disabled={!capture || !graph.training || !!pending}>{t("trial")}</button>
          </div>
          {!graph.data && <p>{t("noData")}</p>}
        </section><ExperimentPanel investigate={(row, intent) => handOff(row.check.definitions?.length === 1 ? graph.nodes.find(n => n.definition === row.check.definitions[0])?.id : null, intent, true, row.id)} state={state} graph={graph} capture={capture} initialKind={experimentKind} recommendedResult={recommendedResult} request={run} t={t} /><SupervisionSection request={run} t={t} /></div></StageView>}
        {(stage === "runs" || stageDrawer === "runs") && <StageView docked={stageDrawer === "runs"} title={t("runs")} full={() => showStage("runs")} close={() => setStageDrawer(null)} t={t}><RunsPanel state={state} request={run} notify={failure} openActions={openMenu} capture={capture} t={t} /></StageView>}
        {(stage === "delivery" || stageDrawer === "delivery") && <StageView docked={stageDrawer === "delivery"} title={t("delivery")} full={() => showStage("delivery")} close={() => setStageDrawer(null)} t={t}><div className="stage-layout"><section className="stage-card">
          <h2>{t("delivery")}</h2>
          <label className="form">{t("fileName")}<input value={filename} onChange={e => { setFilename(e.target.value); setDelivery(null); }} /></label>
          <div className="command-row"><button className="primary" disabled={!!pending || !graph.edges.length} onClick={reviewDelivery}>{t("reviewDelivery")}</button></div>
          {delivery?.plan && <div className="delivery-review">
            <dl className="facts"><dt>{t("links")}</dt><dd>{graph.edges.length}</dd><dt>{t("source")}</dt><dd>{filename}</dd>
              <dt>{t("dataFactory")}</dt><dd>{graph.data?.factory || "—"}</dd><dt>{t("protected")}</dt><dd>{graph.contracts?.length || 0}</dd>
            </dl>
            {delivery.plan.protection_required && !capture && <p>{t("draftChecking")}</p>}
            <button className="primary" onClick={confirmDelivery} disabled={!!pending || !!(delivery.plan.protection_required && !capture)}>{t("confirmDelivery")}</button>
          </div>}
          {state.saved_revision !== "absent" && <details className="knowledge-sources">
            <summary>{t("undoDelivery")}</summary>
            <div className="command-row">
              <button type="button" onClick={() => run(t("undoDelivery"), async () => setUndoReview(await workspace({ action: "undo_delivery", confirmation: null })))}>{t("restorePreview")}</button>
              {undoReview?.delivery_revision && <button type="button" className="danger" onClick={() => run(t("undoDelivery"), async () => {
                await workspace({ action: "undo_delivery", confirmation: undoReview.delivery_revision });
                setUndoReview(null);
                accept(await workspace({ action: "snapshot" }));
              })}>{t("undoDelivery")} ({undoReview.delivery_revision.slice(0, 8)})</button>}
            </div>
            {undoReview && <pre className="technical-result">{JSON.stringify(undoReview, null, 2)}</pre>}
          </details>}
        </section></div></StageView>}
      </main>
      {showInspector && !details?.pinned && <Inspection graph={graph} selection={selection} edit={edit} showWire={edge => setDialog({ type: "wire", edge })} showOrder={reorder} handOff={handOff}
        fields={stringify(graph.data) === stringify(fields?.binding) ? fields : null} preview={previewData}
        observed={observed?.graph_identity === state.graph_identity ? observed : null}
        impact={impact?.revision === state.revision ? impact.data : null} openSource={showFile} inspect={node => run(t("inspectImpact"), async () => {
          const revision = current.current.revision;
          setImpact({ revision, data: await workspace({ action: "inspect_node", base: revision, node }) });
        })} t={t} />}
    </div>
    <footer className="statusbar">
      <span className={"status-light" + (disconnected ? " off" : "")} />
      <span>{disconnected ? t("disconnected") : t("latest")}</span>
      {pending && <span role="status" className="work-progress"><i />{pending}</span>}
      {status && <span className={status.error ? "error" : "message"} role={status.error ? "alert" : "status"}>{status.message}</span>}
      <span className="revision-label">{state.revision.slice(0, 7)}</span>
    </footer>
    {stage === "design" && decisionDrawer && <aside className="decision-drawer" aria-label={t("ai")}>
      <header><h2>{t("ai")} {selection.node && <small>· {selection.node}</small>}</h2>
        <div className="command-row"><button onClick={() => showStage("ai")}>{t("openFullReview")}</button>
          <button aria-label={t("close")} onClick={() => setDecisionDrawer(false)}>×</button></div></header>
      <div className="decision-switch command-row" aria-label={t("ai")}>
        {[["review", "ai"], ["variants", "variants"], ["runs", "runs"]].map(([value, label]) =>
          <button key={value} aria-pressed={decisionView === value} onClick={() => setDecisionView(value)}>{t(label)}</button>)}
      </div>
      {decisionView === "review" && decisionPanel}
      {decisionView === "variants" && <section className="decision-content">
        <VariantPanel state={state} node={graph.nodes.find(node => node.id === selection.node)} capture={capture}
          request={run} notify={failure} finish={accept} locate={id => revealNode({ node: id })} t={t} />
      </section>}
      {decisionView === "runs" && <RunsPanel state={state} request={run} notify={failure} openActions={openMenu} capture={capture} t={t} />}
    </aside>}

    {menu && <ContextMenu key={menu.point.x + ":" + menu.point.y} point={menu.point} actions={actionsFor(menu.target, menu.point)}
      title={actionTitle(menu.target)} compact={!menu.target.commands} close={focus => { setMenu(null); if (focus) restoreFocus(menu.point.trigger); }} t={t} />}
    {details && stage === "design" && <QuickCard key={cardKey(project, details.target)} draftKey={cardKey(project, details.target)} point={details.point} title={actionTitle(details.target)} pinned={!!details.pinned}
      version={details.base} pin={() => setDetails(previous => ({ ...previous, pinned: !previous.pinned }))} close={closeDetails} t={t}>
      {state.revision !== details.base && <p className="inline-warning" role="status">{t("stale")}</p>}
      {details.target.port && detailNode?.kind === "input" ? <InputPort key={detailNode.id + ":" + details.target.port}
        node={detailNode} graph={details.graph} port={details.target.port} base={details.base} request={run} edit={applyDetails}
        onPreview={sample => setFields({ ...sample.fields, binding: sample.binding })} trust={trustRuntime} t={t} />
        : details.target.port && detailNode?.kind === "output" ? <OutputPort key={detailNode.id + ":" + details.target.port}
          node={detailNode} graph={details.graph} port={details.target.port} fields={fields} observed={observed} preview={previewData}
          capture={capture} replay={() => verify(false, true)} request={run} edit={applyDetails} trust={trustRuntime} t={t} />
        : <Inspection graph={details.graph} selection={details.target} edit={applyDetails} compact
        showWire={edge => setDialog({ type: "wire", edge })} showOrder={reorder} fields={fields} preview={previewData}
        observed={observed} inspect={node => run(t("inspectImpact"), async () => {
          const revision = current.current.revision;
          setImpact({ revision, data: await workspace({ action: "inspect_node", base: revision, node }) });
        })} impact={impact?.data} openSource={showFile} handOff={handOff} t={t} />}
      {details.target.node && observed?.input_digest && <div className="card-observation">
        <p>{observed.diagnostic ? observed.diagnostic : currentCheck ? t("sameBatchVerified") : t("pendingCheck")}</p>
      </div>}
      {capture && detailNode && graph.definitions.some(definition => definition.id === detailNode.definition &&
          definition.factory === "model_maven:imported_model") && <ImportComparison key={state.revision}
        base={state.revision} node={detailNode.id} capture={capture} trust={trustRuntime} request={run} t={t} />}
      {capture && !details.target.port && <div className="panel-actions">
        <button onClick={() => verify(false, true)}>{t("replay")}</button>
      </div>}
    </QuickCard>}
    {dialog?.type === "block" && <NewBlock choice={dialog.choice} graph={graph} insert={dialog.insert} replace={dialog.replace} close={() => setDialog(null)} t={t}
      submit={(ops, node, error) => error ? failure(error) : dialog.insert || dialog.replace
        ? previewChange(ops, t(dialog.replace ? "replaceOperator" : "insertOperator"), { base: dialog.base, node, edge: dialog.insert, replacement: dialog.replace })
        : edit(ops, null, () => select({ node }))} />}
    {dialog?.type === "operator" && <Dialog title={t(dialog.replace ? "replaceOperator" : dialog.insert ? "insertOperator" : "addOperator")} close={() => setDialog(null)} t={t}>
      {dialog.insert && <p className="route-preview">{portName(dialog.insert.from)} → {portName(dialog.insert.to)}{
        observed?.graph_port_shapes?.[dialog.insert.from.node]?.[dialog.insert.from.port] &&
          <span> · [{observed.graph_port_shapes[dialog.insert.from.node][dialog.insert.from.port].join(", ")}]</span>}
      </p>}
      <CommandSearch t={t} close={() => {}} entries={[...suggestedOperators,
        ...availableOperators.filter(item => !suggestedOperators.some(choice => choice.factory === item.factory) &&
          (dialog.replace ? item.kind === "call" : !dialog.insert || !["input", "output"].includes(item.kind)))]
        .map(choice => ({ id: choice.factory || choice.kind, label: choice.name,
          perform: () => setDialog({ ...dialog, type: "block", choice }) }))} />
      <footer><button onClick={() => setDialog({ type: "catalog", returnTo: dialog })}>{t("discovery")}</button></footer>
    </Dialog>}
    {dialog?.type === "commands" && <Dialog title={t("commands")} close={() => setDialog(null)} t={t}>
      <CommandSearch t={t} close={() => setDialog(null)} entries={[
        ...actionsFor(selection, anchor({ currentTarget: document.querySelector(".command-trigger") })),
        ...workflow.map(value => ({ id: "go-" + value, label: t(value), perform: () => showStage(value) })),
        ...workspaceActions.map(action => ({ ...action, id: "workspace-" + action.id })),
        ...graph.nodes.map(node => ({ id: "jump-" + node.id, label: t("locateNode") + " · " + (node.label || node.id), perform: () => revealNode({ node: node.id }) })),
      ]} />
    </Dialog>}
    {dialog?.type === "branch" && <BranchEditor graph={graph} copy={dialog.copy} initialNodes={dialog.nodes} close={() => setDialog(null)} edit={edit} t={t} />}
    {dialog?.type === "wire" && <WireEditor graph={graph} selected={dialog.edge} endpoint={dialog.endpoint} close={() => setDialog(null)} change={edit} t={t} />}
    {dialog?.type === "order" && <Dialog title={t("reorder")} close={() => setDialog(null)} t={t}>
      <form className="form" onSubmit={e => { e.preventDefault(); reorder(dialog.node, new FormData(e.currentTarget).get("anchor")); }}>
        <label>{t("toAnchor")}<select name="anchor" required><option value="">{t("choose")}</option>{graph.nodes.filter(node => node.id !== dialog.node && node.kind === "call").map(node =>
          <option key={node.id}>{node.id}</option>)}</select></label>
        <footer><button className="primary">{t("reorder")}</button></footer>
      </form>
    </Dialog>}
    {dialog?.type === "review-order" && <Dialog title={t("reorder")} close={() => setDialog(null)} t={t}>
      <p>{t("confirmOrder")}</p><ol className="compact-list">{dialog.preview.map(edge =>
        <li key={edgeKey(edge)}>{edge.from.node}.{edge.from.port} → {edge.to.node}.{edge.to.port}</li>)}</ol>
      <footer><button className="primary" disabled={state.revision !== dialog.base} onClick={() => edit(dialog.operations, null, undefined, dialog.base)}>{t("apply")}</button></footer>
    </Dialog>}
    {dialog?.type === "preview-edit" && <Dialog title={dialog.title} close={() => setDialog(null)} t={t}>
      {state.revision !== dialog.base && <p role="alert" className="error">{t("stale")}</p>}
      {dialog.replacement && <p>{t("replacementScope")} {graph.nodes.filter(node => node.definition === dialog.replacement.definition).length}</p>}
      <ol className="compact-list">{dialog.operations.map((operation, index) => <li key={index}>
        {operation.from && operation.to ? `${operation.from.node}.${operation.from.port} → ${operation.to.node}.${operation.to.port}`
          : operation.id || operation.node?.id || operation.definition?.id} · {t("edit_" + operation.action)}
      </li>)}</ol>
      <footer><button onClick={() => setDialog(null)}>{t("cancel")}</button>
        {dialog.node && <button disabled={state.revision !== dialog.base} onClick={() => setDialog({ type: "variants", operations: dialog.operations })}>{t("saveVariant")}</button>}
        <button className="primary" disabled={state.revision !== dialog.base || !!pending} onClick={() => edit(dialog.operations, null,
          dialog.node ? () => revealNode({ node: dialog.node }) : undefined, dialog.base)}>{t("apply")}</button></footer>
    </Dialog>}
    {dialog?.type === "import" && <Dialog title={t("importModel")} close={() => setDialog(null)} t={t}>
      <ImportModel state={state} request={run} trust={trustRuntime} t={t} apply={(operation, node) => executeEdit(operation, view => {
        revealNode({ node });
        setDetails({ target: { node }, point: { x: innerWidth - 410, y: 100 }, base: view.revision, graph: current.current.graph });
      })} />
    </Dialog>}
    {dialog?.type === "toolbox" && <Dialog title={t("cliToolbox")} close={() => setDialog(null)} t={t}>
      <CliToolboxDialog request={run} t={t} />
    </Dialog>}
    {dialog?.type === "playground" && <Dialog title={t("demoPlayground")} close={() => setDialog(null)} t={t}>
      <PlaygroundDialog state={state} request={run} onAcceptView={accept} close={() => setDialog(null)} t={t} />
    </Dialog>}
    {dialog?.type === "history" && <Dialog title={t("modelHistory")} close={() => setDialog(null)} t={t}>
      <HistoryPanel state={state} capture={capture} request={run} apply={executeEdit} trust={trustRuntime} openRun={id => {
        const url = new URL(location.href);
        url.searchParams.set("run", id);
        history.replaceState(null, "", url);
        setDialog(null);
        showStage("runs");
      }} t={t} />
    </Dialog>}
    {dialog?.type === "variants" && <Dialog title={t("variants")} close={() => setDialog(null)} t={t}>
      <VariantPanel state={state} initialOperations={dialog.operations} node={graph.nodes.find(node => node.id === dialog.node)}
        capture={capture} request={run} notify={failure} finish={view => { accept(view); setDialog(null); }}
        locate={node => { setDialog(null); revealNode({ node }); }} t={t} />
    </Dialog>}
    {dialog?.type === "library" && <Dialog title={t("subgraphLibrary")} close={() => setDialog(null)} t={t}>
      <SubgraphLibrary state={state} picked={dialog.nodes || noSelection} capture={capture} request={run} notify={failure}
        finish={view => { accept(view); setDialog(null); }} t={t} />
    </Dialog>}
    {dialog?.type === "catalog" && <Dialog title={t("catalog")} close={() => setDialog(null)} t={t}>
      <form className="form" onSubmit={e => { e.preventDefault(); showCatalog(new FormData(e.currentTarget).get("module").trim(), dialog.category || "operator", dialog.returnTo); }}>
        <label>{t("chooseModule")}<input name="module" defaultValue={dialog.category === "optimizer" ? "torch.optim" : dialog.category === "scheduler" ? "torch.optim.lr_scheduler" : "torch.nn"} required /></label>
        <footer><button className="primary" disabled={!!pending}>{t("discovery")}</button></footer>
      </form>
    </Dialog>}
    {dialog?.type === "source" && <Dialog title={t("openFile")} close={() => setDialog(null)} t={t}>
      <form className="form" onSubmit={e => { e.preventDefault(); showFile(new FormData(e.currentTarget).get("file").trim()); }}>
        <label>{t("fileName")}<input name="file" required placeholder="model.py" /></label>
        <footer><button className="primary">{t("openFile")}</button></footer>
      </form>
    </Dialog>}
    {dialog?.type === "project" && <Dialog title={t("openProject")} close={() => setDialog(null)} t={t}>
      <form className="form" onSubmit={event => {
        event.preventDefault();
        try {
          const url = new URL(new FormData(event.currentTarget).get("url"));
          if (url.protocol !== "http:" || !["localhost", "127.0.0.1", "[::1]"].includes(url.hostname) ||
              url.username || url.password || url.pathname !== "/") throw new Error(t("invalidWorkbenchLink"));
          location.assign(url);
        } catch { setDialog({ type: "project", error: t("invalidWorkbenchLink") }); }
      }}>
        <label>{t("workbenchLink")}<input type="url" name="url" autoFocus required placeholder="http://127.0.0.1:…/" /></label>
        {dialog.error && <p role="alert" className="error">{dialog.error}</p>}
        <p>{t("openProjectHint")}</p>
        <pre className="launch-example"><code>m-model web --project /path/to/project</code></pre>
        <footer><button className="primary">{t("openProject")}</button></footer>
      </form>
    </Dialog>}
    {dialog?.type === "connectCodex" && <Dialog title={t("connectCodex")} close={() => setDialog(null)} t={t}>
      <p>{t("codexProjectSession")}</p>
      <code className="codex-launch">m-model mcp codex</code>
      <div className="command-row"><button className="primary" onClick={() => run(t("copyCommand"), async () => {
        await navigator.clipboard.writeText("m-model mcp codex");
        setStatus({ message: t("copiedCommand") });
      })}>{t("copyCommand")}</button></div>
      <details className="codex-config"><summary>{t("codexConfig")}</summary>
        <pre>{dialog.connection.codex_toml}</pre>
        <button onClick={() => run(t("copyCodexConfig"), () => navigator.clipboard.writeText(dialog.connection.codex_toml))}>{t("copyCodexConfig")}</button>
      </details>
    </Dialog>}
    {dialog?.type === "settings" && <Dialog title={t("settings")} close={() => setDialog(null)} t={t}>
      <label className="form">{t("language")}<select value={language} onChange={e => setLanguage(e.target.value)}>
        <option value="auto">{t("follow")}</option><option value="en">English</option>
        <option value="zh-Hans">简体中文</option><option value="zh-Hant">繁體中文</option>
      </select></label>
      <label className="form">{t("textDensity")}<select value={typography} onChange={event => setTypography(event.target.value)}>
        <option value="standard">{t("standardText")}</option><option value="compact">{t("compactText")}</option><option value="large">{t("largerText")}</option>
      </select></label>
      <label className="form">{t("appearance")}<select value={theme} onChange={event => setTheme(event.target.value)}>
        <option value="system">{t("follow")}</option><option value="light">{t("lightTheme")}</option><option value="dark">{t("darkTheme")}</option>
      </select></label>
      <label className="check-row"><input type="checkbox" checked={motion === "reduced"} onChange={event => setMotion(event.target.checked ? "reduced" : "system")} />{t("reduceMotion")}</label>
      <EnvironmentPanel request={run} notify={failure} changed={() => {
        trustedRuntime.current = false;
        setFields(null); setObserved(null); setImpact(null); setRuntimeRows([]); setOptimizers([]); setSchedulers([]); setDelivery(null);
      }} t={t} />
    </Dialog>}
    {conflict && (() => {
      const { view, operation, done, prior, decisions } = conflict;
      const merged = reconcileEdit(prior, view.graph, operation.operations, decisions);
      return <Dialog title={t("conflict")} close={() => setConflict(null)} t={t}>
        {merged.conflicts.length > 0 && <div className="conflict-fields">
          <h3>{t("fieldConflict")}</h3>
          {merged.conflicts.map(field => <label className="form" key={field.id}>
            {field.label}
            {field.missing ? <span>{t("objectChanged")}</span> : <select value={decisions[field.id] || "remote"}
              onChange={event => setConflict({ ...conflict, decisions: { ...decisions, [field.id]: event.target.value } })}>
              <option value="remote">{t("remoteValue")} · {JSON.stringify(field.live) ?? "—"}</option>
              <option value="local">{t("localValue")} · {JSON.stringify(field.wanted) ?? "—"}</option>
            </select>}
          </label>)}
        </div>}
        <footer>
          <button onClick={() => {
            accept(view); setConflict(null);
            if (details) setDetails({ ...details, graph: view.graph, base: view.revision });
          }}>{t("current")}</button>
          <button className="primary" disabled={!merged.operations.length} onClick={() => {
            accept(view);
            executeEdit({ ...operation, operations: merged.operations, base: view.revision, request_id: requestId() }, done, view.graph);
          }}>{t("reapply")}</button>
        </footer>
      </Dialog>;
    })()}
  </div>;
}

createRoot(document.getElementById("root")).render(<App />);
