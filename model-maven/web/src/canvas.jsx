import React, { useEffect, useRef, useState } from "react";
import {
  Background, Controls, Handle, Position, ReactFlow, applyNodeChanges,
} from "@xyflow/react";
import "@xyflow/react/dist/style.css";

export const edgeKey = ({ from, to }) =>
  JSON.stringify([from.node, from.port, to.node, to.port]);
export const operatorDragType = "application/x-model-maven-operator";

function restore(key, initial) {
  try { return JSON.parse(localStorage.getItem(key)) ?? initial; }
  catch { return initial; }
}

function remember(key, value) {
  try { localStorage.setItem(key, JSON.stringify(value)); }
  catch { /* The layout remains usable without persistence. */ }
}

export function flowLayout(graph) {
  const depth = new Map();
  const next = new Map();
  const incoming = new Map(graph.nodes.map(({ id }) => [id, 0]));
  for (const edge of graph.edges) {
    const source = edge.from.node;
    const target = edge.to.node;
    if (!next.has(source)) next.set(source, []);
    next.get(source).push(target);
    incoming.set(target, (incoming.get(target) || 0) + 1);
  }
  const queue = graph.nodes.filter(node => !incoming.get(node.id)).map(node => node.id);
  for (let i = 0; i < queue.length; i++) {
    const id = queue[i];
    for (const target of next.get(id) || []) {
      depth.set(target, Math.max(depth.get(target) || 0, (depth.get(id) || 0) + 1));
      const remaining = incoming.get(target) - 1;
      incoming.set(target, remaining);
      if (!remaining) queue.push(target);
    }
  }
  const rows = new Map();
  const definitions = new Map(graph.definitions.map(item => [item.id, item]));
  const nodes = graph.nodes.map(node => {
    const column = depth.get(node.id) || 0;
    const row = rows.get(column) || 0;
    rows.set(column, row + 1);
    return {
      id: node.id, type: "operator", ariaLabel: node.label || node.id,
      initialWidth: 180, initialHeight: 56 + 17 * Math.max(node.inputs.length, node.outputs.length),
      position: { x: column * 244 + 28, y: row * 142 + 40 },
      data: { node, definition: definitions.get(node.definition) },
    };
  });
  return {
    nodes,
    edges: graph.edges.map(edge => ({
      id: edgeKey(edge), source: edge.from.node, sourceHandle: edge.from.port,
      target: edge.to.node, targetHandle: edge.to.port, data: { edge },
    })),
  };
}

function Operator({ data, selected }) {
  const { node, definition, openMenu, openDetails, t } = data;
  const portButton = (direction, port) => <button type="button" className="port-label nodrag nopan"
    aria-label={t(direction === "in" ? "inputs" : "outputs") + " · " + port}
    onClick={event => { event.stopPropagation(); openDetails(event, { node: node.id, port, direction }); }}
    onKeyDown={event => {
      if (event.key === "ContextMenu" || (event.shiftKey && event.key === "F10")) openMenu(event, { node: node.id, port, direction });
    }}
    onContextMenu={event => openMenu(event, { node: node.id, port, direction })}>{port}</button>;
  return <article className={"tensor-node " + node.kind + (selected ? " is-selected" : "")}>
    <header>
      <span className="kind-dot" aria-hidden="true" />
      <strong>{node.label || node.id}</strong>
      {selected && <button type="button" className="node-more nodrag nopan" aria-haspopup="menu" aria-label={t("moreActions")}
        onClick={event => { event.stopPropagation(); openMenu(event, { node: node.id }); }}>···</button>}
    </header>
    <div className="node-kind">{definition?.factory || node.kind.replaceAll("_", " ")}</div>
    <div className="port-columns">
      <div>{node.inputs.map(port => <div className="port port-in" key={port}>
        <Handle type="target" position={Position.Left} id={port} />
        {portButton("in", port)}
      </div>)}</div>
      <div>{node.outputs.map(port => <div className="port port-out" key={port}>
        <Handle type="source" position={Position.Right} id={port} />
        {portButton("out", port)}
      </div>)}</div>
    </div>
  </article>;
}

const nodeTypes = { operator: Operator };

