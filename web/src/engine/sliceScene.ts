/**
 * Exact port of CLI/TUI 3D schematic model scene logic:
 * - model-maven-tui/src/graph/appearance.rs (SliceStyle, Material, grain density & spacing, texture cues)
 * - model-maven-tui/src/graph.rs (hop_range, hop_progress, HOP_PERIOD = 2.6)
 * - model-maven-tui/src/graph/tensor.rs (Alignment: Match | Features | Mismatch | Unknown)
 * - model-maven-tui/src/graph/axes.rs (Orthographic Last-Axis Ruler Comparison)
 */

import type { Lang, WorkbenchStyle } from '../i18n';

export const HOP_PERIOD = 2.6;
export const PERSPECTIVE_STRENGTH = 0.05;

export type AlignmentKind = 'match' | 'features' | 'mismatch' | 'unknown';

export interface SliceMaterialSpec {
  count: number;
  fill: number;
  footprint: [number, number]; // [width, depth]
  rgb: [number, number, number];
  grainSpacing: number;
  grainDensity: number;
  grainSize: number;
  cue: { zh: string; zh_tw: string; en: string };
}

const DEFAULT_SLICE: SliceMaterialSpec = {
  count: 3,
  fill: 0.28,
  footprint: [1.0, 0.8],
  rgb: [115, 157, 184],
  grainSpacing: 0.6,
  grainDensity: 2,
  grainSize: 0.075,
  cue: {
    zh: '标准层切片颗粒',
    zh_tw: '標準層切片顆粒',
    en: 'Standard slice grain',
  },
};

export function sliceStyleForModule(rawKind: string, wbStyle: WorkbenchStyle = 'default'): SliceMaterialSpec {
  const baseName = rawKind.split(/[:.]/).pop() || rawKind;
  let spec: SliceMaterialSpec;

  switch (baseName) {
    case 'Embedding':
    case 'EmbeddingBag':
      spec = {
        count: 4,
        fill: 0.26,
        footprint: [0.9, 0.75],
        rgb: [113, 191, 161],
        grainSpacing: 0.44,
        grainDensity: 4,
        grainSize: 0.075,
        cue: { zh: '密集盲文颗粒', zh_tw: '密集盲文顆粒', en: 'Dense Braille grain' },
      };
      break;
    case 'Attention':
    case 'MultiheadAttention':
      spec = {
        count: 3,
        fill: 0.24,
        footprint: [1.08, 0.88],
        rgb: [154, 157, 212],
        grainSpacing: 0.78,
        grainDensity: 1,
        grainSize: 0.075,
        cue: { zh: '稀疏盲文颗粒', zh_tw: '稀疏盲文顆粒', en: 'Sparse Braille grain' },
      };
      break;
    case 'Linear':
    case 'Bilinear':
      spec = {
        count: 3,
        fill: 0.26,
        footprint: [1.0, 0.76],
        rgb: [111, 177, 199],
        grainSpacing: 0.58,
        grainDensity: 3,
        grainSize: 0.075,
        cue: { zh: '中等盲文颗粒', zh_tw: '中等盲文顆粒', en: 'Medium Braille grain' },
      };
      break;
    case 'Add':
    case 'add':
    case 'Add + Linear':
      spec = {
        count: 3,
        fill: 0.3,
        footprint: [0.82, 0.7],
        rgb: [193, 159, 126],
        grainSpacing: 0.98,
        grainDensity: 2,
        grainSize: 0.075,
        cue: { zh: '疏朗盲文颗粒', zh_tw: '疏朗盲文顆粒', en: 'Open Braille grain' },
      };
      break;
    case 'TransformerBlock':
    case 'TransformerEncoderLayer':
      spec = {
        count: 4,
        fill: 0.25,
        footprint: [1.02, 0.74],
        rgb: [127, 159, 204],
        grainSpacing: 0.38,
        grainDensity: 5,
        grainSize: 0.08,
        cue: { zh: '高密度盲文颗粒', zh_tw: '高密度盲文顆粒', en: 'Very dense Braille grain' },
      };
      break;
    case 'LayerNorm':
    case 'RMSNorm':
    case 'BatchNorm2d':
      spec = {
        count: 2,
        fill: 0.32,
        footprint: [0.88, 0.72],
        rgb: [132, 196, 178],
        grainSpacing: 0.65,
        grainDensity: 2,
        grainSize: 0.07,
        cue: { zh: '归一化层细纹颗粒', zh_tw: '歸一化層細紋顆粒', en: 'Norm fine grain' },
      };
      break;
    case 'input':
    case 'INPUT':
      spec = {
        count: 2,
        fill: 0.34,
        footprint: [0.78, 0.68],
        rgb: [126, 224, 182],
        grainSpacing: 0.52,
        grainDensity: 3,
        grainSize: 0.07,
        cue: { zh: '张量入口源颗粒', zh_tw: '張量入口源顆粒', en: 'Source tensor grain' },
      };
      break;
    case 'output':
    case 'OUTPUT':
      spec = {
        count: 2,
        fill: 0.34,
        footprint: [0.78, 0.68],
        rgb: [168, 214, 155],
        grainSpacing: 0.52,
        grainDensity: 3,
        grainSize: 0.07,
        cue: { zh: '预测出口汇颗粒', zh_tw: '預測出口匯顆粒', en: 'Sink output grain' },
      };
      break;
    default:
      spec = { ...DEFAULT_SLICE, rgb: [...DEFAULT_SLICE.rgb] as [number, number, number] };
  }

  if (wbStyle === 'compact') {
    return {
      ...spec,
      grainSpacing: spec.grainSpacing * 1.8,
      grainSize: spec.grainSize * 0.68,
    };
  }
  if (wbStyle === 'story') {
    return {
      ...spec,
      grainSpacing: spec.grainSpacing * 0.82,
      rgb: spec.rgb.map((v) => Math.min(255, v + 22)) as [number, number, number],
    };
  }
  return spec;
}

