import React, { useState } from "react";
import { workspace } from "./api";

const graphInputs = graph => graph.nodes.filter(node => node.kind === "input").flatMap(node =>
  node.outputs.length === 1 ? [node.id] : node.outputs.map(port => node.id + "." + port));

export function DataSources({ graph, request, edit, bindingPreview, t }) {
  const [kind, setKind] = useState(bindingPreview ? "csv" : "custom");
  const [csv, setCsv] = useState(null);
  const [image, setImage] = useState(null);
  const [preview, setPreview] = useState(null);
  const inputs = graphInputs(graph);

  function bind(data) {
    return edit([{ action: "update_graph", changes: { data } }]);
  }

  async function bindCsv(fields) {
    const mapping = Object.fromEntries(inputs.map(name => [name, fields.getAll("input:" + name)]));
    const target = fields.get("targetName").trim();
    const column = fields.get("targetColumn");
    const targets = target && column ? { [target]: { columns: [column], dtype: fields.get("targetType"), shape: [] } } : null;
    const params = { path: csv.file, inputs: mapping, batch_size: Number(fields.get("batchSize")) };
    if (targets) params.targets = targets;
    if (fields.get("split")) {
      params.split = fields.get("split");
      params.split_weights = { train: Number(fields.get("train")), val: Number(fields.get("val")), test: Number(fields.get("test")) };
      params.split_seed = Number(fields.get("seed"));
    }
    const adapter = await workspace({ action: "csv_template", confirmation: null });
    const plan = adapter.plan_revision;
    if (!adapter.existing) {
      if (!plan) throw new Error(t("adapterUnavailable"));
      if (!window.confirm(t("createCsvAdapter"))) return;
      await workspace({ action: "csv_template", confirmation: plan });
    }
    return { factory: adapter.factory || "model_csv:batch", binding: "envelope", params };
  }

  return <section className="data-sources">
    <label className="form">{t("dataSource")}<select value={kind} onChange={event => setKind(event.target.value)}>
      {!bindingPreview && <option value="custom">{t("customFactory")}</option>}
      <option value="csv">CSV</option>
      <option value="images">{t("classFolders")}</option>
    </select></label>
    {kind === "csv" && <>
      <form className="form" onSubmit={event => {
        event.preventDefault();
        const fields = new FormData(event.currentTarget);
        request(t("inspectColumns"), async () => setCsv(await workspace({ action: "csv_columns", file: fields.get("file").trim() })));
      }}>
        <label>{t("dataPath")}<input name="file" required placeholder="data/train.csv" /></label>
        <button>{t("inspectColumns")}</button>
      </form>
      {csv && <form className="form" key={csv.file} onSubmit={event => {
        event.preventDefault();
        const fields = new FormData(event.currentTarget);
        request(t("editBinding"), async () => setPreview(await bindCsv(fields)));
      }}>
        {inputs.map(name => <label key={name}>{name}
          <select name={"input:" + name} multiple size={Math.min(csv.columns.length, 5)} required>
            {csv.columns.map(column => <option key={column}>{column}</option>)}
          </select>
        </label>)}
        <label>{t("labelTarget")}<input name="targetName" /></label>
        <div className="field-row">
          <label>{t("column")}<select name="targetColumn"><option value="">{t("choose")}</option>
            {csv.columns.map(column => <option key={column}>{column}</option>)}
          </select></label>
          <label>{t("dtype")}<select name="targetType"><option>int64</option><option>float32</option></select></label>
        </div>
        <div className="field-row"><label>{t("batchSize")}<input name="batchSize" type="number" min="1" max="256" required /></label>
          <label>{t("split")}<select name="split"><option value="">{t("allRows")}</option><option>train</option><option>val</option><option>test</option></select></label></div>
        <details><summary>{t("splitWeights")}</summary><div className="field-row">
          {["train", "val", "test", "seed"].map(key => <label key={key}>{key}<input type="number" min="0" name={key} /></label>)}
        </div></details>
        <button disabled={!inputs.length}>{t("reviewBinding")}</button>
      </form>}
    </>}
    {kind === "images" && <>
      <form className="form" onSubmit={event => {
        event.preventDefault();
        const folder = new FormData(event.currentTarget).get("folder").trim();
        request(t("indexImages"), async () => setImage({
          folder, result: await workspace({ action: "image_index", directory: folder }),
        }));
      }}>
        <label>{t("dataPath")}<input name="folder" placeholder="data/images" required /></label>
        <button>{t("indexImages")}</button>
      </form>
      {image && <form className="form" onSubmit={event => {
        event.preventDefault();
        const fields = new FormData(event.currentTarget);
        const params = { root: image.folder, input_name: fields.get("input"), target_name: fields.get("target").trim(),
          batch_size: Number(fields.get("count")), split: fields.get("split") };
        setPreview({ factory: "model_maven_worker.data.presets:graph_image_batch", binding: "envelope", params });
      }}>
        <p>{image.folder} · {t("imageIndexed")}</p>
        <label>{t("from")}<select name="input" required>{inputs.map(name => <option key={name}>{name}</option>)}</select></label>
        <label>{t("labelTarget")}<input name="target" required /></label>
        <div className="field-row">
          <label>{t("batchSize")}<input name="count" type="number" min="1" max="256" required /></label>
          <label>{t("split")}<select name="split"><option>train</option><option>validation</option><option>test</option></select></label>
        </div>
        <button disabled={!inputs.length}>{t("reviewBinding")}</button>
      </form>}
    </>}
    {preview && <div className="delivery-review">
      <code>{preview.factory}</code>
      <p>{preview.params.path || preview.params.root}</p>
      <button className="primary" onClick={() => { bindingPreview ? bindingPreview(preview) : bind(preview); setPreview(null); }}>
        {t(bindingPreview ? "readFields" : "editBinding")}</button>
    </div>}
  </section>;
}