export function Canvas({ graph, projectId, selected, selectedNodes, selection, reveal, edit, reorder, orderMode, selectionMode, theme,
  openMenu, openDetails, insertOperator, collapsed, failure, panelLayout, active, t }) {
  const layout = React.useMemo(() => flowLayout(graph), [graph]);
  const key = "maven.canvas." + projectId;
  const viewportKey = "maven.viewport." + projectId;
  const viewport = React.useMemo(() => restore(viewportKey, null), [viewportKey]);
  const [flow, setFlow] = useState(null);
  const revealed = useRef(null);
  const lastPanel = useRef(panelLayout);
  const positions = useRef({});
  const dragOrigin = useRef(null);
  const [orderTarget, setOrderTarget] = useState(null);
  const [nodes, setNodes] = useState([]);
  useEffect(() => {
    try { positions.current = JSON.parse(localStorage.getItem(key) || "{}"); }
    catch { positions.current = {}; }
  }, [key]);
  useEffect(() => {
    setNodes(current => {
      const byId = new Map(current.map(node => [node.id, node]));
      const selection = new Set(selectedNodes);
      return layout.nodes.map(node => {
        const previous = byId.get(node.id);
        return {
          ...previous, ...node, selected: selection.has(node.id),
          data: { ...node.data, openMenu, openDetails, t },
          position: previous?.dragging ? previous.position : positions.current[node.id] || node.position,
        };
      });
    });
  }, [layout, selectedNodes, openMenu, openDetails, t]);
  useEffect(() => {
    if (!flow || !reveal?.node || reveal === revealed.current || !layout.nodes.some(node => node.id === reveal.node)) return;
    revealed.current = reveal;
    flow.fitView({ nodes: [{ id: reveal.node }], maxZoom: 1.25, padding: .35 });
  }, [flow, reveal, layout]);
  useEffect(() => {
    if (!active || !flow || lastPanel.current === panelLayout) return;
    lastPanel.current = panelLayout;
    const frame = requestAnimationFrame(() => {
      if (selected || graph.nodes.length <= 16) {
        flow.fitView({ ...(selected ? { nodes: [{ id: selected }] } : {}), padding: .22, maxZoom: 1 });
      }
    });
    return () => cancelAnimationFrame(frame);
  }, [active, flow, panelLayout, selected, graph.nodes.length]);
  function persist(node) {
    positions.current = { ...positions.current, [node.id]: node.position };
    try { localStorage.setItem(key, JSON.stringify(positions.current)); }
    catch { /* Local positioning remains usable within the session. */ }
  }
  function orderAnchor(node) {
    return nodes.find(item => item.id !== node.id && item.data.node.kind === "call" &&
      Math.abs(item.position.x - node.position.x) < 105 && Math.abs(item.position.y - node.position.y) < 86);
  }
  const hidden = React.useMemo(() => {
    const ids = new Set();
    for (const group of graph.groups || []) {
      if (collapsed.includes(group.id)) group.nodes.slice(1).forEach(id => ids.add(id));
    }
    for (const definition of graph.definitions) {
      if (collapsed.includes("definition:" + definition.id)) {
        graph.nodes.filter(node => node.definition === definition.id).slice(1).forEach(node => ids.add(node.id));
      }
    }
    if (selected) ids.delete(selected);
    if (failure) ids.delete(failure);
    return ids;
  }, [graph, selected, failure, collapsed]);
  const related = React.useMemo(() => {
    const ids = new Set([selected, failure]);
    for (const { source, target } of layout.edges) {
      if (source === selected || target === failure) ids.add(target);
      if (target === selected || target === failure) ids.add(source);
    }
    return ids;
  }, [layout, selected, failure]);
  const displayedNodes = React.useMemo(() => nodes.map(node => {
    const className = node.id === orderTarget ? "order-target" : node.id === failure ? "failure-node" :
      node.id !== selected && related.has(node.id) ? "related-node" : undefined;
    return hidden.has(node.id) || className ? { ...node, hidden: hidden.has(node.id), className } : node;
  }), [nodes, orderTarget, selected, failure, related, hidden]);
  const drawnEdges = React.useMemo(() => layout.edges.map(edge => {
    if (hidden.has(edge.source) || hidden.has(edge.target)) return { ...edge, hidden: true };
    if (edge.target === failure) return { ...edge, className: "failure-wire" };
    if (selected === edge.target || selected === edge.source) return { ...edge, className: "related-wire" };
    return edge;
  }), [layout, failure, selected, hidden]);

  function selectedEdge(target) {
    const group = target?.closest(".react-flow__edge");
    return group ? layout.edges.find(edge => "rf__edge-" + edge.id === group.dataset.testid)?.data.edge : null;
  }
  function edgeAt(event) {
    const direct = selectedEdge(event.target) || document.elementsFromPoint(event.clientX, event.clientY)
      .map(selectedEdge).find(Boolean);
    if (direct) return direct;
    const nearest = [...event.currentTarget.querySelectorAll(".react-flow__edge-interaction")].find(path => {
      const rect = path.getBoundingClientRect();
      const radius = 8;
      if (event.clientX < rect.left - radius || event.clientX > rect.right + radius ||
          event.clientY < rect.top - radius || event.clientY > rect.bottom + radius) return false;
      const matrix = path.getScreenCTM();
      if (!matrix) return false;
      const point = new DOMPoint(event.clientX, event.clientY).matrixTransform(matrix.inverse());
      return path.isPointInStroke(point);
    });
    return nearest ? selectedEdge(nearest) : null;
  }
  function keyboardAction(event) {
    if (event.target.closest("button,input,select,textarea,[contenteditable=true]")) return;
    const node = event.target.closest(".react-flow__node")?.dataset.id;
    const edge = selectedEdge(event.target);
    const target = node ? (selectedNodes.length > 1 && selectedNodes.includes(node) ? { nodes: selectedNodes } : { node })
      : edge ? { edge } : {};
    if (event.key === "ContextMenu" || (event.shiftKey && event.key === "F10")) {
      openMenu(event, target, event.target);
    } else if (event.key === "Enter" && (node || edge)) {
      if (selectionMode && node) { event.preventDefault(); event.stopPropagation(); toggleSelection(node); }
      else openDetails(event, target, event.target);
    }
  }
  function toggleSelection(node) {
    const chosen = selectedNodes.includes(node) ? selectedNodes.filter(id => id !== node) : [...selectedNodes, node];
    selection(chosen.length > 1 ? { nodes: chosen } : chosen.length ? { node: chosen[0] } : {});
  }

  return <ReactFlow nodes={displayedNodes} edges={drawnEdges} nodeTypes={nodeTypes}
    minZoom={.15} maxZoom={2} zoomOnDoubleClick={false} fitView={!viewport} fitViewOptions={{ maxZoom: 1 }} defaultViewport={viewport || undefined}
    onlyRenderVisibleElements={graph.nodes.length >= 80}
    colorMode={theme} deleteKeyCode={null} selectionKeyCode="Shift" multiSelectionKeyCode={["Meta", "Control"]}
    onInit={setFlow} onMoveEnd={(_, next) => remember(viewportKey, next)}
    onKeyDownCapture={keyboardAction}
    onNodesChange={changes => {
      if (selectionMode) changes = changes.filter(change => change.type !== "select");
      setNodes(current => applyNodeChanges(changes, current));
      const selectChanges = changes.filter(change => change.type === "select");
      if (!selectChanges.length) return;
      const chosen = new Set(selectedNodes);
      for (const change of selectChanges) {
        if (change.selected) chosen.add(change.id);
        else chosen.delete(change.id);
      }
      if (chosen.size > 1) selection({ nodes: [...chosen] });
      else if (chosen.size === 1 && !chosen.has(selected)) selection({ node: [...chosen][0] });
    }}
    onNodeClick={(event, node) => {
      if (selectionMode) toggleSelection(node.id);
      else if (!event.ctrlKey && !event.metaKey) selection({ node: node.id });
    }}
    onNodeDoubleClick={(event, node) => openDetails(event, { node: node.id })}
    onNodeContextMenu={(event, node) => openMenu(event, selectedNodes.length > 1 && selectedNodes.includes(node.id) ? { nodes: selectedNodes } : { node: node.id })}
    onSelectionContextMenu={(event, chosen) => openMenu(event, { nodes: chosen.map(node => node.id) })}
    onNodeDragStart={(_, node) => { dragOrigin.current = node.position; }}
    onNodeDrag={(event, node) => {
      if (event.shiftKey || orderMode) setOrderTarget(orderAnchor(node)?.id || null);
    }}
    onNodeDragStop={(event, node) => {
      setOrderTarget(null);
      if (!event.shiftKey && !orderMode) { persist(node); return; }
      const target = orderAnchor(node);
      const initial = dragOrigin.current;
      if (initial) setNodes(current => current.map(item => item.id === node.id ? { ...item, position: initial } : item));
      if (target) reorder(node.id, target.id);
    }}
    onSelectionDragStop={(_, group) => {
      positions.current = { ...positions.current, ...Object.fromEntries(group.map(node => [node.id, node.position])) };
      remember(key, positions.current);
    }}
    onEdgeClick={(_, edge) => selection({ edge: edge.data.edge })}
    onEdgeDoubleClick={(event, edge) => openDetails(event, { edge: edge.data.edge })}
    onEdgeContextMenu={(event, edge) => openMenu(event, { edge: edge.data.edge })}
    onPaneClick={() => selection({})}
    onPaneContextMenu={event => openMenu(event, {})}
    onDragOver={event => {
      if (event.dataTransfer.types.includes(operatorDragType)) {
        event.preventDefault();
        event.dataTransfer.dropEffect = "copy";
      }
    }}
    onDrop={event => {
      const operator = event.dataTransfer.getData(operatorDragType);
      if (!operator) return;
      event.preventDefault();
      insertOperator(operator, edgeAt(event));
    }}
    onConnect={({ source, sourceHandle, target, targetHandle }) => edit([{
      action: "connect", from: { node: source, port: sourceHandle },
      to: { node: target, port: targetHandle },
    }])}
    ariaLabelConfig={{
      "node.a11yDescription.default": t("nodeKeyboard"),
      "controls.fitView.ariaLabel": t("fit"),
    }}>
    <Background color="var(--grid-dot)" gap={22} />
    <Controls showInteractive={false} />
  </ReactFlow>;
}

