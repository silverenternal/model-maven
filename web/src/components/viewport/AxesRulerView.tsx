/**
 * Port of model-maven-tui/src/graph/axes.rs:
 * Shared-ruler orthographic comparison of measured/declared last tensor axes,
 * preserving open leading batch corners vs closed fixed dimensions.
 */

import React, { useMemo, useState } from 'react';
import { Ruler, ZoomIn, ZoomOut } from 'lucide-react';
import {
  alignmentColor,
  compareAlignment,
  inferNodeShapes,
} from '../../engine/sliceScene';
import type { MatrixGraphInput } from './MatrixView';

interface Props {
  spec: MatrixGraphInput;
  theme: 'dark' | 'light';
  selectedEdgeIndex: number | null;
  onSelectEdge: (idx: number) => void;
}

export const AxesRulerView: React.FC<Props> = ({
  spec,
  theme,
  selectedEdgeIndex,
  onSelectEdge,
}) => {
  const [zoom, setZoom] = useState(10); // matches axes.rs zoom 1..15 (default 10)

  const defMap = useMemo(
    () => new Map(spec.definitions.map((d) => [d.id, d])),
    [spec.definitions],
  );

  const comparisons = useMemo(() => {
    return spec.edges.map((edge, idx) => {
      const srcNode = spec.nodes.find((n) => n.id === edge.from.node);
      const dstNode = spec.nodes.find((n) => n.id === edge.to.node);
      const srcDef = srcNode?.definition ? defMap.get(srcNode.definition) : undefined;
      const dstDef = dstNode?.definition ? defMap.get(dstNode.definition) : undefined;

      const srcShape = inferNodeShapes(srcNode?.kind || 'call', srcDef?.factory, srcDef?.params).output;
      const dstShape = inferNodeShapes(dstNode?.kind || 'call', dstDef?.factory, dstDef?.params).input;
      const alignment = compareAlignment(srcShape, dstShape, edge.mismatch);

      return {
        idx,
        edge,
        srcShape,
        dstShape,
        alignment,
      };
    });
  }, [spec, defMap]);

  const active =
    comparisons.find((c) => c.idx === selectedEdgeIndex) ||
    comparisons.find((c) => c.alignment === 'mismatch') ||
    comparisons[0];

  const renderOrthographicSvg = (item: (typeof comparisons)[number]) => {
    const a = item.srcShape.lastAxis;
    const b = item.dstShape.lastAxis;
    const maxDim = Math.max(a || 0, b || 0, 1);
    const left = 128;
    const maxSpan = 420 * (zoom / 10);
    const widthA = a !== null ? Math.max(18, (a / maxDim) * maxSpan) : null;
    const widthB = b !== null ? Math.max(18, (b / maxDim) * maxSpan) : null;
    const farGuide =
      widthA !== null && widthB !== null && Math.abs(widthA - widthB) > 2
        ? left + Math.max(widthA, widthB)
        : null;

    const strokeA = alignmentColor(
      a !== null && b !== null && a > b ? 'mismatch' : item.alignment,
      theme,
    );
    const strokeB = alignmentColor(
      a !== null && b !== null && b > a ? 'mismatch' : item.alignment,
      theme,
    );

    const renderBracket = (
      y: number,
      w: number | null,
      openLeading: boolean,
      stroke: string,
      dimText: string,
    ) => {
      const h = 26;
      if (w === null) {
        return (
          <g>
            <polyline
              points={`${left + 12},${y - 9} ${left},${y} ${left + 12},${y + 9}`}
              fill="none"
              stroke="var(--mm-secondary)"
              strokeWidth={2}
            />
            <line
              x1={left + 20}
              y1={y}
              x2={left + 84}
              y2={y}
              stroke="var(--mm-secondary)"
              strokeWidth={2}
              strokeDasharray="6 6"
            />
            <text x={left + 94} y={y + 4} fill="var(--mm-secondary)" fontSize={12}>
              {dimText} (dynamic / unmeasured)
            </text>
          </g>
        );
      }

      const right = left + w;
      const top = y - h / 2;
      const bottom = y + h / 2;
      const corner = Math.min(22, w * 0.18);

      return (
        <g>
          <rect
            x={left}
            y={top}
            width={w}
            height={h}
            fill={stroke}
            fillOpacity={0.14}
          />
          {/* Left, bottom, right solid ruler walls (exact axes.rs convention) */}
          <polyline
            points={`${left},${top} ${left},${bottom} ${right},${bottom} ${right},${top}`}
            fill="none"
            stroke={stroke}
            strokeWidth={2.2}
          />
          {/* Open top corners indicate leading dynamic batch axis [*, D] */}
          {openLeading ? (
            <>
              <line x1={left} y1={top} x2={left + corner} y2={top} stroke={stroke} strokeWidth={2.2} />
              <line x1={right - corner} y1={top} x2={right} y2={top} stroke={stroke} strokeWidth={2.2} />
            </>
          ) : (
            <line x1={left} y1={top} x2={right} y2={top} stroke={stroke} strokeWidth={2.2} />
          )}
          <text x={right + 10} y={y + 4} fill={stroke} fontSize={12.5} fontWeight={700}>
            {dimText}
          </text>
        </g>
      );
    };

    return (
      <svg
        viewBox="0 0 680 165"
        style={{
          width: '100%',
          maxHeight: 190,
          background: 'var(--mm-code-bg)',
          border: '1px solid var(--mm-rule)',
          borderRadius: 8,
        }}
      >
        {/* Shared origin guide */}
        <line
          x1={left}
          y1={18}
          x2={left}
          y2={146}
          stroke="var(--mm-rule)"
          strokeWidth={1.5}
          strokeDasharray="4 4"
        />
        {farGuide !== null && (
          <line
            x1={farGuide}
            y1={18}
            x2={farGuide}
            y2={146}
            stroke="var(--mm-error)"
            strokeWidth={1.5}
            strokeDasharray="4 4"
          />
        )}

        <text x={14} y={56} fill="var(--mm-text)" fontSize={12} fontWeight={600}>
          Outlet · {item.edge.from.port}
        </text>
        {renderBracket(
          52,
          widthA,
          item.srcShape.openLeading,
          strokeA,
          a !== null ? `${a} (${item.srcShape.label})` : item.srcShape.label,
        )}

        <text x={14} y={118} fill="var(--mm-text)" fontSize={12} fontWeight={600}>
          Inlet · {item.edge.to.port}
        </text>
        {renderBracket(
          114,
          widthB,
          item.dstShape.openLeading,
          strokeB,
          b !== null ? `${b} (${item.dstShape.label})` : item.dstShape.label,
        )}
      </svg>
    );
  };

  return (
    <div className="mm-matrix-wrap t-panel-enter">
      <div
        style={{
          display: 'flex',
          alignItems: 'center',
          justifyContent: 'space-between',
          marginBottom: 12,
          flexWrap: 'wrap',
          gap: 10,
        }}
      >
        <div style={{ display: 'flex', alignItems: 'center', gap: 8 }}>
          <Ruler size={15} style={{ color: 'var(--mm-accent)' }} />
          <strong>Orthographic Tensor Port Axis Ruler (axes.rs)</strong>
        </div>
        <div style={{ display: 'flex', alignItems: 'center', gap: 6 }}>
          <button
            type="button"
            className="mm-btn"
            onClick={() => setZoom((z) => Math.max(4, z - 2))}
          >
            <ZoomOut size={13} />
          </button>
          <span className="mm-pill mm-mono">Scale {zoom * 10}%</span>
          <button
            type="button"
            className="mm-btn"
            onClick={() => setZoom((z) => Math.min(14, z + 2))}
          >
            <ZoomIn size={13} />
          </button>
        </div>
      </div>

      {active && (
        <div className="mm-card" style={{ marginBottom: 14 }}>
          <div className="mm-card-header">
            <span className="mm-mono" style={{ fontWeight: 700 }}>
              {active.edge.from.node}.{active.edge.from.port} → {active.edge.to.node}.{active.edge.to.port}
            </span>
            <span
              className={`mm-pill ${
                active.alignment === 'mismatch'
                  ? 'mm-pill-err'
                  : active.alignment === 'match' || active.alignment === 'features'
                    ? 'mm-pill-ok'
                    : ''
              }`}
            >
              {active.alignment.toUpperCase()}
            </span>
          </div>
          {renderOrthographicSvg(active)}
          <div style={{ fontSize: 11.5, color: 'var(--mm-secondary)', marginTop: 8 }}>
            开放上边框角标代表未固定的批次/序列前导轴 <code>[*, D]</code>；共享虚线标尺严格按真实维度线性缩放。
          </div>
        </div>
      )}

      <div className="mm-card">
        <div className="mm-card-header">
          <h4 className="mm-card-title">全部张量交接端口对 (All Declared Handoffs)</h4>
        </div>
        <table className="mm-table mm-mono">
          <thead>
            <tr>
              <th>#</th>
              <th>Source Outlet</th>
              <th>Output Shape</th>
              <th>Target Inlet</th>
              <th>Input Shape</th>
              <th>Alignment</th>
            </tr>
          </thead>
          <tbody>
            {comparisons.map((c) => (
              <tr
                key={c.idx}
                style={{
                  cursor: 'pointer',
                  background: c.idx === active?.idx ? 'var(--mm-active)' : undefined,
                }}
                onClick={() => onSelectEdge(c.idx)}
              >
                <td>{c.idx + 1}</td>
                <td>
                  {c.edge.from.node}.{c.edge.from.port}
                </td>
                <td>{c.srcShape.label}</td>
                <td>
                  {c.edge.to.node}.{c.edge.to.port}
                </td>
                <td>{c.dstShape.label}</td>
                <td>
                  <span
                    className={`mm-pill ${
                      c.alignment === 'mismatch'
                        ? 'mm-pill-err'
                        : c.alignment === 'features' || c.alignment === 'match'
                          ? 'mm-pill-ok'
                          : ''
                    }`}
                  >
                    {c.edge.shape_hint || c.alignment}
                  </span>
                </td>
              </tr>
            ))}
          </tbody>
        </table>
      </div>
    </div>
  );
};
