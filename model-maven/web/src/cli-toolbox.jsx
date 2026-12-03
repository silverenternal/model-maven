import React, { useEffect, useState } from "react";
import { workspace } from "./api";

const invoke = operation => workspace({ action: "cli_toolbox", operation });

export function AugmentSection({ request, t }) {
  const [split, setSplit] = useState("train");
  const [steps, setSteps] = useState([]);
  const [loaded, setLoaded] = useState(false);

  const load = currentSplit => invoke({ kind: "augment_list", split: currentSplit })
    .then(data => { setSteps(data.steps || data.pipeline || []); setLoaded(true); });

  return <details className="knowledge-sources" onToggle={event => {
    if (event.currentTarget.open && !loaded) request(t("augmentPipeline"), () => load(split));
  }}>
    <summary>{t("augmentPipeline")}</summary>
    <div className="command-row">
      {["train", "eval"].map(value => <button key={value} type="button" aria-pressed={split === value}
        onClick={() => { setSplit(value); request(t("augmentPipeline"), () => load(value)); }}>{value}</button>)}
      <button type="button" onClick={() => request(t("augmentPipeline"), () => load(split))}>{t("refreshScope")}</button>
    </div>
    {steps.length > 0 ? <ol className="compact-list">{steps.map((item, idx) => {
      const id = item.id || String(idx);
      return <li key={id}>
        <span><strong>{id}</strong> · {item.kind || item.transform}{item.target ? ` (${item.target})` : ""}</span>
        <div className="command-row">
          {idx > 0 && <button type="button" onClick={() => request(t("augmentPipeline"), async () => {
            await invoke({ kind: "augment_move", split, id, before: steps[idx - 1].id });
            await load(split);
          })}>↑</button>}
          <button type="button" className="danger" onClick={() => request(t("augmentPipeline"), async () => {
            await invoke({ kind: "augment_remove", split, id });
            await load(split);
          })}>{t("delete")}</button>
        </div>
      </li>;
    })}</ol> : <p>{t("noAugmentSteps")}</p>}
    <form className="form" onSubmit={event => {
      event.preventDefault();
      const form = new FormData(event.currentTarget);
      const params = (form.get("params") || "").split("\n").map(s => s.trim()).filter(Boolean);
      request(t("addAugmentStep"), async () => {
        await invoke({
          kind: "augment_add",
          split,
          id: form.get("id").trim(),
          transform: form.get("transform"),
          target: form.get("target")?.trim() || null,
          scale: form.get("scale")?.trim() || null,
          entrypoint: form.get("entrypoint")?.trim() || null,
          parameters: params,
          dry_run: false,
        });
        event.target.reset();
        await load(split);
      });
    }}>
      <div className="field-row">
        <label>{t("id")}<input name="id" placeholder="flip_1" required /></label>
        <label>{t("augmentKind")}<select name="transform">
          {["RandomHorizontalFlip", "Resize", "RandomResizedCrop", "ToTensor", "Normalize", "custom"].map(k => <option key={k}>{k}</option>)}
        </select></label>
      </div>
      <div className="field-row">
        <label>{t("labelTarget")}<input name="target" placeholder="args.0" /></label>
        <label>{t("augmentScale")}<input name="scale" placeholder="0.08,1.0" /></label>
      </div>
      <details><summary>{t("advancedOptions")}</summary>
        <label>{t("customPython")}<input name="entrypoint" placeholder="transforms:my_aug" /></label>
        <label>{t("parameters")} (NAME=JSON)<textarea name="params" rows={2} placeholder={"size=[224,224]\np=0.5"} /></label>
      </details>
      <button>{t("addAugmentStep")}</button>
    </form>
  </details>;
}

