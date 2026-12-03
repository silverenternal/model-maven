import React, { useEffect, useLayoutEffect, useRef, useState } from "react";
import { createPortal } from "react-dom";

function useFloatingPosition(ref, point, avoidTrigger = false) {
  useLayoutEffect(() => {
    const place = () => {
      const element = ref.current;
      if (!element) return;
      const { width, height } = element.getBoundingClientRect();
      const bounds = avoidTrigger && point.trigger?.isConnected && point.trigger.getBoundingClientRect();
      const x = bounds ? bounds.right + width + 18 <= innerWidth
        ? bounds.right + 10 : bounds.left >= width + 18 ? bounds.left - width - 10 : point.x : point.x;
      const y = bounds && x !== point.x ? bounds.top : point.y;
      element.style.setProperty("--left", Math.max(8, Math.min(x, innerWidth - width - 8)) + "px");
      element.style.setProperty("--top", Math.max(8, Math.min(y, innerHeight - height - 8)) + "px");
    };
    const element = ref.current;
    place();
    const resize = new ResizeObserver(place);
    if (element) resize.observe(element);
    window.addEventListener("resize", place);
    return () => { resize.disconnect(); window.removeEventListener("resize", place); };
  }, [ref, point, avoidTrigger]);
}

export function anchor(event, trigger = event.currentTarget) {
  const bounds = trigger?.getBoundingClientRect?.();
  return {
    x: event.clientX || bounds?.left || 20,
    y: event.clientY || bounds?.bottom || 20,
    trigger,
  };
}

export function restoreFocus(trigger) {
  if (trigger?.isConnected) {
    trigger.focus({ preventScroll: true });
  } else {
    document.querySelector(".top-actions button, .empty-actions .primary")?.focus();
  }
}

export function ContextMenu({ point, actions, title, close, compact, t }) {
  const root = useRef(null);
  const [expanded, setExpanded] = useState(false);
  const hidden = compact && !expanded && actions.length > 2;
  const visible = hidden ? actions.slice(0, 2) : actions;
  useLayoutEffect(() => {
    if (expanded) root.current?.querySelectorAll('[role="menuitem"]')[2]?.focus();
  }, [expanded]);
  useFloatingPosition(root, point);
  useEffect(() => {
    root.current?.querySelector('[role="menuitem"]')?.focus();
    const outside = event => {
      if (!root.current?.contains(event.target)) close(false);
    };
    document.addEventListener("pointerdown", outside, true);
    return () => document.removeEventListener("pointerdown", outside, true);
  }, []);
  function navigate(event) {
    const items = [...root.current.querySelectorAll('[role="menuitem"]')];
    const current = items.indexOf(document.activeElement);
    let next;
    if (event.key === "Escape") { event.preventDefault(); close(true); return; }
    if (event.key === "Tab") { close(false); return; }
    if (event.key === "ArrowDown") next = (current + 1) % items.length;
    else if (event.key === "ArrowUp") next = (current <= 0 ? items.length : current) - 1;
    else if (event.key === "Home") next = 0;
    else if (event.key === "End") next = items.length - 1;
    if (next !== undefined) { event.preventDefault(); items[next]?.focus(); }
  }
  return createPortal(<div ref={root} className="context-menu floating" role="menu" aria-label={title} onKeyDown={navigate}>
    <div className="menu-caption" role="presentation">{title}</div>
    {visible.length ? visible.map((action, index) => <React.Fragment key={action.id}>
      {index > 0 && visible[index - 1].group !== action.group && <div role="separator" />}
      <button type="button" role="menuitem" className={action.group === "remove" ? "danger" : compact && index < 2 ? "menu-priority" : undefined}
        tabIndex={-1} aria-disabled={!!action.reason} title={action.reason}
        onClick={() => { if (!action.reason) { close(false); restoreFocus(point.trigger); action.perform(); } }}>
        <span>{action.label}</span>{action.reason && <small>{action.reason}</small>}
      </button>
    </React.Fragment>) : <p role="none">{t("noActions")}</p>}
    {hidden && <button type="button" role="menuitem" tabIndex={-1} onClick={() => setExpanded(true)}>{t("moreActions")} <span aria-hidden="true">›</span></button>}
  </div>, document.body);
}

