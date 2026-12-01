/**
 * Exact mathematical port of model-maven-tui/src/penrose.rs:
 * - Dual half-cosine speed ramps across 120-degree arcs (SECONDS_PER_ARC = 2.2, ACCELERATION_FRACTION = 0.382)
 * - Breath zoom & rim/shine wave (BREATH_SECONDS = 5.5, BREATH_DEPTH = 0.10)
 * - 3 cyclic impossible Penrose tribar faces on triangular lattice
 * - Optical ink centroid compensation (optical_shift)
 * - 4x4 Bayer ordered dithering + Unicode 0x2800 Braille supersampled rasterizer
 */

export const TAU = Math.PI * 2;
export const SECONDS_PER_ARC = 2.2;
export const ACCELERATION_FRACTION = 0.382;
export const BREATH_SECONDS = 5.5;
export const BREATH_DEPTH = 0.10;
export const OPENING_ANGLE = TAU / 30.0;

const DOTS: number[][] = [
  [1, 8],
  [2, 16],
  [4, 32],
  [64, 128],
];

export const BAYER_4X4: number[][] = [
  [0, 8, 2, 10],
  [12, 4, 14, 6],
  [3, 11, 1, 9],
  [15, 7, 13, 5],
];

const DENSITY = [16, 10, 6] as const;

export interface Point2D {
  x: number;
  y: number;
}

export interface PenrosePose {
  angle: number;
  zoom: number;
  glow: number;
}

export function penroseRotationAngle(seconds: number): number {
  const SPEED_VARIATION = 0.5;
  const arcs = ((seconds / SECONDS_PER_ARC) % 3 + 3) % 3;
  const phase = arcs - Math.floor(arcs);
  const slowDown = 1.0 - ACCELERATION_FRACTION;
  const offset =
    phase < ACCELERATION_FRACTION
      ? -ACCELERATION_FRACTION * Math.sin((Math.PI * phase) / ACCELERATION_FRACTION)
      : slowDown * Math.sin((Math.PI * (phase - ACCELERATION_FRACTION)) / slowDown);
  return (TAU / 3.0) * (arcs + (SPEED_VARIATION * offset) / Math.PI);
}

export function computePenrosePose(seconds: number, motion = true): PenrosePose {
  if (!motion) {
    return { angle: OPENING_ANGLE, zoom: 1.0, glow: 0.35 };
  }
  const wave = Math.cos((TAU * (seconds % BREATH_SECONDS)) / BREATH_SECONDS);
  return {
    angle: OPENING_ANGLE + penroseRotationAngle(seconds),
    zoom: 1.0 + BREATH_DEPTH * wave,
    glow: (1.0 + wave) * 0.5,
  };
}

function turn(p: Point2D, sin: number, cos: number): Point2D {
  return {
    x: p.x * cos - p.y * sin,
    y: p.x * sin + p.y * cos,
  };
}

export function penroseFaces(angle: number): [Point2D[], Point2D[], Point2D[]] {
  const sqrt3Half = Math.sqrt(3) * 0.5;
  const lattice = (x: number, y: number): Point2D => ({
    x: x * 0.5,
    y: (y - 4.0) * sqrt3Half,
  });
  const baseFace: Point2D[] = [
    lattice(-1.0, 2.0),
    lattice(0.0, 3.0),
    lattice(-2.5, 5.5),
    lattice(6.5, 5.5),
    lattice(5.5, 6.5),
    lattice(-5.5, 6.5),
  ];
  return [0, 1, 2].map((idx) => {
    const a = angle + (idx * TAU) / 3.0;
    const s = Math.sin(a);
    const c = Math.cos(a);
    return baseFace.map((pt) => turn(pt, s, c));
  }) as [Point2D[], Point2D[], Point2D[]];
}

function contains(polygon: Point2D[], pt: Point2D): boolean {
  let inside = false;
  for (let i = 0; i < polygon.length; i++) {
    const start = polygon[i];
    const end = polygon[(i + 1) % polygon.length];
    if (
      start.y > pt.y !== end.y > pt.y &&
      pt.x < start.x + ((pt.y - start.y) * (end.x - start.x)) / (end.y - start.y)
    ) {
      inside = !inside;
    }
  }
  return inside;
}

function withinSegment(start: Point2D, end: Point2D, pt: Point2D, radius: number): boolean {
  const dx = end.x - start.x;
  const dy = end.y - start.y;
  const invLen2 = 1.0 / Math.max(1e-9, dx * dx + dy * dy);
  const px = pt.x - start.x;
  const py = pt.y - start.y;
  const along = Math.min(1, Math.max(0, (px * dx + py * dy) * invLen2));
  const ox = px - along * dx;
  const oy = py - along * dy;
  return ox * ox + oy * oy < radius * radius;
}

