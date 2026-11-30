import React, { useCallback, useEffect, useMemo, useState } from 'react';
import {
  ReactFlow,
  Background,
  Controls,
  MiniMap,
  Handle,
  Position,
  MarkerType,
  useNodesState,
  useEdgesState,
  type Node,
  type Edge,
  type Connection,
  type NodeProps,
} from '@xyflow/react';
import '@xyflow/react/dist/style.css';
import dagre from '@dagrejs/dagre';
import { CheckCircle2, AlertTriangle, Code2, Plus, Save, Sparkles, ArrowRightLeft } from 'lucide-react';
import { COPY, type Lang } from '../i18n';
import { commitGraphDraft, planGraphDraft, type CliReport } from '../api';

export interface GraphSpec {
  version: number;
  definitions: Array<{
    id: string;
    factory: string;
    params?: Record<string, any>;
  }>;
  nodes: Array<{
    id: string;
    kind: string;
    definition?: string;
    label?: string;
    inputs: string[];
    outputs: string[];
  }>;
  edges: Array<{
    from: { node: string; port: string };
    to: { node: string; port: string };
    shape_hint?: string;
    mismatch?: boolean;
  }>;
}

const RESIDUAL_TEMPLATE: GraphSpec = {
  version: 1,
  definitions: [
    { id: 'stem_proj', factory: 'torch.nn:Linear', params: { in_features: 32, out_features: 64 } },
    { id: 'branch_act', factory: 'torch.nn:GELU', params: {} },
    { id: 'branch_proj', factory: 'torch.nn:Linear', params: { in_features: 64, out_features: 64 } },
    { id: 'norm', factory: 'torch.nn:LayerNorm', params: { normalized_shape: 64 } },
    { id: 'head', factory: 'torch.nn:Linear', params: { in_features: 64, out_features: 10 } },
  ],
  nodes: [
    { id: 'features', kind: 'input', inputs: [], outputs: ['out'] },
    { id: 'stem', kind: 'call', definition: 'stem_proj', inputs: ['x'], outputs: ['y'] },
    { id: 'act', kind: 'call', definition: 'branch_act', inputs: ['x'], outputs: ['y'] },
    { id: 'block_fc', kind: 'call', definition: 'branch_proj', inputs: ['x'], outputs: ['y'] },
    { id: 'res_sum', kind: 'add', inputs: ['skip', 'residual'], outputs: ['out'] },
    { id: 'post_norm', kind: 'call', definition: 'norm', inputs: ['x'], outputs: ['y'] },
    { id: 'classifier', kind: 'call', definition: 'head', inputs: ['x'], outputs: ['y'] },
    { id: 'logits', kind: 'output', inputs: ['in'], outputs: [] },
  ],
  edges: [
    { from: { node: 'features', port: 'out' }, to: { node: 'stem', port: 'x' } },
    { from: { node: 'stem', port: 'y' }, to: { node: 'act', port: 'x' } },
    { from: { node: 'act', port: 'y' }, to: { node: 'block_fc', port: 'x' } },
    { from: { node: 'stem', port: 'y' }, to: { node: 'res_sum', port: 'skip' } },
    { from: { node: 'block_fc', port: 'y' }, to: { node: 'res_sum', port: 'residual' } },
    { from: { node: 'res_sum', port: 'out' }, to: { node: 'post_norm', port: 'x' } },
    { from: { node: 'post_norm', port: 'y' }, to: { node: 'classifier', port: 'x' } },
    { from: { node: 'classifier', port: 'y' }, to: { node: 'logits', port: 'in' } },
  ],
};

