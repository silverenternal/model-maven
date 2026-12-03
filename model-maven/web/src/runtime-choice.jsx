import React, { useState } from "react";

export function factoryParameters(item, excluded = []) {
  return (item?.signature?.parameters || []).filter(parameter =>
    ["POSITIONAL_OR_KEYWORD", "KEYWORD_ONLY"].includes(parameter.kind) && !excluded.includes(parameter.name));
}

export function TypedParameters({ items, initial = {}, prefix = "option:", t }) {
  return items.map(parameter => {
    const { name, default_available: hasDefault, default: fallback, type_hint: type } = parameter;
    const value = initial[name];
    const attributes = { name: prefix + name, defaultValue: value === undefined ? "" :
      typeof value === "string" && type === "text" ? value : JSON.stringify(value),
      required: parameter.required && !hasDefault };
    const hint = hasDefault ? (t("defaultValue") + " " + JSON.stringify(fallback)) : type;
    return <label key={name}>{name}
      {type === "bool" || type === "boolean" ? <select {...attributes}>
        <option value="">{hint || t("choose")}</option><option value="true">true</option><option value="false">false</option>
      </select> : <input {...attributes} type={["int", "integer", "float", "number"].includes(type) ? "number" : "text"}
        step={["int", "integer"].includes(type) ? "1" : "any"} placeholder={hint || ""} />}
    </label>;
  });
}

export function readFactoryParameters(form, items, extra, prefix = "option:") {
  const params = { ...extra };
  for (const parameter of items) {
    const raw = form.get(prefix + parameter.name)?.trim();
    if (raw) params[parameter.name] = parameter.type_hint === "text" ? raw : JSON.parse(raw);
    else delete params[parameter.name];
  }
  return params;
}

export function FactoryChoice({ caption, items, selected, choose, discover, field, t }) {
  const [query, setQuery] = useState("");
  const [custom, setCustom] = useState(false);
  const known = items.find(item => item.reference === selected);
  const results = items.filter(item => (item.reference + " " + item.name).toLowerCase().includes(query.trim().toLowerCase()));
  const choices = known && !results.includes(known) ? [known, ...results] : results;
  return <div className="factory-choice">
    <input type="hidden" name={field} value={selected} />
    {items.length > 8 && <label>{t("findFactory")}<input type="search" value={query} onChange={event => setQuery(event.target.value)} /></label>}
    <label>{caption}<select name={field + "Choice"} aria-label={caption} value={known ? selected : ""} onChange={event => { setCustom(false); choose(event.target.value); }}>
      <option value="">{t("choose")}</option>
      {choices.map(item => <option key={item.reference} value={item.reference}
        disabled={item.compatible === false}>{item.name || item.reference} · {item.source_module || item.reference.split(":")[0]}{item.reason ? " · " + item.reason : ""}</option>)}
    </select></label>
    <div className="command-row">
      {!items.length && <button type="button" onClick={discover}>{t("loadFactories")}</button>}
      <button type="button" aria-expanded={custom} onClick={() => setCustom(!custom)}>{t("customPython")}</button>
    </div>
    {selected && !known && !custom && <code>{selected}</code>}
    {custom && <label>{t("component")}<input name={field + "Custom"} value={selected} onChange={event => choose(event.target.value)}
      placeholder="module:factory" /></label>}
  </div>;
}
