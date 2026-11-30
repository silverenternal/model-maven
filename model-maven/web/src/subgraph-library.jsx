import React, { useEffect, useState } from "react";
import { workspace } from "./api";

const library = operation => workspace({ action: "subgraph_library", operation });
const parameterType = value => typeof value === "number" ? "number" : typeof value === "boolean" ? "boolean" : "string";

export function SubgraphLibrary({ state, picked, capture, request, notify, finish, t }) {
  const [rows, setRows] = useState([]);
  const [id, setId] = useState("");
  const [review, setReview] = useState(null);
  const [search, setSearch] = useState("");
  const graph = state.graph;
  const card = rows.find(row => row.id === id);
  const content = card?.content;
  const fragment = content?.subgraph;
  useEffect(() => { library({ kind: "list" }).then(result => setRows(result.cards)).catch(notify); }, []);

  function register(card) {
    setRows(previous => [...previous.filter(row => row.id !== card.id), card]);
    setId(card.id);
    setReview(null);
  }
  function save(event) {
    event.preventDefault();
    if (!capture || !window.confirm(t("trust"))) return;
    const fields = new FormData(event.currentTarget);
    const nodes = fields.getAll("blocks");
    request(t("saveSubgraph"), async () => {
      const result = await library({ kind: "save", base: state.revision, title: fields.get("title"), capture, nodes });
      register(result.card);
    });
  }
  function restore(event) {
    event.preventDefault();
    const file = new FormData(event.currentTarget).get("card");
    if (!file || file.size > 128 * 1024) return;
    request(t("importSubgraph"), async () => {
      const result = await library({ kind: "import", card: JSON.parse(await file.text()) });
      register(result.card);
    });
  }
  function download() {
    const element = document.createElement("a");
    const url = URL.createObjectURL(new Blob([JSON.stringify(card, null, 2)], { type: "application/json" }));
    element.href = url;
    element.download = "model-maven-subgraph.json";
    element.click();
    setTimeout(() => URL.revokeObjectURL(url), 1000);
  }
  function prepare(event) {
    event.preventDefault();
    const fields = new FormData(event.currentTarget);
    const mapping = Object.fromEntries(fragment.boundaries.map(boundary => {
      const target = JSON.parse(fields.get("boundary:" + boundary.id));
      if (boundary.direction === "out" && fields.get("replace:" + boundary.id)) {
        const previous = graph.edges.find(edge => edge.to.node === target.node && edge.to.port === target.port);
        if (previous) target.replace_from = previous.from;
      }
      return [boundary.id, target];
    }));
    const factories = Object.fromEntries(fragment.definitions.map(def => [def.id, {
      reference: fields.get("factory:" + def.id).trim(),
      parameters: Object.fromEntries(Object.entries(def.params || {}).map(([key, value]) => [key, parameterType(value)])),
    }]));
    const operation = { kind: "insert", base: state.revision, id, prefix: fields.get("prefix").trim(), mapping, factories };
    request(t("reviewSubgraph"), async () => {
      const result = await library(operation);
      setReview({ operation, result });
    });
  }

  return <div className="variant-panel">
    <details open={picked.length > 1}><summary>{t("saveSubgraph")}</summary>
      <form className="form port-loss" onSubmit={save}>
        <label>{t("variantTitle")}<input name="title" required maxLength="100" /></label>
        <div className="node-checklist">{graph.nodes.filter(node => !["input", "output"].includes(node.kind)).map(node =>
          <label key={node.id} className="check-row"><input name="blocks" type="checkbox" value={node.id} defaultChecked={picked.includes(node.id)} />
            {node.label || node.id}</label>)}</div>
        {!capture && <p>{t("captureBeforeExperiment")}</p>}
        <button disabled={!capture}>{t("saveSubgraph")}</button>
      </form>
    </details>
    <details><summary>{t("importSubgraph")}</summary>
      <form className="form port-loss" onSubmit={restore}>
        <label>{t("fileName")}<input name="card" type="file" accept=".json,application/json" required /></label>
        <button>{t("importSubgraph")}</button>
      </form>
    </details>
    {rows.length > 0 && <>
      <label>{t("search")}<input value={search} onChange={event => setSearch(event.target.value)} /></label>
      <div className="command-results">
        {rows.filter(row => [row.content.title, ...row.content.subgraph.boundaries.map(boundary => boundary.inside.port),
          ...row.content.subgraph.definitions.map(definition => definition.factory)]
          .some(text => text.toLowerCase().includes(search.toLowerCase()))).map(row =>
          <button key={row.id} aria-pressed={id === row.id} onClick={() => { setId(row.id); setReview(null); }}>{row.content.title}</button>)}
      </div>
    </>}
    {fragment && <section className="delivery-review" key={id}>
      <div className="command-row"><h3>{content.title}</h3><button onClick={download}>{t("exportSubgraph")}</button></div>
      <p>{fragment.nodes.length} {t("nodes")} · {fragment.boundaries.length} {t("connections")} · PyTorch {fragment.source_torch}</p>
      <form className="form" onSubmit={prepare} onChange={() => setReview(null)}>
        <label>{t("componentPrefix")}<input name="prefix" required /></label>
        {fragment.definitions.map(def => <label key={def.id}>{def.id}<input name={"factory:" + def.id} defaultValue={def.factory} required /></label>)}
        {fragment.boundaries.map(boundary => <div key={boundary.id}>
          <label>{boundary.inside.node}.{boundary.inside.port} · {t(boundary.direction === "in" ? "from" : "to")}
            <select name={"boundary:" + boundary.id} required>
              <option value="">{t("choose")}</option>{graph.nodes.flatMap(node =>
                (boundary.direction === "in" ? node.outputs : node.inputs).map(port => {
                  const value = JSON.stringify({ node: node.id, port });
                  return <option key={value} value={value}>{node.label || node.id}.{port}</option>;
                }))}
            </select>
          </label>
          {boundary.direction === "out" && <label className="check-row">
            <input name={"replace:" + boundary.id} type="checkbox" />{t("replaceIncoming")}</label>}
        </div>)}
        <button>{t("reviewSubgraph")}</button>
      </form>
      {review && <>
        <ol className="compact-list">{review.result.plan.mapping.map(row => <li key={row.boundary}>
          {row.boundary} → {row.destination.node}.{row.destination.port}
        </li>)}</ol>
        <button className="primary" disabled={!capture || state.revision !== review.operation.base}
          onClick={() => {
            if (!window.confirm(t("trust"))) return;
            request(t("insertSubgraph"), async () => {
              const result = await library({ ...review.operation, review: review.result.confirmation, capture, request_id: crypto.randomUUID() });
              finish(result.view);
            });
          }}>{t("insertSubgraph")}</button>
      </>}
    </section>}
  </div>;
}