const MISMATCH_DEMO_GRAPH: GraphSpec = {
  version: 1,
  definitions: [
    { id: 'video_enc', factory: 'torch.nn:Linear', params: { in_features: 64, out_features: 48 } },
    { id: 'text_enc', factory: 'torch.nn:Linear', params: { in_features: 32, out_features: 32 } },
    { id: 'video_proj', factory: 'torch.nn:Linear', params: { in_features: 32, out_features: 32 } },
    { id: 'head_fc', factory: 'torch.nn:Linear', params: { in_features: 32, out_features: 4 } },
  ],
  nodes: [
    { id: 'video_in', kind: 'input', inputs: [], outputs: ['out'] },
    { id: 'text_in', kind: 'input', inputs: [], outputs: ['out'] },
    { id: 'encoder_video', kind: 'call', definition: 'video_enc', inputs: ['x'], outputs: ['y'] },
    { id: 'encoder_text', kind: 'call', definition: 'text_enc', inputs: ['x'], outputs: ['y'] },
    { id: 'fusion_video_projection', kind: 'call', definition: 'video_proj', inputs: ['x'], outputs: ['y'] },
    { id: 'fusion_add', kind: 'add', inputs: ['video', 'text'], outputs: ['out'] },
    { id: 'head', kind: 'call', definition: 'head_fc', inputs: ['x'], outputs: ['y'] },
    { id: 'logits', kind: 'output', inputs: ['in'], outputs: [] },
  ],
  edges: [
    { from: { node: 'video_in', port: 'out' }, to: { node: 'encoder_video', port: 'x' }, shape_hint: '[2, 64]' },
    { from: { node: 'text_in', port: 'out' }, to: { node: 'encoder_text', port: 'x' }, shape_hint: '[2, 32]' },
    {
      from: { node: 'encoder_video', port: 'y' },
      to: { node: 'fusion_video_projection', port: 'x' },
      shape_hint: '× [2, 48] ≠ [*, 32]',
      mismatch: true,
    },
    { from: { node: 'fusion_video_projection', port: 'y' }, to: { node: 'fusion_add', port: 'video' } },
    { from: { node: 'encoder_text', port: 'y' }, to: { node: 'fusion_add', port: 'text' }, shape_hint: '[2, 32]' },
    { from: { node: 'fusion_add', port: 'out' }, to: { node: 'head', port: 'x' } },
    { from: { node: 'head', port: 'y' }, to: { node: 'logits', port: 'in' } },
  ],
};

function sanitizeGraphForBackend(spec: GraphSpec): Record<string, any> {
  return {
    version: 1,
    definitions: spec.definitions.map((d) => ({
      id: d.id,
      factory: d.factory,
      params: d.params ?? {},
    })),
    nodes: spec.nodes.map((n) => ({
      id: n.id,
      kind: n.kind,
      ...(n.definition ? { definition: n.definition } : {}),
      ...(n.label ? { label: n.label } : {}),
      inputs: n.inputs,
      outputs: n.outputs,
    })),
    edges: spec.edges.map((e) => ({
      from: { node: e.from.node, port: e.from.port },
      to: { node: e.to.node, port: e.to.port },
    })),
  };
}

function OperatorNode({ data, selected }: NodeProps) {
  const isHorizontal = data.direction === 'LR';
  const inputs = (data.inputs as string[]) || [];
  const outputs = (data.outputs as string[]) || [];
  const fault = Boolean(data.fault);
  return (
    <div className={`mm-op-node ${selected ? 'selected' : ''} ${fault ? 'fault' : ''}`}>
      {inputs.map((port, idx) => (
        <Handle
          key={`in-${port}`}
          id={port}
          type="target"
          position={isHorizontal ? Position.Left : Position.Top}
          style={
            isHorizontal
              ? { top: `${((idx + 1) / (inputs.length + 1)) * 100}%`, background: 'var(--mm-accent)' }
              : { left: `${((idx + 1) / (inputs.length + 1)) * 100}%`, background: 'var(--mm-accent)' }
          }
          title={`in: ${port}`}
        />
      ))}
      <div className="mm-op-node-head">
        <span className="mm-op-kind">{String(data.badge)}</span>
        {fault && <span className="mm-pill mm-pill-err">48 ≠ 32</span>}
      </div>
      <div className="mm-op-body">
        <div className="mm-op-id mm-mono">{String(data.label)}</div>
        {data.subtitle ? <div className="mm-op-meta mm-mono">{String(data.subtitle)}</div> : null}
      </div>
      {outputs.map((port, idx) => (
        <Handle
          key={`out-${port}`}
          id={port}
          type="source"
          position={isHorizontal ? Position.Right : Position.Bottom}
          style={
            isHorizontal
              ? { top: `${((idx + 1) / (outputs.length + 1)) * 100}%`, background: 'var(--mm-accent)' }
              : { left: `${((idx + 1) / (outputs.length + 1)) * 100}%`, background: 'var(--mm-accent)' }
          }
          title={`out: ${port}`}
        />
      ))}
    </div>
  );
}