export function estimateParameterCount(factory: string, params?: Record<string, any>): number {
  if (!params) return 0;
  if (typeof params.parameter_count === 'number') return params.parameter_count;
  const base = factory.split(/[:.]/).pop() || factory;
  if (base === 'Linear' && typeof params.in_features === 'number' && typeof params.out_features === 'number') {
    const bias = params.bias === false ? 0 : params.out_features;
    return params.in_features * params.out_features + bias;
  }
  if (base === 'Embedding' && typeof params.num_embeddings === 'number' && typeof params.embedding_dim === 'number') {
    return params.num_embeddings * params.embedding_dim;
  }
  if (base === 'LayerNorm' && typeof params.normalized_shape === 'number') {
    return params.normalized_shape * 2;
  }
  if (base === 'MultiheadAttention' && typeof params.embed_dim === 'number') {
    const d = params.embed_dim;
    return 4 * (d * d + d);
  }
  return 0;
}

/**
 * Exact port of graph.rs::hop_range and hop_progress
 */
export function computeHopRange(paramCount: number): number {
  if (!paramCount || paramCount <= 0) return 1.1;
  return 0.35 + 1.85 / (1.0 + Math.sqrt(paramCount / 65536.0));
}

export function computeHopProgress(seconds: number, operatorOrdinal: number): number {
  const phaseRaw = seconds / HOP_PERIOD + ((operatorOrdinal * 131) % 997) * 0.381966;
  const phase = phaseRaw - Math.floor(phaseRaw);
  const arc = Math.min(1.0, phase * 1.5);
  const s = Math.sin(arc * Math.PI);
  return s * s;
}

/**
 * Deterministic surface grain points matching solid.rs::Cuboid::grain
 */
export interface GrainParticle {
  u: number; // [-1, 1] across X
  v: number; // [-1, 1] across Z
  bright: boolean;
}

export function generateSliceGrain(
  halfX: number,
  halfZ: number,
  material: SliceMaterialSpec,
  operatorSeed: number,
  sliceOrdinal: number,
): GrainParticle[] {
  const columns = Math.max(2, Math.min(26, Math.floor((halfX * 2.0) / material.grainSpacing)));
  const rows = Math.max(2, Math.min(18, Math.floor((halfZ * 2.0) / material.grainSpacing)));
  const seed = (Math.imul(operatorSeed, 73) ^ Math.imul(sliceOrdinal + 1, 88493)) >>> 0;
  const out: GrainParticle[] = [];
  for (let r = 0; r < rows; r++) {
    for (let c = 0; c < columns; c++) {
      const mixed = Math.imul((c * 1031 + r * 1543 + ((seed << 7) | (seed >>> 25))) >>> 0, 2654435761) >>> 0;
      const value = mixed >>> 28;
      if (value > 8) continue;
      const u = ((c + 0.5) / columns) * 2.0 - 1.0;
      const v = ((r + 0.5) / rows) * 2.0 - 1.0;
      out.push({
        u,
        v,
        bright: value < material.grainDensity,
      });
    }
  }
  return out;
}