export function Orbit({ graph, projectId, selected, select, close, theme, t }) {
  const canvas = useRef(null);
  const card = useRef(null);
  const projected = useRef([]);
  const drag = useRef(null);
  const [view, setView] = useState({ yaw: .7, pitch: .45, zoom: 1 });
  const key = "maven.orbit." + projectId;
  const saved = React.useMemo(() => restore(key, {}), [key]);
  const [position, setPosition] = useState(saved.position ?? { x: 0, y: 0 });
  const [expanded, setExpanded] = useState(saved.expanded ?? false);
  const layout = React.useMemo(() => flowLayout(graph), [graph]);
  useEffect(() => {
    const element = canvas.current;
    if (!element) return;
    const render = () => {
      const g = element.getContext("2d");
      if (!g) return;
      const width = element.clientWidth, height = element.clientHeight;
      const ratio = window.devicePixelRatio || 1;
      element.width = width * ratio;
      element.height = height * ratio;
      g.scale(ratio, ratio);
      g.clearRect(0, 0, width, height);
      const maxX = Math.max(100, ...layout.nodes.map(node => node.position.x));
      const maxY = Math.max(100, ...layout.nodes.map(node => node.position.y));
      const point = (x, y, z) => {
        const xx = x * Math.cos(view.yaw) + z * Math.sin(view.yaw);
        const zz = -x * Math.sin(view.yaw) + z * Math.cos(view.yaw);
        const yy = y * Math.cos(view.pitch) - zz * Math.sin(view.pitch);
        const scale = view.zoom * .8 / (1.5 + zz * .28);
        return [width / 2 + width * xx * scale, height / 2 + height * yy * scale, zz];
      };
      const nodes = layout.nodes.map(node => {
        const x = node.position.x / maxX - .54, y = node.position.y / maxY - .54;
        return { id: node.id, at: point(x, y, (x - y) * .4) };
      }).sort((a, b) => b.at[2] - a.at[2]);
      const byId = new Map(nodes.map(node => [node.id, node.at]));
      const colors = getComputedStyle(element);
      const connected = new Set([selected]);
      for (const edge of layout.edges) {
        const from = byId.get(edge.source), to = byId.get(edge.target);
        if (!from || !to) continue;
        const highlighted = selected === edge.source || selected === edge.target;
        if (highlighted) { connected.add(edge.source); connected.add(edge.target); }
        g.strokeStyle = colors.getPropertyValue(highlighted ? "--accent" : "--graph-wire").trim();
        g.lineWidth = highlighted ? 1.75 : 1;
        g.beginPath(); g.moveTo(from[0], from[1]); g.lineTo(to[0], to[1]); g.stroke();
      }
      projected.current = nodes;
      for (const { id, at: [x, y] } of nodes) {
        g.fillStyle = colors.getPropertyValue(id === selected ? "--accent" : "--graph-wire").trim();
        g.fillRect(x - 4, y - 4, 8, 8);
      }
      g.fillStyle = colors.color;
      g.font = "11px system-ui, sans-serif";
      const boxes = [];
      const labels = nodes.filter(({ id }) => connected.has(id) || (nodes.length <= 12 && view.zoom >= 1))
        .sort((a, b) => Number(b.id === selected) - Number(a.id === selected) ||
          Number(connected.has(b.id)) - Number(connected.has(a.id)));
      for (const { id, at: [x, y] } of labels) {
        const w = Math.min(g.measureText(id).width, width - 8);
        const left = Math.max(4, Math.min(x + 8, width - w - 4));
        const top = [y - 14, y + 8, y - 29].find(top => top >= 4 && top + 12 <= height - 4 &&
          boxes.every(box => left >= box.right + 4 || left + w + 4 <= box.left || top >= box.bottom + 3 || top + 15 <= box.top));
        if (top === undefined) continue;
        boxes.push({ left, top, right: left + w, bottom: top + 12 });
        g.fillText(id, left, top + 10, w);
      }
    };
    render();
    const resize = new ResizeObserver(render);
    resize.observe(element);
    return () => resize.disconnect();
  }, [layout, selected, view, theme]);
  function bounded(offset) {
    const node = card.current;
    const area = node?.parentElement;
    if (!area) return offset;
    return {
      x: Math.round(Math.min(Math.max(offset.x, 6 - node.offsetLeft), Math.max(6 - node.offsetLeft, area.clientWidth - node.offsetLeft - node.offsetWidth - 6))),
      y: Math.round(Math.min(Math.max(offset.y, 6 - node.offsetTop), Math.max(6 - node.offsetTop, area.clientHeight - node.offsetTop - node.offsetHeight - 6))),
    };
  }
  useEffect(() => {
    const observer = new ResizeObserver(() => setPosition(previous => {
      const next = bounded(previous);
      return next.x === previous.x && next.y === previous.y ? previous : next;
    }));
    observer.observe(card.current);
    observer.observe(card.current.parentElement);
    return () => observer.disconnect();
  }, []);
  useEffect(() => { remember(key, { position, expanded }); }, [key, position, expanded]);
  const move = event => {
    if (!drag.current) return;
    const start = drag.current;
    const dx = event.clientX - start.x, dy = event.clientY - start.y;
    if (start.moving) {
      setPosition(bounded({ x: start.position.x + dx, y: start.position.y + dy }));
    } else {
      setView({ ...start.view, yaw: start.view.yaw + dx / 100, pitch: start.view.pitch + dy / 100 });
    }
  };
  const down = (event, moving) => {
    drag.current = { moving, x: event.clientX, y: event.clientY, view, position };
    event.currentTarget.setPointerCapture(event.pointerId);
  };
  const up = event => {
    const start = drag.current;
    drag.current = null;
    if (!start || start.moving || Math.hypot(event.clientX - start.x, event.clientY - start.y) > 4) return;
    const rect = canvas.current.getBoundingClientRect();
    for (const node of [...projected.current].reverse()) {
      if (Math.hypot(event.clientX - rect.left - node.at[0], event.clientY - rect.top - node.at[1]) < 10) {
        select({ node: node.id });
        break;
      }
    }
  };

  return <aside ref={card} className="orbit-card" data-expanded={expanded} style={{ translate: position.x + "px " + position.y + "px" }}>
    <header>
      <button className="orbit-move" type="button" onPointerDown={e => down(e, true)}
        onPointerMove={move} onPointerUp={up} onPointerCancel={() => drag.current = null}
        onKeyDown={event => {
          const offsets = { ArrowLeft: [-16, 0], ArrowRight: [16, 0], ArrowUp: [0, -16], ArrowDown: [0, 16] };
          const offset = offsets[event.key];
          if (!offset) return;
          event.preventDefault();
          setPosition(current => bounded({ x: current.x + offset[0], y: current.y + offset[1] }));
        }}>{t("orbit")}</button>
      <button onClick={() => setExpanded(!expanded)} aria-pressed={expanded} aria-label={t("resizePreview")}>◫</button>
      <button onClick={() => setView({ ...view, zoom: Math.min(3, view.zoom * 1.2) })} aria-label={t("zoomIn")}>+</button>
      <button onClick={() => setView({ ...view, zoom: Math.max(.35, view.zoom / 1.2) })} aria-label={t("zoomOut")}>−</button>
      <button onClick={close} aria-label={t("closePreview")}>×</button>
    </header>
    <canvas ref={canvas} aria-label={t("orbit")} onPointerDown={e => down(e, false)}
      onPointerMove={move} onPointerUp={up} onPointerCancel={() => drag.current = null} />
  </aside>;
}
