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
import {
  CheckCircle2,
  AlertTriangle,
  Code2,
  Plus,
  Save,
  Sparkles,
  ArrowRightLeft,
  Boxes,
  Expand,
  Grid3X3,
  Ruler,
  Terminal,
  Workflow,
  Wrench,
} from 'lucide-react';
import { COPY, type Lang, type WorkbenchStyle } from '../i18n';
import { commitGraphDraft, planGraphDraft, type CliReport } from '../api';
import {
  estimateParameterCount,
  inferNodeShapes,
  sliceStyleForModule,
  textureCueText,
  computeHopRange,
} from '../engine/sliceScene';
import { soundEngine } from '../engine/soundEngine';
import { Network3DCanvas } from './viewport/Network3DCanvas';
import { MatrixView } from './viewport/MatrixView';
import { AxesRulerView } from './viewport/AxesRulerView';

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
    { from: { node: 'features', port: 'out' }, to: { node: 'stem', port: 'x' }, shape_hint: '[B, 32]' },
    { from: { node: 'stem', port: 'y' }, to: { node: 'act', port: 'x' }, shape_hint: '[B, 64]' },
    { from: { node: 'act', port: 'y' }, to: { node: 'block_fc', port: 'x' }, shape_hint: '[B, 64]' },
    { from: { node: 'stem', port: 'y' }, to: { node: 'res_sum', port: 'skip' }, shape_hint: '[B, 64]' },
    { from: { node: 'block_fc', port: 'y' }, to: { node: 'res_sum', port: 'residual' }, shape_hint: '[B, 64]' },
    { from: { node: 'res_sum', port: 'out' }, to: { node: 'post_norm', port: 'x' }, shape_hint: '[B, 64]' },
    { from: { node: 'post_norm', port: 'y' }, to: { node: 'classifier', port: 'x' }, shape_hint: '[B, 64]' },
    { from: { node: 'classifier', port: 'y' }, to: { node: 'logits', port: 'in' }, shape_hint: '[B, 10]' },
  ],
};

const MISMATCH_DEMO_GRAPH: GraphSpec = {
  version: 1,
  definitions: [
    { id: 'video_enc', factory: 'torch.nn:Linear', params: { in_features: 64, out_features: 48 } },
    { id: 'text_enc', factory: 'torch.nn:Embedding', params: { num_embeddings: 4096, embedding_dim: 32 } },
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
    { from: { node: 'text_in', port: 'out' }, to: { node: 'encoder_text', port: 'x' }, shape_hint: '[2, 16]' },
    {
      from: { node: 'encoder_video', port: 'y' },
      to: { node: 'fusion_video_projection', port: 'x' },
      shape_hint: '× [2, 48] ≠ [*, 32]',
      mismatch: true,
    },
    { from: { node: 'fusion_video_projection', port: 'y' }, to: { node: 'fusion_add', port: 'video' }, shape_hint: '[2, 32]' },
    { from: { node: 'encoder_text', port: 'y' }, to: { node: 'fusion_add', port: 'text' }, shape_hint: '[2, 32]' },
    { from: { node: 'fusion_add', port: 'out' }, to: { node: 'head', port: 'x' }, shape_hint: '[2, 32]' },
    { from: { node: 'head', port: 'y' }, to: { node: 'logits', port: 'in' }, shape_hint: '[2, 4]' },
  ],
};

/**
 * Showcases all 5 distinct Braille grain module families from model-maven-tui/src/graph/appearance.rs:
 * Embedding (Dense) -> MultiheadAttention (Sparse) -> Add (Open) -> TransformerEncoderLayer (Very Dense) -> Linear (Medium)
 */
