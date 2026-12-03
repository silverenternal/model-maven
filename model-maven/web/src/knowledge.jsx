import React, { useState } from "react";
import { workspace } from "./api";
import { KnowledgeImport } from "./knowledge-import";

export function KnowledgeSources({ request, refresh, t }) {
  const [scope, setScope] = useState(null);
  const [result, setResult] = useState(null);
  const [impacted, setImpacted] = useState([]);
  const [coverage, setCoverage] = useState(null);
  const load = () => workspace({ action: "knowledge", operation: "scope", parameters: {} }).then(value => setScope(value.result));
  const loadCoverage = cursor => request(t("indexCoverage"), async () => {
    const value = await workspace({action:"knowledge", operation:"coverage", parameters:{cursor}});
    setCoverage(value.result);
  });

  function change(operation, fields) {
    if (!window.confirm(t("confirmKnowledge"))) return;
    request(t("knowledgeSources"), async () => {
      const value = await workspace({
        action: "knowledge", operation, parameters: { ...fields, if_snapshot: scope.snapshot_id },
      });
      setResult(value.result);
      if (value.result?.retired_record) {
        const result = await workspace({ action: "knowledge_impact", records: [value.result.retired_record] }).catch(() => null);
        setImpacted(result?.effects || []);
      }
      await load();
      await refresh();
    });
  }

  return <details className="knowledge-sources" onToggle={event => {
    if (event.currentTarget.open && !scope) request(t("knowledgeSources"), load);
  }}>
    <summary>{t("knowledgeSources")}</summary>
    <button onClick={() => request(t("knowledgeSources"), load)}>{t("refreshScope")}</button>
    <button onClick={() => loadCoverage(null)}>{t("indexCoverage")}</button>
    {coverage && <div className="result">
      <ul className="compact-list">{(coverage.groups || []).map(row => <li key={row.source_family + ":" + row.language}>
        {row.source_family || coverage.dataset_id} · {row.language || ""} · {row.records} · {t("indexMissing")} {row.missing_or_stale_pair}
      </li>)}</ul>
      {coverage.next_cursor && <button onClick={() => loadCoverage(coverage.next_cursor)}>{t("next")}</button>}
    </div>}
    {scope && <>
      <ul className="compact-list">{scope.groups?.map(group => <li key={group.label}>
        <strong>{group.label}</strong> · {group.record_ids.length}
      </li>)}</ul>
      {scope.workspace_configured && <form className="form" onSubmit={event => {
        event.preventDefault();
        const data = new FormData(event.currentTarget);
        change("register", { path: data.get("path").trim() });
      }}>
        <label>{t("workspaceSource")}<input name="path" placeholder="docs/model.md" required /></label>
        <button>{t("registerSource")}</button>
      </form>}
      {(scope.workspace_sources || []).map(source => <article className="source-record" key={source.path}>
        <div><code>{source.path}</code><span>{source.status}</span></div>
        <button onClick={() => {
          const destination = window.prompt(t("renameSource"), source.path);
          if (destination && destination.trim() !== source.path) change("rename", {
            path: source.path, new_path: destination.trim(), if_record: source.record,
          });
        }}>{t("rename")}</button>
        <button className="danger" onClick={() => change("withdraw", { path: source.path, if_record: source.record })}>
          {t("withdrawSource")}
        </button>
      </article>)}
      {result?.status && <p role="status">{t("evidenceStatus")} · {result.status}</p>}
      <KnowledgeImport key={scope.snapshot_id} scope={scope} request={request} refresh={async () => { await load(); await refresh(); }} t={t} />
      {impacted.length > 0 && <div className="result">
        <strong>{t("impactedDecisions")}</strong>
        <ul className="compact-list">{impacted.map(item => <li key={item.task + ":" + item.decision}>
          <a href={"?task=" + encodeURIComponent(item.task)}>{item.subject || item.decision} · {item.field || ""}</a>
        </li>)}</ul>
      </div>}
    </>}
  </details>;
}