export function SupervisionSection({ request, t }) {
  const [marks, setMarks] = useState([]);
  const [rules, setRules] = useState([]);
  const [preview, setPreview] = useState(null);
  const [loaded, setLoaded] = useState(false);

  const loadAll = async () => {
    const [m, r] = await Promise.all([
      invoke({ kind: "marks_list" }).catch(() => ({ marks: [] })),
      invoke({ kind: "supervise_rules" }).catch(() => ({ rules: [] })),
    ]);
    setMarks(m.marks || []);
    setRules(r.rules || []);
    setLoaded(true);
  };

  return <section className="stage-card">
    <header className="section-tools">
      <h2>{t("supervisionCenter")}</h2>
      <div className="command-row">
        <button type="button" onClick={() => request(t("supervisionCenter"), loadAll)}>{t("refreshScope")}</button>
        <button type="button" className="primary" onClick={() => {
          if (!window.confirm(t("trust"))) return;
          request(t("supervisePreview"), async () => setPreview(await invoke({ kind: "supervise_preview" })));
        }}>{t("supervisePreview")}</button>
      </div>
    </header>
    {!loaded && <p>{t("supervisionHint")}</p>}
    {marks.length > 0 && <div>
      <h3>{t("semanticMarks")} ({marks.length})</h3>
      <ul className="compact-list">{marks.map(item => <li key={item.id}>
        <span><strong>{item.id}</strong> · <code>{item.path}</code> ({item.port}) · {item.role}</span>
        <button type="button" className="danger" onClick={() => request(t("semanticMarks"), async () => {
          await invoke({ kind: "mark_remove", id: item.id });
          await loadAll();
        })}>{t("delete")}</button>
      </li>)}</ul>
    </div>}
    {rules.length > 0 && <div>
      <h3>{t("supervisionRules")} ({rules.length})</h3>
      <ul className="compact-list">{rules.map(rule => <li key={rule.id}>
        <span><strong>{rule.id}</strong> · {rule.mark} · {rule.kind} ({rule.mode})</span>
        <button type="button" className="danger" onClick={() => request(t("supervisionRules"), async () => {
          await invoke({ kind: "supervise_rule_remove", id: rule.id });
          await loadAll();
        })}>{t("delete")}</button>
      </li>)}</ul>
    </div>}
    <details className="knowledge-sources">
      <summary>{t("addSemanticMark")}</summary>
      <form className="form" onSubmit={event => {
        event.preventDefault();
        if (!window.confirm(t("trust"))) return;
        const form = new FormData(event.currentTarget);
        request(t("addSemanticMark"), async () => {
          await invoke({
            kind: "mark_add",
            path: form.get("path").trim(),
            port: form.get("port").trim(),
            role: form.get("role").trim(),
            meaning: form.get("meaning").trim(),
            id: form.get("id")?.trim() || null,
          });
          event.target.reset();
          await loadAll();
        });
      }}>
        <div className="field-row">
          <label>{t("modulePath")}<input name="path" placeholder="model" required /></label>
          <label>{t("portPath")}<input name="port" placeholder="outputs.logits" required /></label>
        </div>
        <div className="field-row">
          <label>{t("semanticRole")}<input name="role" placeholder="logits" required /></label>
          <label>{t("id")}<input name="id" placeholder="optional" /></label>
        </div>
        <label>{t("semanticMeaning")}<input name="meaning" placeholder="Class score distribution before softmax" required /></label>
        <button>{t("addSemanticMark")}</button>
      </form>
    </details>
    <details className="knowledge-sources">
      <summary>{t("addSupervisionRule")}</summary>
      <form className="form" onSubmit={event => {
        event.preventDefault();
        const form = new FormData(event.currentTarget);
        const num = name => { const v = form.get(name)?.trim(); return v ? Number(v) : null; };
        request(t("addSupervisionRule"), async () => {
          await invoke({
            kind: "supervise_rule_add",
            mark: form.get("mark").trim(),
            rule_kind: form.get("rule_kind"),
            mode: form.get("mode"),
            min: num("min"),
            max: num("max"),
            weight: num("weight"),
            target_path: form.get("target_path")?.trim() || null,
            axis: num("axis"),
            plugin: form.get("plugin")?.trim() || null,
          });
          event.target.reset();
          await loadAll();
        });
      }}>
        <div className="field-row">
          <label>{t("semanticMarks")}<input name="mark" placeholder={marks[0]?.id || "mark_id"} required /></label>
          <label>{t("ruleKind")}<select name="rule_kind">
            {["finite", "range", "batch-alignment", "custom-validator", "custom-penalty"].map(k => <option key={k}>{k}</option>)}
          </select></label>
          <label>{t("ruleMode")}<select name="mode">
            {["observe", "require", "penalty"].map(m => <option key={m}>{m}</option>)}
          </select></label>
        </div>
        <div className="field-row">
          <label>min<input name="min" type="number" step="any" /></label>
          <label>max<input name="max" type="number" step="any" /></label>
          <label>weight<input name="weight" type="number" step="any" min="0" /></label>
        </div>
        <details><summary>{t("advancedOptions")}</summary>
          <div className="field-row">
            <label>target-path<input name="target_path" placeholder="batch.kwargs.labels" /></label>
            <label>axis<input name="axis" type="number" min="0" /></label>
          </div>
          <label>plugin<input name="plugin" placeholder="rules:check_norm" /></label>
        </details>
        <button>{t("addSupervisionRule")}</button>
      </form>
    </details>
    {preview && <div className="result">
      <strong>{t("supervisePreview")}</strong>
      <details open><summary>{t("details")}</summary><pre className="technical-result">{JSON.stringify(preview, null, 2)}</pre></details>
    </div>}
  </section>;
}

