import React, { useState } from "react";
import { CardSubmit } from "./actions";
import { workspace } from "./api";
import { DataSources } from "./data-sources";
import { FactoryChoice, TypedParameters, factoryParameters, readFactoryParameters } from "./runtime-choice";

function object(input) {
  const value = JSON.parse(input || "{}");
  if (value === null || Array.isArray(value) || typeof value !== "object") throw new Error("Expected a JSON object.");
  return value;
}

export function InputPort({ graph, node, port, base, request, edit, onPreview, trust, t }) {
  const bindingForm = React.useId();
  const factoryForm = React.useId();
  const [preview, setPreview] = useState(null);
  const [message, setMessage] = useState("");
  const [source, setSource] = useState(graph.data ? "current" : "custom");
  const [map, setMap] = useState(node.data_fields?.[port] || "");
  async function previewFields(binding, bindSuggested = false) {
    if (!trust()) return;
    let direct = null;
    await request(t("readFields"), async () => {
      const result = await workspace({ action: "preview_data", base, ...(binding ? { binding } : {}) });
      const entries = Object.keys(result.fields?.inputs || {});
      const selected = entries.includes(map) ? map : entries.includes(node.id) ? node.id : entries.length === 1 ? entries[0] : "";
      const sample = { binding: binding || graph.data, fields: result.fields };
      const spec = sample.fields.inputs?.[selected];
      const shape = node.output_shapes?.[port];
      const dtype = node.output_dtypes?.[port];
      const compatible = spec && (!shape || spec.shape?.length === shape.length &&
        shape.every((dimension, index) => dimension == null || dimension === spec.shape[index])) && (!dtype || dtype === spec.dtype);
      setMap(selected);
      setPreview(sample);
      onPreview?.(sample);
      if (bindSuggested && compatible) direct = [sample.binding, selected];
    });
    if (direct) commit(...direct);
  }
  function commit(binding, field) {
    if (!field) return;
    const operations = [];
    if (JSON.stringify(graph.data) !== JSON.stringify(binding)) {
      operations.push({ action: "update_graph", changes: { data: binding } });
    }
    operations.push({ action: "update_node", id: node.id, changes: { data_fields: { ...node.data_fields, [port]: field } } });
    edit(operations);
  }
  const sourceOptions = [
    ...(graph.data ? [["current", graph.data.factory]] : []),
    ["custom", t("customFactory")], ["files", t("chooseDataFile")],
  ];
  return <section className="port-details">
    <label className="form">{t("dataSource")}<select name="source" aria-label={t("dataSource")} value={source}
      onChange={event => { setSource(event.target.value); setPreview(null); setMessage(""); }}>
      {sourceOptions.map(([id, title]) => <option key={id} value={id}>{title}</option>)}
    </select></label>
    {source === "current" && <button onClick={() => previewFields(null)}>{t("readFields")}</button>}
    {source === "custom" && <form id={factoryForm} className="form" onSubmit={event => {
      event.preventDefault();
      try {
        const values = new FormData(event.currentTarget);
        const binding = { factory: values.get("factory").trim(), params: object(values.get("params")), binding: "envelope" };
        setMessage("");
        previewFields(binding, event.nativeEvent.submitter?.value === "bind");
      } catch (error) { setMessage(error.message); }
    }}>
      <label>{t("dataFactory")}<input name="factory" placeholder="data:batch" required /></label>
      <details><summary>{t("parameters")}</summary><label>{t("parameters")}<textarea name="params" rows={2} placeholder="{}" /></label></details>
      <div className="command-row"><button>{t("readFields")}</button>{!preview && <CardSubmit form={factoryForm} className="primary" value="bind">{t("bindSuggested")}</CardSubmit>}</div>
    </form>}
    {source === "files" && <DataSources graph={graph} request={request} edit={edit} bindingPreview={previewFields} t={t} />}
    {message && <p role="alert" className="error">{message}</p>}
    {preview && <form id={bindingForm} className="form" onSubmit={event => { event.preventDefault(); commit(preview.binding, map); }}>
      <label>{t("boundField")}<select name="boundField" aria-label={t("boundField")} required value={map}
        onChange={event => setMap(event.target.value)}>
        <option value="">{t("choose")}</option>
        {Object.entries(preview.fields?.inputs || {}).map(([name, value]) =>
          <option key={name} value={name}>{name} · {value.dtype} [{value.shape?.join(", ")}]</option>)}
      </select></label>
      {preview.fields?.inputs?.[map] && <dl className="facts">
        <dt>{t("shape")}</dt><dd>[{preview.fields.inputs[map].shape?.join(", ")}]</dd>
        <dt>{t("dtype")}</dt><dd>{preview.fields.inputs[map].dtype}</dd>
      </dl>}
      <CardSubmit form={bindingForm} className="primary" disabled={!map}>{t("bindPort")}</CardSubmit>
    </form>}
  </section>;
}