export function CommandSearch({ entries, t, close }) {
  const [query, setQuery] = useState("");
  const [active, setActive] = useState(0);
  const visible = entries.filter(entry => entry.label.toLocaleLowerCase().includes(query.trim().toLocaleLowerCase()));
  function choose(entry) {
    if (!entry || entry.reason) return;
    close();
    entry.perform();
  }
  return <div className="command-search">
    <input autoFocus value={query} aria-label={t("commandSearch")} placeholder={t("commandSearch")}
      onChange={event => { setQuery(event.target.value); setActive(0); }}
      onKeyDown={event => {
        if (event.key === "ArrowDown" || event.key === "ArrowUp") {
          event.preventDefault();
          const direction = event.key === "ArrowDown" ? 1 : -1;
          setActive(position => Math.max(0, Math.min(position + direction, visible.length - 1)));
        } else if (event.key === "Enter") { event.preventDefault(); choose(visible[active]); }
      }} />
    <div className="command-results">
      {visible.map((entry, index) => <button key={entry.id} className={index === active ? "command-active" : undefined}
        type="button" aria-disabled={!!entry.reason} onClick={() => choose(entry)}>
        {entry.label}{entry.reason && <small>{entry.reason}</small>}
      </button>)}
      {!visible.length && <p>{t("noActions")}</p>}
    </div>
  </div>;
}

function readDraft(key) {
  try { return JSON.parse(localStorage.getItem(key)); }
  catch { return null; }
}

function storeDraft(key, value) {
  try {
    if (value) localStorage.setItem(key, JSON.stringify(value));
    else localStorage.removeItem(key);
  } catch { /* Draft storage can be disabled by the browser. */ }
}

export function clearCardDraft(key) {
  storeDraft(key, null);
}

function draftFields(container) {
  return [...container.querySelectorAll("input[name], select[name], textarea[name]")]
    .filter(field => field.type !== "hidden" && field.type !== "file" && field.type !== "password");
}

const CardFooter = React.createContext(null);

export function CardSubmit({ form, children, ...properties }) {
  const footer = React.useContext(CardFooter);
  const button = <button type="submit" form={form} {...properties}>{children}</button>;
  return footer ? createPortal(button, footer) : button;
}

export function QuickCard({ point, title, pinned, version, draftKey, pin, close, children, t }) {
  const root = useRef(null);
  const restoring = useRef(false);
  const policy = useRef(null);
  policy.current = { pinned, close };
  const titleId = React.useId();
  const [footer, setFooter] = useState(null);
  const [saved, setSaved] = useState(() => readDraft(draftKey));
  useFloatingPosition(root, point, true);
  useEffect(() => {
    const element = root.current;
    (element?.querySelector(".quick-card-body input:not([type=hidden]), .quick-card-body select") || element)
      ?.focus({ preventScroll: true });
    function outside(event) {
      if (!policy.current.pinned && !element?.contains(event.target) &&
          !event.target.closest("dialog, [role=menu]")) policy.current.close(false);
    }
    document.addEventListener("pointerdown", outside, true);
    return () => document.removeEventListener("pointerdown", outside, true);
  }, [point]);
  function remember(event) {
    if (restoring.current || !draftFields(root.current).includes(event.target)) return;
    const values = Object.fromEntries(draftFields(root.current).map(field => [
      field.name, field.type === "checkbox" ? field.checked : field.multiple
        ? Array.from(field.selectedOptions, option => option.value) : field.value,
    ]));
    storeDraft(draftKey, { version, values });
  }
  function restore() {
    restoring.current = true;
    for (const field of draftFields(root.current)) {
      if (!Object.hasOwn(saved.values, field.name)) continue;
      const value = saved.values[field.name];
      if (field.multiple) {
        for (const option of field.options) option.selected = value.includes(option.value);
      } else {
        const property = field.type === "checkbox" ? "checked" : "value";
        Object.getOwnPropertyDescriptor(Object.getPrototypeOf(field), property)?.set?.call(field, value);
      }
      field.dispatchEvent(new Event("input", { bubbles: true }));
      if (field.tagName === "SELECT") field.dispatchEvent(new Event("change", { bubbles: true }));
    }
    restoring.current = false;
    setSaved(null);
  }
  return createPortal(<section ref={root} tabIndex={-1} className="quick-card floating"
    role="dialog" aria-labelledby={titleId} data-pinned={pinned}
    onChangeCapture={remember}
    onKeyDown={event => { if (event.key === "Escape") { event.stopPropagation(); close(true); } }}>
    <header><h2 id={titleId}>{title}</h2>
      <div className="command-row">
        <button aria-pressed={pinned} onClick={pin}>{t("pinDetails")}</button>
        <button className="icon" aria-label={t("close")} onClick={() => close(true)}>×</button>
      </div>
    </header>
    {saved && <div className="draft-notice">
      <p role="status">{t(saved.version === version ? "savedFields" : "staleFields")}</p>
      <div className="command-row"><button onClick={restore}>{t("restoreFields")}</button>
        <button onClick={() => { clearCardDraft(draftKey); setSaved(null); }}>{t("discardFields")}</button></div>
    </div>}
    <CardFooter.Provider value={footer}><div className="quick-card-body">{children}</div></CardFooter.Provider>
    <footer ref={setFooter} className="quick-card-footer" />
  </section>, document.body);
}
