/**
 * Port of model-maven-tui/src/graph/matrix.rs:
 * Outlet x Inlet Port Connection Matrix with Module Grouping & Mismatch Jumper.
 */

import React, { useMemo, useState } from 'react';
import { AlertTriangle, Layers, Minimize2, Maximize2 } from 'lucide-react';
import {
  alignmentColor,
  compareAlignment,
  inferNodeShapes,
  type AlignmentKind,
} from '../../engine/sliceScene';
import { soundEngine } from '../../engine/soundEngine';

export interface MatrixGraphInput {
  definitions: Array<{ id: string; factory: string; params?: Record<string, any> }>;
  nodes: Array<{
    id: string;
    kind: string;
    definition?: string;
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

interface Props {
  spec: MatrixGraphInput;
  theme: 'dark' | 'light';
  selectedEdgeIndex: number | null;
  onSelectEdge: (edgeIndex: number) => void;
  onSelectNode: (nodeId: string) => void;
}

export const MatrixView: React.FC<Props> = ({
  spec,
  theme,
  selectedEdgeIndex,
  onSelectEdge,
  onSelectNode,
}) => {
  const [groupByModule, setGroupByModule] = useState(false);

  const defMap = useMemo(
    () => new Map(spec.definitions.map((d) => [d.id, d])),
    [spec.definitions],
  );

  const nodeShapes = useMemo(() => {
    const map = new Map<string, ReturnType<typeof inferNodeShapes>>();
    spec.nodes.forEach((n) => {
      const def = n.definition ? defMap.get(n.definition) : undefined;
      map.set(n.id, inferNodeShapes(n.kind, def?.factory, def?.params));
    });
    return map;
  }, [spec.nodes, defMap]);

  const enrichedEdges = useMemo(() => {
    return spec.edges.map((e, idx) => {
      const srcShape = nodeShapes.get(e.from.node)?.output ?? {
        dims: null,
        lastAxis: null,
        openLeading: true,
        label: 'auto',
      };
      const dstShape = nodeShapes.get(e.to.node)?.input ?? {
        dims: null,
        lastAxis: null,
        openLeading: true,
        label: 'auto',
      };
      const alignment = compareAlignment(srcShape, dstShape, e.mismatch);
      return { ...e, idx, alignment, srcShape, dstShape };
    });
  }, [spec.edges, nodeShapes]);

  const mismatchEdges = useMemo(
    () => enrichedEdges.filter((e) => e.alignment === 'mismatch'),
    [enrichedEdges],
  );

  const outlets = useMemo(() => {
    if (groupByModule) {
      return spec.nodes
        .filter((n) => n.outputs.length > 0)
        .map((n) => ({ key: n.id, node: n.id, label: n.id }));
    }
    return spec.nodes.flatMap((n) =>
      n.outputs.map((p) => ({
        key: `${n.id}.${p}`,
        node: n.id,
        port: p,
        label: `${n.id}.${p}`,
      })),
    );
  }, [spec.nodes, groupByModule]);

  const inlets = useMemo(() => {
    if (groupByModule) {
      return spec.nodes
        .filter((n) => n.inputs.length > 0)
        .map((n) => ({ key: n.id, node: n.id, label: n.id }));
    }
    return spec.nodes.flatMap((n) =>
      n.inputs.map((p) => ({
        key: `${n.id}.${p}`,
        node: n.id,
        port: p,
        label: `${n.id}.${p}`,
      })),
    );
  }, [spec.nodes, groupByModule]);

  const cellMap = useMemo(() => {
    const map = new Map<string, (typeof enrichedEdges)[number][]>();
    enrichedEdges.forEach((e) => {
      const rKey = groupByModule ? e.from.node : `${e.from.node}.${e.from.port}`;
      const cKey = groupByModule ? e.to.node : `${e.to.node}.${e.to.port}`;
      const k = `${rKey}:::${cKey}`;
      const list = map.get(k) || [];
      list.push(e);
      map.set(k, list);
    });
    return map;
  }, [enrichedEdges, groupByModule]);

  const jumpNextMismatch = () => {
    if (mismatchEdges.length === 0) return;
    const curPos = mismatchEdges.findIndex((m) => m.idx === selectedEdgeIndex);
    const next = mismatchEdges[(curPos + 1) % mismatchEdges.length];
    soundEngine.playWireAlignment('mismatch');
    onSelectEdge(next.idx);
  };

  const glyphFor = (alignment: AlignmentKind): string => {
    if (alignment === 'mismatch') return '×';
    if (alignment === 'match') return '●';
    if (alignment === 'features') return '◉';
    return '•';
  };

  return (
    <div className="mm-matrix-wrap t-panel-enter">
      <div
        style={{
          display: 'flex',
          alignItems: 'center',
          justifyContent: 'space-between',
          gap: 10,
          marginBottom: 12,
          flexWrap: 'wrap',
        }}
      >
        <div style={{ display: 'flex', alignItems: 'center', gap: 8 }}>
          <Layers size={15} style={{ color: 'var(--mm-accent)' }} />
          <strong>Outlet × Inlet Port Matrix</strong>
          <span className="mm-pill mm-mono">
            {outlets.length} × {inlets.length}
          </span>
          {mismatchEdges.length > 0 ? (
            <span className="mm-pill mm-pill-err">
              {mismatchEdges.length} Mismatch
            </span>
          ) : (
            <span className="mm-pill mm-pill-ok">All Aligned</span>
          )}
        </div>

        <div style={{ display: 'flex', alignItems: 'center', gap: 8 }}>
          <button
            type="button"
            className="mm-btn"
            onClick={() => setGroupByModule((g) => !g)}
          >
            {groupByModule ? <Maximize2 size={13} /> : <Minimize2 size={13} />}
            {groupByModule ? '展开至端口级 (Port-level)' : '折叠至模块级 (Module-grouped)'}
          </button>
          {mismatchEdges.length > 0 && (
            <button
              type="button"
              className="mm-btn mm-btn-danger"
              onClick={jumpNextMismatch}
            >
              <AlertTriangle size={13} /> 巡航冲突端口 [M]
            </button>
          )}
        </div>
      </div>

      <div style={{ overflow: 'auto', border: '1px solid var(--mm-rule)', borderRadius: 8 }}>
        <table className="mm-matrix-table mm-mono" style={{ width: '100%' }}>
          <thead>
            <tr>
              <th style={{ background: 'var(--mm-chrome)', textAlign: 'left' }}>
                Outlet \ Inlet →
              </th>
              {inlets.map((col) => (
                <th
                  key={col.key}
                  style={{ background: 'var(--mm-chrome)', cursor: 'pointer' }}
                  onClick={() => onSelectNode(col.node)}
                  title={`Inspect ${col.node}`}
                >
                  {col.label}
                </th>
              ))}
            </tr>
          </thead>
          <tbody>
            {outlets.map((row) => (
              <tr key={row.key}>
                <th
                  style={{ background: 'var(--mm-chrome)', textAlign: 'left', cursor: 'pointer' }}
                  onClick={() => onSelectNode(row.node)}
                >
                  {row.label}
                </th>
                {inlets.map((col) => {
                  const entries = cellMap.get(`${row.key}:::${col.key}`) || [];
                  const top = entries.find((e) => e.alignment === 'mismatch') || entries[0];
                  const isSel = entries.some((e) => e.idx === selectedEdgeIndex);
                  return (
                    <td
                      key={`${row.key}->${col.key}`}
                      className="mm-matrix-cell"
                      style={{
                        background: isSel
                          ? 'var(--mm-active)'
                          : top?.alignment === 'mismatch'
                            ? 'var(--mm-error-bg)'
                            : undefined,
                        color: top ? alignmentColor(top.alignment, theme) : 'var(--mm-rule)',
                        fontWeight: top ? 700 : 400,
                      }}
                      onClick={() => {
                        if (top) {
                          soundEngine.playWireAlignment(top.alignment);
                          onSelectEdge(top.idx);
                        }
                      }}
                      title={
                        top
                          ? `${top.from.node}.${top.from.port} → ${top.to.node}.${top.to.port} (${top.shape_hint || top.alignment})`
                          : 'No declared wire'
                      }
                    >
                      {top ? (
                        <span>
                          {glyphFor(top.alignment)}
                          {entries.length > 1 ? `(${entries.length})` : ''}
                        </span>
                      ) : (
                        '·'
                      )}
                    </td>
                  );
                })}
              </tr>
            ))}
          </tbody>
        </table>
      </div>
    </div>
  );
};