export function OutputPort({ graph, node, port, fields, observed, edit, preview, request, replay, capture, trust, t }) {
  const formId = React.useId();
  const prior = (graph.objectives || []).find(objective => objective.output === node.id);
  const [loss, setLoss] = useState(prior?.loss || "");
  const [catalog, setCatalog] = useState([]);
  const [error, setError] = useState("");
  const targets = [...new Set([...Object.keys(fields?.targets || {}), ...Object.keys(observed?.target_observations || {})])];
  const signature = catalog.find(row => row.reference === loss)?.signature?.parameters || [];
  const options = factoryParameters({ signature: { parameters: signature } });
  const rules = node.draft_rules?.[port] || [];
  const relevant = observed?.supervision?.rules?.filter(rule => rule.port === "outputs[" + JSON.stringify(node.output_name || node.id) + "]") || [];
  function discover() {
    if (!trust()) return;
    return request(t("discovery"), async () => {
      const { probes } = await workspace({ action: "catalog", library: "torch.nn", category: "operator" });
      setCatalog((probes || []).flatMap(row => row.operator_catalog?.operators || [])
        .filter(row => row.source_module?.split(".").includes("loss") && row.kind === "class"));
    });
  }
  function save(event) {
    event.preventDefault();
    try {
      const values = new FormData(event.currentTarget);
      const semantics = { ...node.semantics };
      const semantic = values.get("semantic").trim();
      if (semantic) semantics[port] = semantic;
      else delete semantics[port];
      const draftRules = { ...node.draft_rules };
      const mode = values.get("finite");
      const remaining = rules.filter(rule => rule.kind !== "finite");
      if (mode) remaining.push({ kind: "finite", mode });
      if (remaining.length) draftRules[port] = remaining;
      else delete draftRules[port];
      const operations = [{ action: "update_node", id: node.id, changes: { semantics, draft_rules: draftRules } }];
      if (loss.trim()) {
        const target = values.get("target").trim();
        if (!target) throw new Error(t("missingDataField"));
        const params = readFactoryParameters(values, options, object(values.get("params")));
        const objective = { output: node.id, target, loss: loss.trim(), loss_params: params, weight: prior?.weight || 1 };
        operations.push(prior ? { action: "update_graph", changes: {
          objectives: graph.objectives.map(item => item === prior ? objective : item),
        } } : { action: "add_objective", objective });
      }
      setError("");
      edit(operations);
    } catch (error) { setError(error.message); }
  }
  function enforce() {
    const next = [...rules.filter(rule => rule.kind !== "finite"), { kind: "finite", mode: "require" }];
    edit([{ action: "update_node", id: node.id, changes: { draft_rules: { ...node.draft_rules, [port]: next } } }]);
  }
  return <section className="port-details">
    <h3>{t("guard")}</h3>
    {!rules.some(rule => rule.kind === "finite" && rule.mode === "require") &&
      <button type="button" className="port-shortcut" onClick={enforce}>{t("requireFinite")}</button>}
    <form id={formId} className="form" onSubmit={save}>
      {rules.length > 0 && !node.semantics?.[port] && <p className="inline-warning">{t("markOutput")}</p>}
      <label>{t("semantic")}<input name="semantic" defaultValue={node.semantics?.[port] || ""} /></label>
      <label>{t("finite")}<select aria-label={t("finite")} name="finite" defaultValue={rules.find(rule => rule.kind === "finite")?.mode || ""}>
        <option value="">{t("choose")}</option><option value="observe">{t("observe")}</option><option value="require">{t("require")}</option>
      </select></label>
      {relevant.map(rule => <p key={rule.rule_id}>{rule.kind} · {t("evaluatedSteps")} {rule.steps_observed} · {t("violations")} {rule.violation_count}</p>)}
      <details open={!!prior}>
        <summary>{t("loss")}</summary>
        <div className="form port-loss">
          <label>{t("labelTarget")}{targets.length
            ? <select name="target" defaultValue={prior?.target || (targets.length === 1 ? targets[0] : "")}>
              <option value="">{t("choose")}</option>
              {[...new Set([...targets, ...(prior?.target ? [prior.target] : [])])].map(name => <option key={name}>{name}</option>)}
            </select> : <input name="target" defaultValue={prior?.target || ""} />}</label>
          {graph.data && !targets.length && <button type="button" onClick={preview}>{t("readFields")}</button>}
          <FactoryChoice caption={t("loss")} items={catalog} selected={loss} choose={setLoss} discover={discover} field="loss" t={t} />
          <TypedParameters key={loss} items={options} initial={prior?.loss === loss ? prior.loss_params : {}} t={t} />
          <details><summary>{t("additionalParameters")}</summary><label>{t("parameters")}
            <textarea name="params" rows={2} defaultValue={JSON.stringify(prior?.loss_params || {})} /></label></details>
        </div>
      </details>
      {error && <p role="alert" className="error">{error}</p>}
      <CardSubmit form={formId} className="primary">{t("saveProtection")}</CardSubmit>
    </form>
    {capture && <button onClick={replay}>{t("replay")}</button>}
  </section>;
}