const NODE_TYPES = { operator: OperatorNode };

function buildLayout(spec: GraphSpec, direction: 'LR' | 'TB'): { nodes: Node[]; edges: Edge[] } {
  const g = new dagre.graphlib.Graph();
  g.setDefaultEdgeLabel(() => ({}));
  g.setGraph({ rankdir: direction, nodesep: 42, ranksep: 72 });

  const defMap = new Map(spec.definitions.map((d) => [d.id, d]));
  const faultNodes = new Set(spec.edges.filter((e) => e.mismatch).map((e) => e.to.node));

  spec.nodes.forEach((n) => {
    g.setNode(n.id, { width: 200, height: 74 });
  });
  spec.edges.forEach((e) => {
    g.setEdge(e.from.node, e.to.node);
  });
  dagre.layout(g);

  const nodes: Node[] = spec.nodes.map((n) => {
    const pos = g.node(n.id) || { x: 0, y: 0 };
    const def = n.definition ? defMap.get(n.definition) : undefined;
    const badge = def ? def.factory.split(':').pop() || def.factory : n.kind.toUpperCase();
    const subtitle = def?.params
      ? Object.entries(def.params)
          .map(([k, v]) => `${k}=${JSON.stringify(v)}`)
          .join(', ')
      : `ports: ${n.inputs.length}→${n.outputs.length}`;
    return {
      id: n.id,
      type: 'operator',
      position: { x: pos.x - 100, y: pos.y - 37 },
      data: {
        label: n.id,
        badge,
        subtitle,
        inputs: n.inputs,
        outputs: n.outputs,
        direction,
        fault: faultNodes.has(n.id),
      },
    };
  });

  const edges: Edge[] = spec.edges.map((e, index) => ({
    id: `e-${index}-${e.from.node}:${e.from.port}->${e.to.node}:${e.to.port}`,
    source: e.from.node,
    sourceHandle: e.from.port,
    target: e.to.node,
    targetHandle: e.to.port,
    label: e.shape_hint || `${e.from.port}→${e.to.port}`,
    animated: Boolean(e.mismatch),
    style: {
      stroke: e.mismatch ? 'var(--mm-error)' : 'var(--mm-accent)',
      strokeWidth: e.mismatch ? 2.4 : 1.7,
      strokeDasharray: e.mismatch ? '6 4' : undefined,
    },
    labelStyle: {
      fill: e.mismatch ? 'var(--mm-error)' : 'var(--mm-secondary)',
      fontSize: 11,
      fontWeight: e.mismatch ? 700 : 500,
    },
    markerEnd: {
      type: MarkerType.ArrowClosed,
      color: e.mismatch ? '#ff9e91' : '#7ee0b6',
    },
  }));

  return { nodes, edges };
}

interface Props {
  lang: Lang;
  savedGraph: Record<string, any> | null;
  savedSha256: string | null;
  inspectedModules: any[];
  onGraphCommitted: () => void;
}