export function opticalShift(polygons: [Point2D[], Point2D[], Point2D[]], scale: number): Point2D {
  let x = 0;
  let y = 0;
  let weightedArea = 0;
  for (let f = 0; f < 3; f++) {
    const poly = polygons[f];
    const density = DENSITY[f];
    for (let i = 0; i < poly.length; i++) {
      const a = poly[i];
      const b = poly[(i + 1) % poly.length];
      const w = density * (a.x * b.y - b.x * a.y);
      x += (a.x + b.x) * w;
      y += (a.y + b.y) * w;
      weightedArea += w;
    }
  }
  const ink = { x: x / (3.0 * weightedArea), y: y / (3.0 * weightedArea) };
  const gain = Math.min(scale * 0.55, 1.25 / Math.max(1e-6, Math.hypot(ink.x, ink.y)));
  return { x: ink.x * gain, y: ink.y * gain };
}

export interface BrailleLineSpan {
  text: string;
  face: number;
  tone: 'base' | 'rim' | 'shine';
}

/**
 * Rasterizes the rotating Penrose tribar into authentic Braille cells
 * matching model-maven-tui/src/penrose.rs.
 */
export function rasterizePenroseBraille(
  cols: number,
  rows: number,
  seconds: number,
  motion = true,
): BrailleLineSpan[][] {
  const dotAspect = 1.0;
  const pose = computePenrosePose(seconds, motion);
  const polygons = penroseFaces(pose.angle);
  const halfW = cols * dotAspect;
  const halfH = rows * 2;
  const viewportRadius = Math.min(cols * dotAspect, 2 * rows) - 1.5;
  const scale = (viewportRadius * pose.zoom) / (3.5 * (1.0 + BREATH_DEPTH));
  const shift = opticalShift(polygons, scale);
  const centerX = halfW - shift.x;
  const centerY = halfH - shift.y;
  const offsetY = 0.25 / scale;
  const offsetX = offsetY * dotAspect;
  const ridgeWidth = 0.78 / scale;
  const lightWidth = (pose.glow * 5.6) / scale;
  const shineWidth = (pose.glow * pose.glow * 2.5) / scale;

  const lines: BrailleLineSpan[][] = [];
  for (let row = 0; row < rows; row++) {
    const rowSpans: BrailleLineSpan[] = [];
    for (let col = 0; col < cols; col++) {
      let dots = 0;
      const hits = [0, 0, 0];
      for (let dy = 0; dy < 4; dy++) {
        for (let dx = 0; dx < 2; dx++) {
          const bit = DOTS[dy][dx];
          const pt = {
            x: ((col * 2 + dx + 0.5) * dotAspect - centerX) / scale,
            y: (row * 4 + dy + 0.5 - centerY) / scale,
          };
          const coverage = [0, 0, 0];
          for (const sy of [pt.y - offsetY, pt.y + offsetY]) {
            for (const sx of [pt.x - offsetX, pt.x + offsetX]) {
              const fIdx = polygons.findIndex((poly) => contains(poly, { x: sx, y: sy }));
              if (fIdx >= 0) coverage[fIdx] += 1;
            }
          }
          const rank = BAYER_4X4[dy][(col * 2 + dx) % 4];
          let ink = 0;
          for (let f = 0; f < 3; f++) {
            if (coverage[f] === 0) continue;
            let density: number = DENSITY[f];
            const prevFace = (f + 2) % 3;
            if (withinSegment(polygons[f][0], polygons[f][1], pt, ridgeWidth)) {
              density = f < 2 ? Math.min(16, density + 4) : 3;
            } else if (withinSegment(polygons[prevFace][0], polygons[prevFace][1], pt, ridgeWidth)) {
              density = f === 0 ? 16 : density - 3;
            } else if (
              f === 2 &&
              (withinSegment(polygons[f][3], polygons[f][4], pt, ridgeWidth) ||
                withinSegment(polygons[f][4], polygons[f][5], pt, ridgeWidth))
            ) {
              density = 12;
            }
            if (rank < density) {
              ink += coverage[f];
              hits[f] += coverage[f];
            }
          }
          if (ink >= 2) dots |= bit;
        }
      }

      const glyph = dots === 0 ? ' ' : String.fromCodePoint(0x2800 + dots);
      let face = 0;
      if (dots !== 0) {
        if (hits[1] > hits[face]) face = 1;
        if (hits[2] > hits[face]) face = 2;
      }
      let tone: 'base' | 'rim' | 'shine' = 'base';
      if (dots !== 0 && pose.glow > 0) {
        const center = {
          x: ((col * 2 + 1) * dotAspect - centerX) / scale,
          y: (row * 4 + 2 - centerY) / scale,
        };
        const poly = polygons[face];
        if (
          withinSegment(poly[3], poly[4], center, shineWidth) ||
          withinSegment(poly[4], poly[5], center, shineWidth)
        ) {
          tone = 'shine';
        } else if (
          withinSegment(poly[3], poly[4], center, lightWidth) ||
          withinSegment(poly[4], poly[5], center, lightWidth)
        ) {
          tone = 'rim';
        }
      }
      const prev = rowSpans[rowSpans.length - 1];
      if (prev && prev.face === face && prev.tone === tone) {
        prev.text += glyph;
      } else {
        rowSpans.push({ text: glyph, face, tone });
      }
    }
    lines.push(rowSpans);
  }
  return lines;
}