const TRANSFORMER_GRAIN_DEMO: GraphSpec = {
  version: 1,
  definitions: [
    { id: 'tok_emb', factory: 'torch.nn:Embedding', params: { num_embeddings: 32000, embedding_dim: 128 } },
    { id: 'self_attn', factory: 'torch.nn:MultiheadAttention', params: { embed_dim: 128, num_heads: 8 } },
    { id: 'tx_block', factory: 'torch.nn:TransformerEncoderLayer', params: { d_model: 128, nhead: 8 } },
    { id: 'ln_final', factory: 'torch.nn:LayerNorm', params: { normalized_shape: 128 } },
    { id: 'lm_head', factory: 'torch.nn:Linear', params: { in_features: 128, out_features: 256 } },
  ],
  nodes: [
    { id: 'tokens', kind: 'input', inputs: [], outputs: ['ids'] },
    { id: 'embed', kind: 'call', definition: 'tok_emb', inputs: ['ids'], outputs: ['h'] },
    { id: 'attn', kind: 'call', definition: 'self_attn', inputs: ['qkv'], outputs: ['ctx'] },
    { id: 'res_join', kind: 'add', inputs: ['skip', 'attn'], outputs: ['sum'] },
    { id: 'encoder_blk', kind: 'call', definition: 'tx_block', inputs: ['x'], outputs: ['y'] },
    { id: 'norm_out', kind: 'call', definition: 'ln_final', inputs: ['x'], outputs: ['y'] },
    { id: 'proj_head', kind: 'call', definition: 'lm_head', inputs: ['x'], outputs: ['logits'] },
    { id: 'out', kind: 'output', inputs: ['in'], outputs: [] },
  ],
  edges: [
    { from: { node: 'tokens', port: 'ids' }, to: { node: 'embed', port: 'ids' }, shape_hint: '[B, L]' },
    { from: { node: 'embed', port: 'h' }, to: { node: 'attn', port: 'qkv' }, shape_hint: '[B, L, 128]' },
    { from: { node: 'embed', port: 'h' }, to: { node: 'res_join', port: 'skip' }, shape_hint: '[B, L, 128]' },
    { from: { node: 'attn', port: 'ctx' }, to: { node: 'res_join', port: 'attn' }, shape_hint: '[B, L, 128]' },
    { from: { node: 'res_join', port: 'sum' }, to: { node: 'encoder_blk', port: 'x' }, shape_hint: '[B, L, 128]' },
    { from: { node: 'encoder_blk', port: 'y' }, to: { node: 'norm_out', port: 'x' }, shape_hint: '[B, L, 128]' },
    { from: { node: 'norm_out', port: 'y' }, to: { node: 'proj_head', port: 'x' }, shape_hint: '[B, L, 128]' },
    { from: { node: 'proj_head', port: 'logits' }, to: { node: 'out', port: 'in' }, shape_hint: '[B, L, 256]' },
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
        {fault && <span className="mm-pill mm-pill-err">MISMATCH</span>}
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

function build2DLayout(spec: GraphSpec, direction: 'LR' | 'TB'): { nodes: Node[]; edges: Edge[] } {
  const g = new dagre.graphlib.Graph();
  g.setDefaultEdgeLabel(() => ({}));
  g.setGraph({ rankdir: direction, nodesep: 42, ranksep: 72 });

  const defMap = new Map(spec.definitions.map((d) => [d.id, d]));
  const faultNodes = new Set(spec.edges.filter((e) => e.mismatch).map((e) => e.to.node));

  spec.nodes.forEach((n) => g.setNode(n.id, { width: 200, height: 74 }));
  spec.edges.forEach((e) => g.setEdge(e.from.node, e.to.node));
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

export type StudioViewMode = '3d' | 'anatomy' | 'matrix' | 'axes' | '2d';

interface Props {
  lang: Lang;
  theme: 'dark' | 'light';
  wbStyle: WorkbenchStyle;
  motionEnabled: boolean;
  savedGraph: Record<string, any> | null;
  savedSha256: string | null;
  inspectedModules: any[];
  onGraphCommitted: () => void;
  onJumpToProbe?: (layerPath?: string) => void;
}

export const GraphStudio: React.FC<Props> = ({
  lang,
  theme,
  wbStyle,
  motionEnabled,
  savedGraph,
  inspectedModules,
  onGraphCommitted,
  onJumpToProbe,
}) => {
  const t = COPY[lang];
  const initialSpec = useMemo<GraphSpec>(() => {
    if (savedGraph && Array.isArray(savedGraph.nodes) && Array.isArray(savedGraph.edges)) {
      return savedGraph as GraphSpec;
    }
    return TRANSFORMER_GRAIN_DEMO;
  }, [savedGraph]);

  const [spec, setSpec] = useState<GraphSpec>(initialSpec);
  const [viewMode, setViewMode] = useState<StudioViewMode>('3d');
  const [retroShader, setRetroShader] = useState(false);
  const [explodeAmount, setExplodeAmount] = useState(0); // 0..100
  const [wireGapPercent, setWireGapPercent] = useState(100); // 35..200 (100 = compact default)
  const [direction, setDirection] = useState<'LR' | 'TB'>('LR');
  const [selectedNodeId, setSelectedNodeId] = useState<string | null>(null);
  const [selectedEdgeIndex, setSelectedEdgeIndex] = useState<number | null>(null);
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
    if (savedGraph && Array.isArray(savedGraph.nodes) && savedGraph.nodes.length > 0) {
      setSpec(savedGraph as GraphSpec);
    }
  }, [savedGraph]);

  // Convert live inspected PyTorch modules into a 3D slice stack if user inspected a real model
  const importInspectedModulesTo3D = useCallback(() => {
    if (!inspectedModules || inspectedModules.length === 0) return;
    const leafMods = inspectedModules.filter((m) => m.path && m.path !== 'model').slice(0, 18);
    if (leafMods.length === 0) return;
    const definitions = leafMods.map((m, i) => ({
      id: `def_${i}`,
      factory: `torch.nn:${m.type || m.kind || 'Module'}`,
      params: {
        ...(m.editable_params || {}),
        ...(typeof m.parameter_count === 'number' ? { parameter_count: m.parameter_count } : {}),
      },
    }));
    const nodes: GraphSpec['nodes'] = [
      { id: 'batch_in', kind: 'input', inputs: [], outputs: ['out'] },
      ...leafMods.map((m, i) => ({
        id: String(m.path).replace(/^model\./, ''),
        kind: 'call',
        definition: `def_${i}`,
        inputs: ['x'],
        outputs: ['y'],
      })),
      { id: 'model_out', kind: 'output', inputs: ['in'], outputs: [] },
    ];
    const edges: GraphSpec['edges'] = [];
    for (let i = 0; i < nodes.length - 1; i++) {
      edges.push({
        from: { node: nodes[i].id, port: nodes[i].outputs[0] || 'out' },
        to: { node: nodes[i + 1].id, port: nodes[i + 1].inputs[0] || 'in' },
      });
    }
    setSpec({ version: 1, definitions, nodes, edges });
    setSelectedNodeId(nodes[1]?.id || null);
    soundEngine.playActionStatus(true);
  }, [inspectedModules]);

  const switchMode = (next: StudioViewMode) => {
    setViewMode(next);
    if (next === 'anatomy') {
      if (explodeAmount < 45) {
        setExplodeAmount(85);
        soundEngine.playAnatomyRatchet(true);
      }
    } else if (next === '3d' && viewMode === 'anatomy') {
      setExplodeAmount(0);
      soundEngine.playAnatomyRatchet(false);
    }
  };

  const toggleExplode = () => {
    if (explodeAmount > 10) {
      setExplodeAmount(0);
      if (viewMode === 'anatomy') setViewMode('3d');
      soundEngine.playAnatomyRatchet(false);
    } else {
      setExplodeAmount(85);
      setViewMode('anatomy');
      soundEngine.playAnatomyRatchet(true);
    }
  };

  const layouted2D = useMemo(() => build2DLayout(spec, direction), [spec, direction]);
  const [nodes, setNodes, onNodesChange] = useNodesState(layouted2D.nodes);
  const [edges, setEdges, onEdgesChange] = useEdgesState(layouted2D.edges);

  useEffect(() => {
    setNodes(layouted2D.nodes);
    setEdges(layouted2D.edges);
  }, [layouted2D, setNodes, setEdges]);

  const onConnect = useCallback(
    (conn: Connection) => {
      if (!conn.source || !conn.target) return;
      const srcPort = conn.sourceHandle || 'y';
      const dstPort = conn.targetHandle || 'x';
      setSpec((prev) => ({
        ...prev,
        edges: [
          ...prev.edges,
          {
            from: { node: conn.source!, port: srcPort },
            to: { node: conn.target!, port: dstPort },
          },
        ],
      }));
      soundEngine.playWireAlignment('match');
    },
    [],
  );

  const selectedNode = useMemo(
    () => spec.nodes.find((n) => n.id === selectedNodeId) ?? null,
    [spec.nodes, selectedNodeId],
  );

  const selectedDef = useMemo(() => {
    if (!selectedNode?.definition) return null;
    return spec.definitions.find((d) => d.id === selectedNode.definition) ?? null;
  }, [spec.definitions, selectedNode]);

  const selectedSliceInfo = useMemo(() => {
    if (!selectedNode) return null;
    const raw = selectedDef?.factory || selectedNode.kind;
    const style = sliceStyleForModule(raw, wbStyle);
    const paramCount = estimateParameterCount(raw, selectedDef?.params);
    const hop = computeHopRange(paramCount);
    const shapes = inferNodeShapes(selectedNode.kind, selectedDef?.factory, selectedDef?.params);
    return {
      raw,
      style,
      cue: textureCueText(style, lang),
      paramCount,
      hop,
      shapes,
    };
  }, [selectedNode, selectedDef, wbStyle, lang]);

  const selectedEdge = useMemo(
    () => (selectedEdgeIndex !== null ? spec.edges[selectedEdgeIndex] ?? null : null),
    [spec.edges, selectedEdgeIndex],
  );

  const autoFixMismatchEdge = (edgeIdx: number) => {
    const edge = spec.edges[edgeIdx];
    if (!edge) return;
    const srcNode = spec.nodes.find((n) => n.id === edge.from.node);
    const dstNode = spec.nodes.find((n) => n.id === edge.to.node);
    const srcDef = srcNode?.definition
      ? spec.definitions.find((d) => d.id === srcNode.definition)
      : undefined;
    const dstDef = dstNode?.definition
      ? spec.definitions.find((d) => d.id === dstNode.definition)
      : undefined;
    const srcOut = srcDef?.params?.out_features ?? srcDef?.params?.embedding_dim;
    if (dstDef && typeof srcOut === 'number') {
      setSpec((prev) => ({
        ...prev,
        definitions: prev.definitions.map((d) =>
          d.id === dstDef.id ? { ...d, params: { ...(d.params || {}), in_features: srcOut } } : d,
        ),
        edges: prev.edges.map((e, i) =>
          i === edgeIdx ? { ...e, mismatch: false, shape_hint: `[*, ${srcOut}] ✓` } : e,
        ),
      }));
      soundEngine.playActionStatus(true);
    }
  };

  const addOperatorNode = () => {
    const idx = spec.nodes.length + 1;
    const defId = `op_def_${idx}`;
    const nodeId = `layer_${idx}`;
    const defaultParams: Record<string, any> =
      newOpType === 'torch.nn:Linear'
        ? { in_features: 64, out_features: 64 }
        : newOpType === 'torch.nn:LayerNorm'
          ? { normalized_shape: 64 }
          : newOpType === 'torch.nn:Embedding'
            ? { num_embeddings: 8192, embedding_dim: 64 }
            : newOpType === 'torch.nn:MultiheadAttention'
              ? { embed_dim: 64, num_heads: 4 }
              : newOpType === 'torch.nn:TransformerEncoderLayer'
                ? { d_model: 64, nhead: 4 }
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
    soundEngine.playFocusSlice(4096);
  };

  const updateSelectedParam = (key: string, rawVal: string) => {
    if (!selectedDef) return;
    let parsed: any = rawVal;
    const num = Number(rawVal);
    if (rawVal.trim() !== '' && !Number.isNaN(num)) parsed = num;
    setSpec((prev) => ({
      ...prev,
      definitions: prev.definitions.map((d) =>
        d.id === selectedDef.id ? { ...d, params: { ...(d.params ?? {}), [key]: parsed } } : d,
      ),
      edges: prev.edges.map((e) =>
        e.to.node === selectedNode?.id ? { ...e, mismatch: false } : e,
      ),
    }));
  };

  const runPlanAndCodegen = async () => {
    setBusy(true);
    setCommitMessage(null);
    try {
      const res = await planGraphDraft({
        graph: sanitizeGraphForBackend(spec),
        output_source: outputPy,
      });
      setPlanResult(res);
      soundEngine.playActionStatus(res.plan.status === 'success');
    } finally {
      setBusy(false);
    }
  };

  const handleCommit = async () => {
    if (!planResult) return;
    setBusy(true);
    setCommitMessage(null);
    try {
      const codePlan = planResult.codegen?.data?.plan_revision;
      const res = await commitGraphDraft({
        graph: sanitizeGraphForBackend(spec),
        if_base: planResult.base_sha256,
        output_source: outputPy,
        if_code_plan: typeof codePlan === 'string' ? codePlan : undefined,
      });
      if (res.save.status === 'success') {
        setCommitMessage(`已原子保存 model-graph.json${res.codegen?.status === 'success' ? ` 并生成 ${outputPy}` : ''}`);
        soundEngine.playActionStatus(true);
        onGraphCommitted();
      } else {
        setCommitMessage(res.save.diagnostics?.[0]?.message || '保存被乐观并发锁拒绝，请重新校验');
        soundEngine.playActionStatus(false);
      }
    } finally {
      setBusy(false);
    }
  };

  return (
    <div className="mm-studio">
      <div className="mm-canvas-wrap">
        {/* Unified Top Floating Glass Toolbar */}
        <div className="mm-canvas-toolbar">
          <div className="mm-toolbar-group">
            <div className="mm-segmented">
              <button
                type="button"
                className={`mm-seg-btn ${viewMode === '3d' ? 'active' : ''}`}
                onClick={() => switchMode('3d')}
              >
                <Boxes size={13} /> {t.mode3D}
              </button>
              <button
                type="button"
                className={`mm-seg-btn ${viewMode === 'anatomy' ? 'active' : ''}`}
                onClick={() => switchMode('anatomy')}
              >
                <Expand size={13} /> {t.modeAnatomy}
              </button>
              <button
                type="button"
                className={`mm-seg-btn ${viewMode === 'matrix' ? 'active' : ''}`}
                onClick={() => switchMode('matrix')}
              >
                <Grid3X3 size={13} /> {t.modeMatrix}
              </button>
              <button
                type="button"
                className={`mm-seg-btn ${viewMode === 'axes' ? 'active' : ''}`}
                onClick={() => switchMode('axes')}
              >
                <Ruler size={13} /> {t.modeAxes}
              </button>
              <button
                type="button"
                className={`mm-seg-btn ${viewMode === '2d' ? 'active' : ''}`}
                onClick={() => switchMode('2d')}
              >
                <Workflow size={13} /> {t.mode2DEdit}
              </button>
            </div>

            {(viewMode === '3d' || viewMode === 'anatomy') && (
              <>
                <button
                  type="button"
                  className={`mm-btn ${retroShader ? 'mm-btn-primary' : ''}`}
                  onClick={() => setRetroShader((r) => !r)}
                  title="Toggle CLI Braille / 4x4 Bayer Dithering Post-Shader"
                >
                  <Terminal size={13} /> {t.retroShader}
                </button>

                <label
                  className="mm-mono"
                  style={{ display: 'inline-flex', alignItems: 'center', gap: 6, fontSize: 11.5 }}
                >
                  <span>{t.wireGapLabel}</span>
                  <input
                    type="range"
                    min={35}
                    max={200}
                    step={5}
                    value={wireGapPercent}
                    onChange={(e) => setWireGapPercent(Number(e.target.value))}
                    style={{ width: 68, accentColor: 'var(--mm-accent)' }}
                  />
                  <span>{wireGapPercent}%</span>
                </label>

                <label
                  className="mm-mono"
                  style={{ display: 'inline-flex', alignItems: 'center', gap: 6, fontSize: 11.5 }}
                >
                  <span>{t.explosionLabel}</span>
                  <input
                    type="range"
                    min={0}
                    max={100}
                    value={explodeAmount}
                    onChange={(e) => {
                      const v = Number(e.target.value);
                      setExplodeAmount(v);
                      if (v > 20 && viewMode !== 'anatomy') setViewMode('anatomy');
                    }}
                    style={{ width: 76, accentColor: 'var(--mm-accent)' }}
                  />
                  <span>{explodeAmount}%</span>
                </label>
              </>
            )}
          </div>

          <div className="mm-toolbar-group">
            <button
              type="button"
              className="mm-btn"
              onClick={() => setDirection((d) => (d === 'LR' ? 'TB' : 'LR'))}
            >
              <ArrowRightLeft size={13} /> {direction === 'LR' ? t.layoutLR : t.layoutTB}
            </button>

            <button
              type="button"
              className="mm-btn"
              onClick={() => {
                setSpec(TRANSFORMER_GRAIN_DEMO);
                setPlanResult(null);
                setSelectedEdgeIndex(null);
              }}
            >
              <Sparkles size={13} /> {t.loadTransformerTpl}
            </button>

            <button
              type="button"
              className="mm-btn"
              onClick={() => {
                setSpec(RESIDUAL_TEMPLATE);
                setPlanResult(null);
                setSelectedEdgeIndex(null);
              }}
            >
              {t.newResidualTpl}
            </button>

            <button
              type="button"
              className="mm-btn mm-btn-danger"
              onClick={() => {
                setSpec(MISMATCH_DEMO_GRAPH);
                setPlanResult(null);
                setSelectedEdgeIndex(2);
                soundEngine.playWireAlignment('mismatch');
              }}
            >
              <AlertTriangle size={13} /> {t.loadMismatchDemo}
            </button>

            {inspectedModules.length > 0 && (
              <button
                type="button"
                className="mm-btn mm-btn-primary"
                onClick={importInspectedModulesTo3D}
              >
                同步已探测模型 ({inspectedModules.length})
              </button>
            )}
          </div>
        </div>

        {/* Active Viewport Body */}
        {(viewMode === '3d' || viewMode === 'anatomy') && (
          <Network3DCanvas
            spec={spec}
            lang={lang}
            theme={theme}
            wbStyle={wbStyle}
            motionEnabled={motionEnabled}
            retroShader={retroShader}
            explodeTarget={explodeAmount / 100}
            wireGapScale={wireGapPercent / 100}
            direction={direction}
            selectedNodeId={selectedNodeId}
            selectedEdgeIndex={selectedEdgeIndex}
            onSelectNode={setSelectedNodeId}
            onSelectEdge={setSelectedEdgeIndex}
            onToggleExplode={toggleExplode}
          />
        )}

        {viewMode === 'matrix' && (
          <MatrixView
            spec={spec}
            theme={theme}
            selectedEdgeIndex={selectedEdgeIndex}
            onSelectEdge={(idx) => {
              setSelectedEdgeIndex(idx);
              setSelectedNodeId(null);
            }}
            onSelectNode={(nid) => {
              setSelectedNodeId(nid);
              setSelectedEdgeIndex(null);
            }}
          />
        )}

        {viewMode === 'axes' && (
          <AxesRulerView
            spec={spec}
            theme={theme}
            selectedEdgeIndex={selectedEdgeIndex}
            onSelectEdge={setSelectedEdgeIndex}
          />
        )}

        {viewMode === '2d' && (
          <ReactFlow
            nodes={nodes}
            edges={edges}
            nodeTypes={NODE_TYPES}
            onNodesChange={onNodesChange}
            onEdgesChange={onEdgesChange}
            onConnect={onConnect}
            onNodeClick={(_, node) => {
              setSelectedNodeId(node.id);
              setSelectedEdgeIndex(null);
            }}
            fitView
            proOptions={{ hideAttribution: true }}
          >
            <Background gap={20} size={1} color="var(--mm-rule)" />
            <Controls />
            <MiniMap
              nodeColor={() => 'var(--mm-accent)'}
              maskColor="rgba(0, 0, 0, 0.35)"
              style={{ background: 'var(--mm-chrome)', border: '1px solid var(--mm-rule)' }}
            />
          </ReactFlow>
        )}
      </div>

      {/* Right Inspector & CLI Evidence Drawer */}
      <aside className="mm-inspector">
        <div className="mm-card">
          <div className="mm-card-header">
            <h3 className="mm-card-title">{t.inspectorTitle}</h3>
            {selectedSliceInfo && (
              <span className="mm-pill mm-pill-ok mm-mono">
                {selectedSliceInfo.style.count} Slices
              </span>
            )}
          </div>

          {!selectedNode && !selectedEdge ? (
            <p style={{ color: 'var(--mm-secondary)', fontSize: 12.2, margin: 0 }}>
              {t.noSelection}
            </p>
          ) : selectedEdge && selectedEdgeIndex !== null ? (
            <div style={{ display: 'flex', flexDirection: 'column', gap: 8 }}>
              <div className="mm-mono" style={{ fontWeight: 700, color: 'var(--mm-accent)' }}>
                Wire #{selectedEdgeIndex + 1}: {selectedEdge.from.node}.{selectedEdge.from.port} →{' '}
                {selectedEdge.to.node}.{selectedEdge.to.port}
              </div>
              <div style={{ fontSize: 12 }}>
                契约提示：<code>{selectedEdge.shape_hint || 'auto'}</code>
              </div>
              {selectedEdge.mismatch && (
                <div
                  style={{
                    padding: 10,
                    borderRadius: 6,
                    background: 'var(--mm-error-bg)',
                    border: '1px solid var(--mm-error)',
                  }}
                >
                  <div style={{ color: 'var(--mm-error)', fontWeight: 700, marginBottom: 6 }}>
                    检测到末轴张量契约冲突 (Alignment::Mismatch)
                  </div>
                  <div style={{ display: 'flex', gap: 6, flexWrap: 'wrap' }}>
                    <button
                      type="button"
                      className="mm-btn mm-btn-primary"
                      onClick={() => autoFixMismatchEdge(selectedEdgeIndex)}
                    >
                      <Wrench size={13} /> 一键对齐目标层输入轴
                    </button>
                    <button
                      type="button"
                      className="mm-btn"
                      onClick={() => switchMode('axes')}
                    >
                      <Ruler size={13} /> 打开正交标尺对照
                    </button>
                  </div>
                </div>
              )}
            </div>
          ) : selectedNode && selectedSliceInfo ? (
            <div style={{ display: 'flex', flexDirection: 'column', gap: 9 }}>
              <div style={{ display: 'flex', justifyContent: 'space-between', alignItems: 'center' }}>
                <span className="mm-mono" style={{ fontWeight: 700, fontSize: 13.5 }}>
                  {selectedNode.id}
                </span>
                <span className="mm-pill mm-mono">{selectedNode.kind}</span>
              </div>

              {/* CLI SliceStyle Material & Hop Physics Readout */}
              <div
                style={{
                  padding: '8px 10px',
                  borderRadius: 6,
                  background: 'var(--mm-code-bg)',
                  border: '1px solid var(--mm-rule)',
                  fontSize: 11.8,
                  display: 'flex',
                  flexDirection: 'column',
                  gap: 4,
                }}
              >
                <div style={{ display: 'flex', justifyContent: 'space-between' }}>
                  <span style={{ color: 'var(--mm-secondary)' }}>颗粒纹理签名 (SliceStyle):</span>
                  <span style={{ color: 'var(--mm-accent)', fontWeight: 600 }}>
                    {selectedSliceInfo.cue} (d={selectedSliceInfo.style.grainDensity})
                  </span>
                </div>
                <div style={{ display: 'flex', justifyContent: 'space-between' }}>
                  <span style={{ color: 'var(--mm-secondary)' }}>估算参数规模:</span>
                  <span className="mm-mono">
                    {selectedSliceInfo.paramCount.toLocaleString()} params
                  </span>
                </div>
                <div style={{ display: 'flex', justifyContent: 'space-between' }}>
                  <span style={{ color: 'var(--mm-secondary)' }}>弹跳振幅 (hop_range):</span>
                  <span className="mm-mono">{selectedSliceInfo.hop.toFixed(2)}u</span>
                </div>
                <div style={{ display: 'flex', justifyContent: 'space-between' }}>
                  <span style={{ color: 'var(--mm-secondary)' }}>端口形状推断:</span>
                  <span className="mm-mono">
                    {selectedSliceInfo.shapes.input.label} → {selectedSliceInfo.shapes.output.label}
                  </span>
                </div>
              </div>

              {selectedDef && (
                <>
                  <div style={{ fontSize: 12, color: 'var(--mm-secondary)' }}>
                    Factory: <code className="mm-mono">{selectedDef.factory}</code>
                  </div>
                  {Object.entries(selectedDef.params ?? {}).map(([k, v]) => (
                    <label key={k} style={{ display: 'flex', flexDirection: 'column', gap: 3 }}>
                      <span className="mm-mono" style={{ fontSize: 11.5, color: 'var(--mm-secondary)' }}>
                        {k}
                      </span>
                      <input
                        className="mm-input mm-mono"
                        value={String(v)}
                        onChange={(e) => updateSelectedParam(k, e.target.value)}
                      />
                    </label>
                  ))}
                </>
              )}

              {onJumpToProbe && (
                <button
                  type="button"
                  className="mm-btn"
                  onClick={() => onJumpToProbe(`model.${selectedNode.id}`)}
                >
                  在真实前向 Probe 中隔离重放此层 (--local)
                </button>
              )}
            </div>
          ) : null}
        </div>

        {/* Add New Slice Operator */}
        <div className="mm-card">
          <div className="mm-card-header">
            <h4 className="mm-card-title">{t.addOperator}</h4>
          </div>
          <div style={{ display: 'flex', gap: 6 }}>
            <select
              className="mm-select mm-mono"
              value={newOpType}
              onChange={(e) => setNewOpType(e.target.value)}
            >
              <option value="torch.nn:Linear">Linear (Medium Grain)</option>
              <option value="torch.nn:Embedding">Embedding (Dense Grain)</option>
              <option value="torch.nn:MultiheadAttention">MultiheadAttention (Sparse)</option>
              <option value="torch.nn:TransformerEncoderLayer">TransformerBlock (Very Dense)</option>
              <option value="torch.nn:LayerNorm">LayerNorm</option>
              <option value="torch.nn:GELU">GELU</option>
            </select>
            <button type="button" className="mm-btn mm-btn-primary" onClick={addOperatorNode}>
              <Plus size={14} />
            </button>
          </div>
        </div>

        {/* Graph Plan, Codegen & Atomic Commit */}
        <div className="mm-card">
          <div className="mm-card-header">
            <h4 className="mm-card-title">源码生成与条件落盘</h4>
          </div>
          <div style={{ display: 'flex', flexDirection: 'column', gap: 8 }}>
            <label style={{ fontSize: 11.5, color: 'var(--mm-secondary)' }}>
              目标 Python 源码路径
              <input
                className="mm-input mm-mono"
                style={{ marginTop: 4 }}
                value={outputPy}
                onChange={(e) => setOutputPy(e.target.value)}
              />
            </label>

            <button
              type="button"
              className="mm-btn mm-btn-primary"
              disabled={busy}
              onClick={runPlanAndCodegen}
            >
              <Code2 size={14} /> {t.planAndCode}
            </button>

            {planResult && (
              <div style={{ display: 'flex', flexDirection: 'column', gap: 8 }}>
                {planResult.plan.status === 'success' ? (
                  <div className="mm-pill mm-pill-ok">
                    <CheckCircle2 size={13} /> 拓扑校验通过 ({spec.nodes.length} 节点 / {spec.edges.length} 连线)
                  </div>
                ) : (
                  <div className="mm-pill mm-pill-err">
                    <AlertTriangle size={13} />{' '}
                    {planResult.plan.diagnostics?.[0]?.message || '图声明存在冲突'}
                  </div>
                )}

                {planResult.codegen?.data?.source && (
                  <pre className="mm-code-block mm-mono" style={{ maxHeight: 200 }}>
                    {planResult.codegen.data.source}
                  </pre>
                )}

                {planResult.plan.status === 'success' && (
                  <button
                    type="button"
                    className="mm-btn mm-btn-primary"
                    disabled={busy}
                    onClick={handleCommit}
                  >
                    <Save size={14} /> {t.commitGraph}
                  </button>
                )}
              </div>
            )}

            {commitMessage && (
              <div style={{ fontSize: 12, color: 'var(--mm-accent)' }}>{commitMessage}</div>
            )}
          </div>
        </div>
      </aside>
    </div>
  );
};