export const GraphStudio: React.FC<Props> = ({
  lang,
  savedGraph,
  savedSha256,
  inspectedModules,
  onGraphCommitted,
}) => {
  const t = COPY[lang];
  const initialSpec = useMemo<GraphSpec>(() => {
    if (savedGraph && Array.isArray(savedGraph.nodes) && Array.isArray(savedGraph.edges)) {
      return savedGraph as GraphSpec;
    }
    return RESIDUAL_TEMPLATE;
  }, [savedGraph]);

  const [spec, setSpec] = useState<GraphSpec>(initialSpec);
  const [direction, setDirection] = useState<'LR' | 'TB'>('LR');
  const [selectedNodeId, setSelectedNodeId] = useState<string | null>(null);
  const [outputPy, setOutputPy] = useState('generated_graph_model.py');
  const [newOpType, setNewOpType] = useState('torch.nn:Linear');
  const [planResult, setPlanResult] = useState<{
    plan: CliReport;
    codegen: CliReport | null;
    draft_sha256: string;
    base_sha256: string;
  } | null>(null);
  const [commitMessage, setCommitMessage] = useState<string | null>(null);
  const [busy, setBusy] = useState(false);

  useEffect(() => {
    if (savedGraph && Array.isArray(savedGraph.nodes)) {
      setSpec(savedGraph as GraphSpec);
    }
  }, [savedGraph]);

  const layouted = useMemo(() => buildLayout(spec, direction), [spec, direction]);
  const [nodes, setNodes, onNodesChange] = useNodesState(layouted.nodes);
  const [edges, setEdges, onEdgesChange] = useEdgesState(layouted.edges);

  useEffect(() => {
    setNodes(layouted.nodes);
    setEdges(layouted.edges);
  }, [layouted, setNodes, setEdges]);

  const onConnect = useCallback(
    (connection: Connection) => {
      if (!connection.source || !connection.target) return;
      const fromPort = connection.sourceHandle || 'y';
      const toPort = connection.targetHandle || 'x';
      setSpec((prev) => ({
        ...prev,
        edges: [
          ...prev.edges.filter(
            (e) => !(e.to.node === connection.target && e.to.port === toPort),
          ),
          {
            from: { node: connection.source!, port: fromPort },
            to: { node: connection.target!, port: toPort },
          },
        ],
      }));
      setPlanResult(null);
    },
    [],
  );

  const handleAddOperator = () => {
    const idx = spec.nodes.length + 1;
    const defId = `op_def_${idx}`;
    const nodeId = `layer_${idx}`;
    const defaultParams =
      newOpType === 'torch.nn:Linear'
        ? { in_features: 64, out_features: 64 }
        : newOpType === 'torch.nn:LayerNorm'
          ? { normalized_shape: 64 }
          : newOpType === 'torch.nn:Dropout'
            ? { p: 0.1 }
            : {};
    setSpec((prev) => ({
      ...prev,
      definitions: [...prev.definitions, { id: defId, factory: newOpType, params: defaultParams }],
      nodes: [
        ...prev.nodes,
        { id: nodeId, kind: 'call', definition: defId, inputs: ['x'], outputs: ['y'] },
      ],
    }));
    setSelectedNodeId(nodeId);
    setPlanResult(null);
  };

  const selectedNode = useMemo(
    () => spec.nodes.find((n) => n.id === selectedNodeId) ?? null,
    [spec.nodes, selectedNodeId],
  );
  const selectedDef = useMemo(
    () =>
      selectedNode?.definition
        ? spec.definitions.find((d) => d.id === selectedNode.definition) ?? null
        : null,
    [spec.definitions, selectedNode],
  );

  const updateSelectedParam = (key: string, raw: string) => {
    if (!selectedDef) return;
    let parsed: any = raw;
    if (/^-?\d+$/.test(raw.trim())) parsed = Number.parseInt(raw.trim(), 10);
    else if (/^-?\d+\.\d+$/.test(raw.trim())) parsed = Number.parseFloat(raw.trim());
    else if (raw === 'true' || raw === 'false') parsed = raw === 'true';

    setSpec((prev) => ({
      ...prev,
      definitions: prev.definitions.map((d) =>
        d.id === selectedDef.id ? { ...d, params: { ...(d.params ?? {}), [key]: parsed } } : d,
      ),
    }));
    setPlanResult(null);
  };

  const handlePlan = async () => {
    setBusy(true);
    setCommitMessage(null);
    try {
      const res = await planGraphDraft({
        graph: sanitizeGraphForBackend(spec),
        output_source: outputPy.trim() || undefined,
      });
      setPlanResult(res);
    } catch (err: any) {
      setCommitMessage(`Error: ${err.message}`);
    } finally {
      setBusy(false);
    }
  };

  const handleCommit = async () => {
    if (!planResult) return;
    setBusy(true);
    try {
      const codePlanSha =
        planResult.codegen?.data?.plan_revision ?? planResult.codegen?.data?.plan_sha256;
      const res = await commitGraphDraft({
        graph: sanitizeGraphForBackend(spec),
        if_base: savedSha256 ?? planResult.base_sha256,
        output_source: outputPy.trim() || undefined,
        if_code_plan: typeof codePlanSha === 'string' ? codePlanSha : undefined,
      });
      if (res.save.status === 'success') {
        setCommitMessage(
          lang === 'zh'
            ? `已原子保存 model-graph.json${res.codegen?.status === 'success' ? ` 与 ${outputPy}` : ''}`
            : `Saved model-graph.json${res.codegen?.status === 'success' ? ` and ${outputPy}` : ''}`,
        );
        onGraphCommitted();
      } else {
        setCommitMessage(
          res.save.diagnostics?.[0]?.message || 'Graph save rejected by conditional revision guard',
        );
      }
    } catch (err: any) {
      setCommitMessage(`Error: ${err.message}`);
    } finally {
      setBusy(false);
    }
  };

  const importInspectedModules = () => {
    if (!inspectedModules.length) return;
    const defs: GraphSpec['definitions'] = [];
    const graphNodes: GraphSpec['nodes'] = [{ id: 'batch_in', kind: 'input', inputs: [], outputs: ['out'] }];
    const graphEdges: GraphSpec['edges'] = [];
    let prevNode = 'batch_in';
    let prevPort = 'out';
    inspectedModules.slice(0, 24).forEach((mod, i) => {
      const cleanId = String(mod.path || `mod_${i}`).replace(/[^a-zA-Z0-9_]/g, '_');
      const defId = `def_${cleanId}`;
      defs.push({
        id: defId,
        factory: `torch.nn:${mod.type || 'Identity'}`,
        params: mod.editable_params || {},
      });
      graphNodes.push({
        id: cleanId,
        kind: 'call',
        definition: defId,
        inputs: ['x'],
        outputs: ['y'],
      });
      graphEdges.push({
        from: { node: prevNode, port: prevPort },
        to: { node: cleanId, port: 'x' },
        shape_hint: Array.isArray(mod.shape) ? `[${mod.shape.join(', ')}]` : undefined,
      });
      prevNode = cleanId;
      prevPort = 'y';
    });
    graphNodes.push({ id: 'model_out', kind: 'output', inputs: ['in'], outputs: [] });
    graphEdges.push({ from: { node: prevNode, port: prevPort }, to: { node: 'model_out', port: 'in' } });
    setSpec({ version: 1, definitions: defs, nodes: graphNodes, edges: graphEdges });
    setPlanResult(null);
  };

  const generatedSource =
    planResult?.codegen?.data?.source ||
    planResult?.codegen?.data?.preview?.source ||
    planResult?.codegen?.data?.python_source ||
    null;

  return (
    <div className="mm-studio">
      <div className="mm-canvas-wrap">
        <div className="mm-canvas-toolbar">
          <div className="mm-toolbar-group">
            <button
              type="button"
              className="mm-btn"
              onClick={() => setDirection((d) => (d === 'LR' ? 'TB' : 'LR'))}
            >
              <ArrowRightLeft size={14} />
              {direction === 'LR' ? t.layoutLR : t.layoutTB}
            </button>
            <button
              type="button"
              className="mm-btn"
              onClick={() => {
                setSpec(RESIDUAL_TEMPLATE);
                setPlanResult(null);
              }}
            >
              {t.newResidualTpl}
            </button>
            <button
              type="button"
              className="mm-btn"
              onClick={() => {
                setSpec(MISMATCH_DEMO_GRAPH);
                setSelectedNodeId('fusion_video_projection');
                setPlanResult(null);
              }}
            >
              <Sparkles size={14} />
              {t.loadMismatchDemo}
            </button>
            {inspectedModules.length > 0 && (
              <button type="button" className="mm-btn" onClick={importInspectedModules}>
                {lang === 'zh' ? '载入最近 Inspect 模块' : 'Load Inspected Modules'}
              </button>
            )}
          </div>

          <div className="mm-toolbar-group">
            <select
              className="mm-select"
              style={{ width: 155 }}
              value={newOpType}
              onChange={(e) => setNewOpType(e.target.value)}
            >
              <option value="torch.nn:Linear">Linear</option>
              <option value="torch.nn:GELU">GELU</option>
              <option value="torch.nn:ReLU">ReLU</option>
              <option value="torch.nn:LayerNorm">LayerNorm</option>
              <option value="torch.nn:Dropout">Dropout</option>
              <option value="torch.nn:Conv2d">Conv2d</option>
            </select>
            <button type="button" className="mm-btn" onClick={handleAddOperator}>
              <Plus size={14} />
              {t.addOperator}
            </button>
            <button
              type="button"
              className="mm-btn mm-btn-primary"
              disabled={busy}
              onClick={handlePlan}
            >
              <Code2 size={14} />
              {t.planAndCode}
            </button>
          </div>
        </div>

        <ReactFlow
          nodes={nodes}
          edges={edges}
          nodeTypes={NODE_TYPES}
          onNodesChange={onNodesChange}
          onEdgesChange={onEdgesChange}
          onConnect={onConnect}
          onNodeClick={(_, node) => setSelectedNodeId(node.id)}
          fitView
          proOptions={{ hideAttribution: true }}
        >
          <Background gap={18} size={1} color="var(--mm-rule)" />
          <Controls />
          <MiniMap
            nodeColor={(n) => (n.data?.fault ? '#ef4444' : '#065f46')}
            maskColor="rgba(0,0,0,0.28)"
            style={{ background: 'var(--mm-chrome)', border: '1px solid var(--mm-rule)' }}
          />
        </ReactFlow>
      </div>

      <aside className="mm-inspector">
        <div className="mm-card">
          <div className="mm-card-header">
            <h3 className="mm-card-title">{t.inspectorTitle}</h3>
            <span className="mm-pill mm-mono">
              {spec.nodes.length}N · {spec.edges.length}E
            </span>
          </div>
          {!selectedNode ? (
            <p style={{ color: 'var(--mm-secondary)', margin: 0, fontSize: 12.5 }}>
              {t.noSelection}
            </p>
          ) : (
            <div style={{ display: 'flex', flexDirection: 'column', gap: 8 }}>
              <div>
                <div style={{ fontSize: 11.5, color: 'var(--mm-secondary)' }}>Node ID</div>
                <code style={{ fontWeight: 700 }}>{selectedNode.id}</code>
              </div>
              <div>
                <div style={{ fontSize: 11.5, color: 'var(--mm-secondary)' }}>Kind / Factory</div>
                <code>{selectedDef ? selectedDef.factory : selectedNode.kind}</code>
              </div>
              {selectedDef && (
                <div style={{ display: 'flex', flexDirection: 'column', gap: 6, marginTop: 4 }}>
                  <div style={{ fontSize: 11.5, color: 'var(--mm-secondary)' }}>
                    Constructor Parameters
                  </div>
                  {Object.entries(selectedDef.params ?? {}).map(([key, val]) => (
                    <label key={key} style={{ display: 'flex', flexDirection: 'column', gap: 2 }}>
                      <span className="mm-mono" style={{ fontSize: 11.5 }}>
                        {key}
                      </span>
                      <input
                        className="mm-input mm-mono"
                        value={String(val)}
                        onChange={(e) => updateSelectedParam(key, e.target.value)}
                      />
                    </label>
                  ))}
                </div>
              )}
              {selectedNode.id === 'fusion_video_projection' &&
                selectedDef?.params?.in_features === 32 && (
                  <div
                    style={{
                      marginTop: 6,
                      padding: 8,
                      borderRadius: 6,
                      background: 'var(--mm-error-bg)',
                      border: '1px solid var(--mm-error)',
                      fontSize: 12,
                    }}
                  >
                    <strong style={{ color: 'var(--mm-error)' }}>
                      {lang === 'zh' ? '契约错配提示：' : 'Contract Mismatch:'}
                    </strong>{' '}
                    {lang === 'zh'
                      ? '上游 encoder_video 输出末轴为 48，当前层 in_features=32。将上方 in_features 改为 48 即可对齐。'
                      : 'Upstream encoder_video emits 48 features while in_features=32. Change in_features to 48 above.'}
                  </div>
                )}
            </div>
          )}
        </div>

        <div className="mm-card">
          <div className="mm-card-header">
            <h3 className="mm-card-title">
              {lang === 'zh' ? '两阶段拓扑审核与源码生成' : 'Two-Phase Graph Plan & Codegen'}
            </h3>
          </div>
          <label style={{ display: 'flex', flexDirection: 'column', gap: 4, marginBottom: 8 }}>
            <span style={{ fontSize: 11.5, color: 'var(--mm-secondary)' }}>
              {lang === 'zh' ? '目标 Python 模块文件' : 'Target Python Module File'}
            </span>
            <input
              className="mm-input mm-mono"
              value={outputPy}
              onChange={(e) => setOutputPy(e.target.value)}
            />
          </label>
          {planResult && (
            <div style={{ display: 'flex', flexDirection: 'column', gap: 8 }}>
              <div style={{ display: 'flex', alignItems: 'center', gap: 6 }}>
                {planResult.plan.status === 'success' ? (
                  <span className="mm-pill mm-pill-ok">
                    <CheckCircle2 size={12} /> Plan Valid
                  </span>
                ) : (
                  <span className="mm-pill mm-pill-err">
                    <AlertTriangle size={12} /> {planResult.plan.diagnostics?.[0]?.code || 'Invalid'}
                  </span>
                )}
                <span className="mm-mono" style={{ fontSize: 11, color: 'var(--mm-secondary)' }}>
                  sha256:{planResult.draft_sha256.slice(0, 10)}
                </span>
              </div>
              {planResult.plan.diagnostics?.map((d, i) => (
                <div key={i} style={{ color: 'var(--mm-error)', fontSize: 12 }}>
                  [{d.code}] {d.message}
                </div>
              ))}
              {generatedSource && (
                <pre className="mm-code-block mm-mono">{generatedSource}</pre>
              )}
              {planResult.plan.status === 'success' && (
                <button
                  type="button"
                  className="mm-btn mm-btn-primary"
                  disabled={busy}
                  onClick={handleCommit}
                >
                  <Save size={14} />
                  {t.commitGraph}
                </button>
              )}
            </div>
          )}
          {commitMessage && (
            <p style={{ marginTop: 8, marginBottom: 0, fontSize: 12, color: 'var(--mm-accent)' }}>
              {commitMessage}
            </p>
          )}
        </div>
      </aside>
    </div>
  );
};