export function CliToolboxDialog({ request, t }) {
  const [tab, setTab] = useState("env");
  const [output, setOutput] = useState(null);
  const [historyRows, setHistoryRows] = useState([]);
  const [restorePlan, setRestorePlan] = useState(null);
  const [components, setComponents] = useState([]);
  const [bundlePlan, setBundlePlan] = useState(null);

  useEffect(() => {
    if (tab === "config") {
      invoke({ kind: "config_history" }).then(res => { setHistoryRows(res.history || res.entries || []); setOutput(res); }).catch(() => {});
    } else if (tab === "components") {
      invoke({ kind: "component_list", query: null }).then(res => { setComponents(res.components || []); setOutput(res); }).catch(() => {});
    }
  }, [tab]);

  return <div className="form">
    <div className="command-row toolbox-tabs" role="tablist">
      {[["env", "toolboxEnv"], ["config", "toolboxConfig"], ["components", "toolboxComponents"], ["assembly", "toolboxAssembly"]].map(([id, key]) =>
        <button key={id} type="button" role="tab" aria-selected={tab === id} aria-pressed={tab === id}
          onClick={() => { setTab(id); setOutput(null); }}>{t(key)}</button>)}
    </div>

    {tab === "env" && <div className="form">
      <div className="command-row">
        <button type="button" className="primary" onClick={() => request("Doctor", async () => setOutput(await invoke({ kind: "doctor" })))}>{t("runDoctor")}</button>
        <button type="button" onClick={() => request("env check", async () => setOutput(await invoke({ kind: "env_check" })))}>env check</button>
        <button type="button" onClick={() => request("env devices", async () => setOutput(await invoke({ kind: "env_devices" })))}>env devices</button>
        <button type="button" onClick={() => request("env libraries", async () => setOutput(await invoke({ kind: "env_libraries" })))}>env libraries</button>
        <button type="button" onClick={() => request("discover", async () => setOutput(await invoke({ kind: "discover_project" })))}>discover</button>
        <button type="button" onClick={() => request(t("syncLocalRag"), async () => setOutput(await invoke({ kind: "sync_local_rag" })))}>{t("syncLocalRag")}</button>
      </div>
      <details className="knowledge-sources">
        <summary>{t("envLifecycle")}</summary>
        <form className="form" onSubmit={event => {
          event.preventDefault();
          if (!window.confirm(t("trust"))) return;
          const form = new FormData(event.currentTarget);
          const action = event.nativeEvent.submitter?.value || "lock";
          request("env " + action, async () => {
            if (action === "lock") {
              setOutput(await invoke({ kind: "env_lock", requirements: form.get("requirements") || null, refresh: form.get("refresh") === "on" }));
            } else if (action === "setup") {
              setOutput(await invoke({ kind: "env_setup", requirements: form.get("requirements") || null, venv: form.get("venv") || null, update_lock: form.get("refresh") === "on" }));
            } else if (action === "wheelhouse_check") {
              setOutput(await invoke({ kind: "wheelhouse_check", path: form.get("wheelhouse") || null }));
            } else if (action === "wheelhouse_archive") {
              setOutput(await invoke({ kind: "wheelhouse_archive", path: form.get("wheelhouse") || null }));
            }
          });
        }}>
          <div className="field-row">
            <label>requirements.txt<input name="requirements" defaultValue="requirements.txt" /></label>
            <label>venv<input name="venv" placeholder=".venv" /></label>
          </div>
          <label>wheelhouse<input name="wheelhouse" placeholder=".model-maven/wheelhouse" /></label>
          <label className="check-row"><input type="checkbox" name="refresh" />{t("refreshLock")}</label>
          <div className="command-row">
            <button value="lock">env lock</button>
            <button value="setup">env setup</button>
            <button value="wheelhouse_check">wheelhouse check</button>
            <button value="wheelhouse_archive">wheelhouse archive</button>
          </div>
        </form>
      </details>
    </div>}

    {tab === "config" && <div className="form">
      <div className="command-row">
        <button type="button" onClick={() => request(t("toolboxConfig"), async () => {
          const res = await invoke({ kind: "config_history" });
          setHistoryRows(res.history || res.entries || []);
          setOutput(res);
        })}>{t("refreshScope")}</button>
      </div>
      {historyRows.length > 0 && <ul className="compact-list">{historyRows.slice(0, 8).map(row => <li key={row.revision}>
        <code>{(row.revision || "").slice(0, 12)}</code><span>{row.updated_at || row.summary || ""}</span>
      </li>)}</ul>}
      <form className="form" onSubmit={event => {
        event.preventDefault();
        const form = new FormData(event.currentTarget);
        const fields = form.getAll("field");
        request("config restore", async () => {
          const res = await invoke({ kind: "config_restore", revision: form.get("revision").trim(), fields, apply: false, if_current: null });
          setRestorePlan({ revision: form.get("revision").trim(), fields, current: res.current_revision || res.if_current, preview: res });
          setOutput(res);
        });
      }}>
        <label>Revision<input name="revision" defaultValue={historyRows[0]?.revision || ""} required /></label>
        <div className="command-row">
          {["model", "model_params", "batch", "batch_params", "runtime_python"].map(f =>
            <label key={f} className="check-row"><input type="checkbox" name="field" value={f} defaultChecked={f === "model"} />{f}</label>)}
        </div>
        <button>{t("restorePreview")}</button>
      </form>
      {restorePlan?.current && <button className="primary" onClick={() => request("config restore --apply", async () => {
        const res = await invoke({
          kind: "config_restore", revision: restorePlan.revision, fields: restorePlan.fields,
          apply: true, if_current: restorePlan.current,
        });
        setRestorePlan(null);
        setOutput(res);
      })}>{t("apply")} ({restorePlan.current.slice(0, 8)})</button>}
    </div>}

    {tab === "components" && <div className="form">
      <div className="command-row">
        <button type="button" onClick={() => request("component list", async () => {
          const res = await invoke({ kind: "component_list", query: null });
          setComponents(res.components || []);
          setOutput(res);
        })}>component list</button>
        <button type="button" onClick={() => request("component discover", async () => setOutput(await invoke({ kind: "component_discover", distribution: null })))}>component discover</button>
      </div>
      {components.length > 0 && <ul className="compact-list">{components.map(c => {
        const cid = c.id || c.component_id;
        return <li key={cid}>
          <span><strong>{cid}</strong> · {c.version} ({c.kind})</span>
          <div className="command-row">
            <button type="button" onClick={() => request("component show", async () => setOutput(await invoke({ kind: "component_show", id: cid })))}>show</button>
            <button type="button" onClick={() => request("component check", async () => setOutput(await invoke({ kind: "component_check", id: cid })))}>check</button>
          </div>
        </li>;
      })}</ul>}
      <details className="knowledge-sources">
        <summary>{t("scaffoldComponent")}</summary>
        <form className="form" onSubmit={event => {
          event.preventDefault();
          const form = new FormData(event.currentTarget);
          request("component scaffold", async () => {
            const res = await invoke({
              kind: "component_scaffold",
              id: form.get("id").trim(),
              component_kind: form.get("component_kind"),
              version: form.get("version").trim(),
              output: form.get("output").trim(),
            });
            setOutput(res);
          });
        }}>
          <div className="field-row">
            <label>{t("id")}<input name="id" placeholder="local/res_block" required /></label>
            <label>Kind<select name="component_kind"><option>layer</option><option>layer-edit-provider</option></select></label>
          </div>
          <div className="field-row">
            <label>Version<input name="version" defaultValue="0.1.0" required /></label>
            <label>Output<input name="output" placeholder="extensions/res_block" required /></label>
          </div>
          <button>{t("scaffoldComponent")}</button>
        </form>
      </details>
    </div>}

    {tab === "assembly" && <div className="form">
      <div className="command-row">
        <button type="button" onClick={() => request("assembly show", async () => setOutput(await invoke({ kind: "assembly_show", config_only: true })))}>assembly show</button>
        <button type="button" onClick={() => request("assembly generate", async () => setOutput(await invoke({ kind: "assembly_generate", output: null })))}>assembly generate</button>
      </div>
      <details className="knowledge-sources" open>
        <summary>{t("exportRecipeBundle")}</summary>
        <form className="form" onSubmit={event => {
          event.preventDefault();
          const form = new FormData(event.currentTarget);
          const outputDir = form.get("output").trim();
          const mode = form.get("mode");
          request("recipe-bundle", async () => {
            const res = await invoke({
              kind: "recipe_bundle",
              graph: mode === "graph",
              scaffold: mode === "scaffold",
              output: outputDir,
              apply: false,
              if_plan: null,
            });
            setBundlePlan({ output: outputDir, mode, plan: res.plan_revision || res.revision });
            setOutput(res);
          });
        }}>
          <div className="field-row">
            <label>Mode<select name="mode"><option value="graph">model-graph.json</option><option value="scaffold">model-maven.json</option></select></label>
            <label>Output<input name="output" defaultValue="bundle_export" required /></label>
          </div>
          <button>{t("reviewDelivery")}</button>
        </form>
        {bundlePlan?.plan && <button className="primary" onClick={() => request("recipe-bundle --apply", async () => {
          const res = await invoke({
            kind: "recipe_bundle",
            graph: bundlePlan.mode === "graph",
            scaffold: bundlePlan.mode === "scaffold",
            output: bundlePlan.output,
            apply: true,
            if_plan: bundlePlan.plan,
          });
          setBundlePlan(null);
          setOutput(res);
        })}>{t("apply")} ({bundlePlan.plan.slice(0, 8)})</button>}
      </details>
    </div>}

    {output && <details open><summary>{t("details")}</summary>
      <pre className="technical-result">{JSON.stringify(output, null, 2)}</pre>
    </details>}
  </div>;
}

