import React, { useEffect, useState } from "react";
import { workspace } from "./api";

export function ExperiencePanel({ state, selection, writable, verified, request, edit, t }) {
  const [evidence, setEvidence] = useState(null);
  const [source, setSource] = useState(null);
  const [preview, setPreview] = useState(null);
  const [published, setPublished] = useState(null);
  const invoke = operation => workspace({ action: "experiences", base: state.revision, operation });
  const taskMatches = (verified?.evidence || []).filter(row => row.experience?.editable_subgraph?.version === 1);
  const matches = evidence ? evidence.evidence || [] : taskMatches;
  const activeEvidence = evidence || verified;

  return <details className="knowledge-sources">
    <summary>{t("portableSubgraph")}</summary>
    <form className="form" onSubmit={event => {
      event.preventDefault();
      const intent = new FormData(event.currentTarget).get("intent").trim();
      if (!window.confirm(t("trust"))) return;
      request(t("searchSubgraphs"), async () => {
        setEvidence(await invoke({ kind: "search", intent, anchor: selection.node || null, subgraph: true }));
        setSource(null); setPreview(null);
      });
    }}>
      <label>{t("subgraphRequirements")}<input name="intent" maxLength="500" required /></label>
      <button>{t("searchSubgraphs")}</button>
    </form>
    <details>
      <summary>{t("openExperienceReceipt")}</summary>
      <form className="form" onSubmit={event => {
        event.preventDefault();
        const input = new FormData(event.currentTarget).get("receipt");
        request(t("openExperienceReceipt"), async () => {
          const {record, document} = JSON.parse(input);
          setEvidence(await invoke({kind:"resolve", record, document}));
          setSource(null); setPreview(null);
        });
      }}>
        <label>{t("experienceReceipt")}<textarea name="receipt" rows={3} maxLength={5200} required /></label>
        <button>{t("openExperienceReceipt")}</button>
      </form>
    </details>
    {evidence && (evidence.evidence || []).length === 0 && <p role="status">{t("evidence_no_matches")}</p>}
    {matches.map(row => <button key={row.id} onClick={() => request(t("portableSubgraph"), async () => {
      const result = await invoke({ kind: "inspect", evidence: activeEvidence, citation: row.id });
      setSource({ citation: row.id, ...result }); setPreview(null);
    })}>{row.experience?.title || row.title || row.record_id}</button>)}
    {source?.subgraph && <form className="form" onSubmit={event => {
      event.preventDefault();
      const fields = new FormData(event.currentTarget);
      request(t("reviewCandidate"), async () => {
        const mapping = Object.fromEntries(source.subgraph.boundaries.map(port => [port.id, JSON.parse(fields.get("port:" + port.id))]));
        const factories = Object.fromEntries(source.subgraph.definitions.map(def => [def.id, {
          reference: fields.get("factory:" + def.id).trim(),
          parameters: Object.fromEntries(Object.entries(def.params || {}).map(([name, value]) => [name,
            ["number", "boolean"].includes(typeof value) ? typeof value : "string"])),
        }]));
        const result = await invoke({ kind: "adapt", evidence: activeEvidence, citation: source.citation, prefix: fields.get("prefix").trim(), mapping, factories });
        const merged = await workspace({ action: "preview_edit", base: state.revision, operations: result.operations });
        setPreview({ operations: result.operations, revision: state.revision, graph: merged.graph });
      });
    }}>
      <label>{t("componentPrefix")}<input name="prefix" required /></label>
      {source.subgraph.boundaries.map(port => <label key={port.id}>{t("connection")} · {port.id}
        <select name={"port:" + port.id} required defaultValue="">
          <option value="">{t("choose")}</option>
          {state.graph.nodes.flatMap(node => (port.direction === "in" ? node.outputs : node.inputs).map(name =>
            <option key={node.id + ":" + name} value={JSON.stringify({ node: node.id, port: name })}>{node.id}.{name}</option>))}
        </select>
      </label>)}
      {source.subgraph.definitions.map(def => <label key={def.id}>{t("component")} · {def.id}
        <input name={"factory:" + def.id} required defaultValue={def.factory} />
      </label>)}
      <button>{t("reviewCandidate")}</button>
    </form>}
    {preview && <section className="result">
      <p>{preview.graph.nodes.length} {t("nodes")} · {preview.graph.edges.length} {t("links")}</p>
      <button className="primary" disabled={preview.revision !== state.revision} onClick={() => edit(preview.revision, preview.operations)}>{t("apply")}</button>
    </section>}
    {writable && <details className="knowledge-sources">
      <summary>{t("publishedSubgraphs")}</summary>
      <button onClick={() => request(t("publishedSubgraphs"), async () => setPublished(await invoke({ kind: "list" })))}>{t("refreshScope")}</button>
      {(published?.records || []).map(entry => {
        const record = typeof entry === "string" ? entry : entry.record_id || entry.id;
        return <article className="source-record" key={record}>
          <code>{entry.title || record}</code>
          <button className="danger" onClick={() => {
            if (!window.confirm(t("confirmKnowledge"))) return;
            request(t("withdrawSource"), async () => {
              await invoke({ kind: "withdraw", record });
              setPublished(await invoke({ kind: "list" }));
              setEvidence(null); setPreview(null); setSource(null);
            });
          }}>{t("withdrawSource")}</button>
        </article>;
      })}
    </details>}
  </details>;
}

