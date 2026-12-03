import React, { useEffect, useState } from "react";
import { workspace } from "./api";

export function EnvironmentPanel({ request, changed, notify, t }) {
  const [current, setCurrent] = useState(null);
  const [result, setResult] = useState(null);
  const [rollout, setRollout] = useState(false);
  const [trainer, setTrainer] = useState("");
  useEffect(() => {
    let active = true;
    workspace({ action: "environment" }).then(value => { if (active) setCurrent(value); }).catch(notify);
    return () => { active = false; };
  }, []);

  function select(python) {
    request(t("selectPython"), async () => {
      const value = await workspace({ action: "select_python", python, base: current.revision });
      setCurrent(value);
      setResult(null);
      changed(value);
    });
  }

  function check(event) {
    event.preventDefault();
    const fields = new FormData(event.currentTarget);
    const library = fields.get("library").trim();
    if (!window.confirm(t("trust"))) return;
    request(t("runtimeCheck"), async () => {
      const steps = Number(fields.get("steps"));
      const seed = Number(fields.get("seed"));
      const callable = fields.get("callable")?.trim();
      const spec = rollout ? {
        environment: fields.get("environment").trim(), seed, steps,
        ...(callable ? { trainer: { factory: callable, evaluation_steps: steps, evaluation_seeds: [Number(fields.get("evaluationSeed"))] } }
          : { policy: { kind: "sample_space" } }),
      } : null;
      setResult(await workspace({ action: "runtime_check", library, rollout: spec }));
    });
  }

  return <section className="environment-panel">
    <h3>{t("environment")}</h3>
    {current && <>
      <p>{t("selectedPython")} · <code>{current.selection.python || current.selection.status}</code></p>
      <form className="form" key={current.revision} onSubmit={event => {
        event.preventDefault();
        select(new FormData(event.currentTarget).get("python").trim());
      }}>
        <label>{t("pythonPath")}<input name="python" required defaultValue={current.explicit ? current.selection.python : ""} /></label>
        <div className="command-row"><button>{t("selectPython")}</button>
          {current.explicit && <button type="button" onClick={() => select(null)}>{t("useProjectEnvironment")}</button>}
        </div>
      </form>
      <form className="form" onSubmit={check}>
        <label>{t("chooseModule")}<input name="library" required /></label>
        <label className="check-row"><input type="checkbox" checked={rollout} onChange={event => setRollout(event.target.checked)} />{t("rlRollout")}</label>
        {rollout && <>
          <label>{t("rolloutEnvironment")}<input name="environment" required /></label>
          <label>{t("rolloutTrainer")}<input name="callable" value={trainer} onChange={event => setTrainer(event.target.value)} placeholder="policy:trainer" /></label>
          <div className="field-row"><label>{t("experimentSeed")}<input name="seed" type="number" min="0" max="4294967295" required /></label>
            <label>{t("steps")}<input name="steps" type="number" min="1" max="128" required /></label></div>
          {trainer.trim() && <label>{t("evaluationSeed")}<input name="evaluationSeed" type="number" min="0" max="4294967295" required /></label>}
        </>}
        <button>{t("runtimeCheck")}</button>
      </form>
    </>}
    {result && <div className="result" role="status">
      {(result.probes || []).map(probe => <p key={probe.import_name || probe.id}>
        {probe.import_name || probe.id} · {probe.runtime_check?.status || probe.import_status || probe.status}
      </p>)}
      <details><summary>{t("details")}</summary><pre className="technical-result">{JSON.stringify(result.probes || [], null, 2)}</pre></details>
    </div>}
  </section>;
}