export function PlaygroundDialog({ state, request, onAcceptView, close, t }) {
  const [result, setResult] = useState(null);
  const emptyCanvas = (state?.graph?.nodes || []).length === 0;
  const [loadGraph, setLoadGraph] = useState(emptyCanvas);

  return <div className="form">
    <p>{t("playgroundIntro")}</p>
    <label className="check-row">
      <input type="checkbox" checked={loadGraph} onChange={e => setLoadGraph(e.target.checked)} />
      {t("playgroundLoadGraph")}
    </label>
    <div className="command-row">
      <button className="primary" onClick={() => request(t("setupPlayground"), async () => {
        const res = await workspace({
          action: "setup_playground",
          load_starter_graph: loadGraph,
          base: state?.revision || null,
        });
        setResult(res);
        if (res.view) onAcceptView(res.view);
      })}>{t("setupPlayground")}</button>
      {result && <button type="button" onClick={close}>{t("close")}</button>}
    </div>
    {result && <div className="delivery-review" role="status">
      <dl className="facts">
        <dt>CSV</dt><dd><code>{result.csv_path}</code></dd>
        <dt>PyTorch Import</dt><dd><code>{result.import_module}:{result.import_callable}</code></dd>
        <dt>RAG</dt><dd><code>{(result.knowledge_sync?.snapshot_id || "ready").slice(-16)}</code></dd>
      </dl>
      {result.created_files?.length > 0 && <ul className="compact-list">
        {result.created_files.map(f => <li key={f}><code>{f}</code></li>)}
      </ul>}
    </div>}
  </div>;
}