export function ShareSubgraph({ state, graph, task, check, request, t }) {
  const [review, setReview] = useState(null);
  const [published, setPublished] = useState(null);
  const invoke = operation => workspace({ action: "experiences", base: state.revision, operation });
  return <details>
    <summary>{t("shareSubgraph")}</summary>
    <form className="form" onChange={() => setReview(null)} onSubmit={event => {
      event.preventDefault();
      const fields = new FormData(event.currentTarget);
      const nodes = fields.getAll("nodes");
      if (!nodes.length) return;
      const operation = { kind: "share", task, check, title: fields.get("title").trim(), nodes, anchor: nodes[0] };
      request(t("shareSubgraph"), async () => setReview({ operation, result: await invoke(operation) }));
    }}>
      <label>{t("label")}<input name="title" required maxLength="120" /></label>
      <div className="node-checklist">{graph.nodes.filter(node => ["call", "add", "concat", "cast", "clone", "mean_dynamic"].includes(node.kind)).map(node =>
        <label key={node.id} className="check-row"><input name="nodes" type="checkbox" value={node.id} />{node.label || node.id}</label>)}
      </div>
      <button>{t("reviewCandidate")}</button>
    </form>
    {review && <div className="result">
      <p>{review.result.document?.subgraph?.nodes?.length} {t("nodes")} · {review.result.document?.subgraph?.boundaries?.length} {t("connection")}</p>
      <button className="primary" disabled={!!published} onClick={() => {
        if (!window.confirm(t("confirmKnowledge"))) return;
        request(t("shareSubgraph"), async () => setPublished(await invoke({ ...review.operation, confirmation: review.result.confirmation })));
      }}>{t("publishSubgraph")}</button>
      {published && <p role="status">{published.status}</p>}
      {published?.document && <button onClick={() => request(t("copyExperienceReceipt"), () => navigator.clipboard.writeText(
        JSON.stringify({record:published.record_id, document:published.document}, null, 2)
      ))}>{t("copyExperienceReceipt")}</button>}
    </div>}
  </details>;
}

export function TaskDecisions({ id, state, sourceEpoch, request, t }) {
  const [items, setItems] = useState([]);
  const [refresh, setRefresh] = useState(null);
  const invoke = operation => workspace({ action: "decisions", id, base: state.revision, operation });
  const list = () => invoke({ kind: "read" }).then(result => setItems(result.decisions || []));
  useEffect(() => { list().catch(() => setItems([])); }, [id, state.revision]);
  useEffect(() => {
    if (!sourceEpoch || !items.length) return;
    invoke({ kind: "refresh" }).then(setRefresh).then(list).catch(() => {});
  }, [sourceEpoch]);

  return <details className="knowledge-sources">
    <summary>{t("reviewDecisions")}</summary>
    <button onClick={() => request(t("reviewDecisions"), async () => {
      setRefresh(await invoke({ kind: "refresh" })); await list();
    })}>{t("refreshScope")}</button>
    {refresh && <p role="status">{t("impactedDecisions")} · {(refresh.stale_decisions || []).join(", ") || "0"}</p>}
    {items.map(row => <article className="source-record" key={row.id}>
      <div><strong>{row.field || row.id}</strong><span>{row.stale ? t("candidateStale") : row.check}</span></div>
      {!row.stale && row.measurement && <span>{row.measurement.passed ? t("candidatePassed") : t("reviewCandidate")}</span>}
      {!row.stale && !row.measurement && <button onClick={() => request(t("verifyCandidate"), async () => {
        const running = await invoke({ kind: "run", decision: row.id, version: row.version });
        if (!running.job) return;
        for (let i = 0; i < 24; i++) {
          const next = await invoke({ kind: "collect", decision: row.id, version: row.version, job: running.job });
          if (next.status === "ready") { await list(); return; }
          await new Promise(resolve => setTimeout(resolve, 750));
        }
        await list();
      })}>{t("verifyCandidate")}</button>}
    </article>)}
  </details>;
}