export interface PortShapeInfo {
  dims: Array<number | null> | null;
  lastAxis: number | null;
  openLeading: boolean;
  label: string;
}

export function inferNodeShapes(
  kind: string,
  factory?: string,
  params?: Record<string, any>,
): { input: PortShapeInfo; output: PortShapeInfo } {
  const base = (factory || kind).split(/[:.]/).pop() || kind;
  if (base === 'Linear' && params) {
    const inf = typeof params.in_features === 'number' ? params.in_features : null;
    const outf = typeof params.out_features === 'number' ? params.out_features : null;
    return {
      input: { dims: [null, inf], lastAxis: inf, openLeading: true, label: inf ? `[*, ${inf}]` : '[*]' },
      output: { dims: [null, outf], lastAxis: outf, openLeading: true, label: outf ? `[*, ${outf}]` : '[*]' },
    };
  }
  if (base === 'Embedding' && params) {
    const dim = typeof params.embedding_dim === 'number' ? params.embedding_dim : null;
    return {
      input: { dims: [null, null], lastAxis: null, openLeading: true, label: '[B, L]' },
      output: { dims: [null, null, dim], lastAxis: dim, openLeading: true, label: dim ? `[B, L, ${dim}]` : '[B, L, D]' },
    };
  }
  if ((base === 'LayerNorm' || base === 'RMSNorm') && params) {
    const ns = typeof params.normalized_shape === 'number' ? params.normalized_shape : null;
    return {
      input: { dims: [null, ns], lastAxis: ns, openLeading: true, label: ns ? `[*, ${ns}]` : '[*]' },
      output: { dims: [null, ns], lastAxis: ns, openLeading: true, label: ns ? `[*, ${ns}]` : '[*]' },
    };
  }
  if ((base === 'MultiheadAttention' || base === 'Attention' || base === 'TransformerEncoderLayer') && params) {
    const d = typeof params.embed_dim === 'number' ? params.embed_dim : typeof params.d_model === 'number' ? params.d_model : null;
    return {
      input: { dims: [null, null, d], lastAxis: d, openLeading: true, label: d ? `[B, L, ${d}]` : '[B, L, D]' },
      output: { dims: [null, null, d], lastAxis: d, openLeading: true, label: d ? `[B, L, ${d}]` : '[B, L, D]' },
    };
  }
  return {
    input: { dims: null, lastAxis: null, openLeading: true, label: 'auto' },
    output: { dims: null, lastAxis: null, openLeading: true, label: 'auto' },
  };
}

export function compareAlignment(
  outShape: PortShapeInfo,
  inShape: PortShapeInfo,
  explicitMismatch?: boolean,
): AlignmentKind {
  if (explicitMismatch) return 'mismatch';
  if (outShape.lastAxis !== null && inShape.lastAxis !== null) {
    if (outShape.lastAxis !== inShape.lastAxis) return 'mismatch';
    if (
      outShape.dims &&
      inShape.dims &&
      outShape.dims.length === inShape.dims.length &&
      outShape.dims.every((d) => d !== null)
    ) {
      return 'match';
    }
    return 'features';
  }
  return 'unknown';
}

export function alignmentColor(alignment: AlignmentKind, theme: 'dark' | 'light' = 'dark'): string {
  if (theme === 'light') {
    switch (alignment) {
      case 'match':
        return '#06634c';
      case 'features':
        return '#1d5d90';
      case 'mismatch':
        return '#b91c1c';
      default:
        return '#52685f';
    }
  }
  switch (alignment) {
    case 'match':
      return '#7ee0b6';
    case 'features':
      return '#78b9eb';
    case 'mismatch':
      return '#ff7b6b';
    default:
      return '#7f998e';
  }
}

export function textureCueText(material: SliceMaterialSpec, lang: Lang): string {
  return material.cue[lang];
}
