import React, { useEffect, useMemo, useRef, useState } from 'react';
import * as THREE from 'three';
import dagre from '@dagrejs/dagre';
import {
  RotateCcw,
  ZoomIn,
  ZoomOut,
  Compass,
  Expand,
} from 'lucide-react';
import type { Lang, WorkbenchStyle } from '../../i18n';
import {
  alignmentColor,
  compareAlignment,
  computeHopProgress,
  computeHopRange,
  estimateParameterCount,
  generateSliceGrain,
  inferNodeShapes,
  sliceStyleForModule,
  textureCueText,
  type AlignmentKind,
} from '../../engine/sliceScene';
import {
  computeSliceExplosionOffset,
  stepAnatomySpring,
  type SpringState,
} from '../../engine/anatomyPhysics';
import { createTuiPostPass } from '../../engine/tuiShader';
import { soundEngine } from '../../engine/soundEngine';
import type { MatrixGraphInput } from './MatrixView';

interface Props {
  spec: MatrixGraphInput;
  lang: Lang;
  theme: 'dark' | 'light';
  wbStyle: WorkbenchStyle;
  motionEnabled: boolean;
  retroShader: boolean;
  explodeTarget: number; // 0.0 .. 1.0
  wireGapScale?: number; // 0.35 .. 2.0, default 1.0
  direction: 'LR' | 'TB';
  selectedNodeId: string | null;
  selectedEdgeIndex: number | null;
  onSelectNode: (nodeId: string | null) => void;
  onSelectEdge: (edgeIdx: number | null) => void;
  onToggleExplode: () => void;
}

function makeTextBadgeTexture(
  title: string,
  subtitle: string,
  fault: boolean,
  isSelected: boolean,
  isLight: boolean,
): THREE.CanvasTexture {
  const canvas = document.createElement('canvas');
  canvas.width = 384;
  canvas.height = 108;
  const ctx = canvas.getContext('2d')!;
  ctx.clearRect(0, 0, canvas.width, canvas.height);

  const bg = fault
    ? 'rgba(68, 18, 18, 0.92)'
    : isLight
      ? 'rgba(255, 255, 255, 0.92)'
      : 'rgba(17, 26, 24, 0.90)';
  const border = fault
    ? '#ff7b6b'
    : isSelected
      ? isLight
        ? '#06634c'
        : '#7ee0b6'
      : isLight
        ? '#9db5aa'
        : '#354f48';

  ctx.fillStyle = bg;
  ctx.strokeStyle = border;
  ctx.lineWidth = isSelected || fault ? 4 : 2.5;
  ctx.beginPath();
  ctx.roundRect(6, 6, canvas.width - 12, canvas.height - 12, 14);
  ctx.fill();
  ctx.stroke();

  ctx.font = 'bold 26px Consolas, "Cascadia Mono", monospace';
  ctx.fillStyle = fault ? '#ff9e91' : isLight ? '#12201c' : '#e4f1ec';
  ctx.fillText(title.slice(0, 22), 20, 46);

  ctx.font = '20px Consolas, "Cascadia Mono", monospace';
  ctx.fillStyle = fault ? '#fecaca' : isLight ? '#3f5a50' : '#8fb0a3';
  ctx.fillText(subtitle.slice(0, 28), 20, 80);

  const tex = new THREE.CanvasTexture(canvas);
  tex.needsUpdate = true;
  return tex;
}

export const Network3DCanvas: React.FC<Props> = ({
  spec,
  lang,
  theme,
  wbStyle,
  motionEnabled,
  retroShader,
  explodeTarget,
  wireGapScale = 1.0,
  direction,
  selectedNodeId,
  selectedEdgeIndex,
  onSelectNode,
  onSelectEdge,
  onToggleExplode,
}) => {
  const mountRef = useRef<HTMLDivElement | null>(null);
  const cameraStateRef = useRef({
    yaw: 0.56, // Exact default from model-maven-tui/src/graph/solid.rs
    pitch: 0.52,
    zoom: 1.0,
    panX: 0,
    panY: 0,
  });
  const springRef = useRef<SpringState>({ value: explodeTarget, velocity: 0 });
  const targetExplodeRef = useRef(explodeTarget);
  targetExplodeRef.current = explodeTarget;

  const [hudCameraText, setHudCameraText] = useState('yaw 0.56 · pitch 0.52 · zoom 100%');

  const MIN_ZOOM = 0.18;
  const MAX_ZOOM = 4.5;

  const sceneData = useMemo(() => {
    const clampedGap = Math.max(0.3, Math.min(2.5, wireGapScale));
    const defMap = new Map(spec.definitions.map((d) => [d.id, d]));

    // Precompute module 3D footprints so Dagre ranks reflect actual 3D cuboid sizes
    // (100 Dagre units = 1.0 world unit -> ranksep/nodesep directly control visible wire gap)
    const nodeMeta = spec.nodes.map((n, idx) => {
      const def = n.definition ? defMap.get(n.definition) : undefined;
      const rawKind = def?.factory || n.kind;
      const sliceStyle = sliceStyleForModule(rawKind, wbStyle);
      const slabW = sliceStyle.footprint[0] * 1.68;
      const slabD = sliceStyle.footprint[1] * 1.48;
      return { n, idx, def, rawKind, sliceStyle, slabW, slabD };
    });

    const g = new dagre.graphlib.Graph();
    g.setDefaultEdgeLabel(() => ({}));
    g.setGraph({
      rankdir: direction,
      nodesep: Math.round(78 * Math.max(0.55, clampedGap)),
      ranksep: Math.round(74 * clampedGap),
    });
    nodeMeta.forEach(({ n, slabW, slabD }) =>
      g.setNode(n.id, {
        width: Math.round(slabW * 100),
        height: Math.round(slabD * 100),
      }),
    );
    spec.edges.forEach((e) => g.setEdge(e.from.node, e.to.node));
    dagre.layout(g);

    const scaleFactor = 0.01;
    let minX = Infinity;
    let maxX = -Infinity;
    let minZ = Infinity;
    let maxZ = -Infinity;
    nodeMeta.forEach(({ n, idx, slabW, slabD }) => {
      const p = g.node(n.id) || { x: idx * 220, y: 0 };
      const wx = p.x * scaleFactor;
      const wz = p.y * scaleFactor;
      minX = Math.min(minX, wx - slabW * 0.5);
      maxX = Math.max(maxX, wx + slabW * 0.5);
      minZ = Math.min(minZ, wz - slabD * 0.5);
      maxZ = Math.max(maxZ, wz + slabD * 0.5);
    });
    const cx = Number.isFinite(minX) ? (minX + maxX) * 0.5 : 0;
    const cz = Number.isFinite(minZ) ? (minZ + maxZ) * 0.5 : 0;
    const worldSpanX = Number.isFinite(minX) ? Math.max(4, maxX - minX + 2.4) : 12;
    const worldSpanZ = Number.isFinite(minZ) ? Math.max(4, maxZ - minZ + 2.4) : 8;
    const fitRadius = Math.max(19, Math.hypot(worldSpanX * 0.78, worldSpanZ * 0.96) * 1.92);

    const faultNodeSet = new Set<string>();

    const nodes = nodeMeta.map(({ n, idx, def, rawKind, sliceStyle, slabW, slabD }) => {
      const pos = g.node(n.id) || { x: idx * 220, y: 0 };
      const paramCount = estimateParameterCount(rawKind, def?.params);
      const hopRange = computeHopRange(paramCount);
      const shapes = inferNodeShapes(n.kind, def?.factory, def?.params);
      const worldX = pos.x * scaleFactor - cx;
      const worldZ = pos.y * scaleFactor - cz;
      const branchIdx = Math.round((direction === 'LR' ? worldZ : worldX) / 2.0);

      return {
        id: n.id,
        ordinal: idx + 1,
        kind: n.kind,
        rawKind,
        badge: rawKind.split(/[:.]/).pop() || rawKind.toUpperCase(),
        params: def?.params,
        paramCount,
        hopRange,
        sliceStyle,
        slabW,
        slabD,
        shapes,
        worldX,
        worldZ,
        branchIdx,
      };
    });

    const nodeMap = new Map(nodes.map((n) => [n.id, n]));

    const edges = spec.edges.map((e, idx) => {
      const src = nodeMap.get(e.from.node);
      const dst = nodeMap.get(e.to.node);
      const alignment: AlignmentKind =
        src && dst
          ? compareAlignment(src.shapes.output, dst.shapes.input, e.mismatch)
          : e.mismatch
            ? 'mismatch'
            : 'unknown';
      if (alignment === 'mismatch') {
        faultNodeSet.add(e.to.node);
      }
      return {
        idx,
        edge: e,
        src,
        dst,
        alignment,
      };
    });

    return { nodes, edges, faultNodeSet, worldSpanX, worldSpanZ, fitRadius, clampedGap };
  }, [spec, direction, wbStyle, wireGapScale]);

  const syncHud = () => {
    const c = cameraStateRef.current;
    setHudCameraText(
      `yaw ${c.yaw.toFixed(2)} · pitch ${c.pitch.toFixed(2)} · zoom ${Math.round(c.zoom * 100)}%`,
    );
  };

  const adjustCamera = (action: 'iso' | 'reset' | 'zin' | 'zout' | 'left' | 'right' | 'up' | 'down') => {
    const c = cameraStateRef.current;
    if (action === 'iso') {
      c.yaw = Math.PI / 4;
      c.pitch = Math.atan(1 / Math.sqrt(2));
    } else if (action === 'reset') {
      c.yaw = 0.56;
      c.pitch = 0.52;
      c.zoom = 1.0;
      c.panX = 0;
      c.panY = 0;
    } else if (action === 'zin') {
      c.zoom = Math.min(MAX_ZOOM, c.zoom * 1.22);
    } else if (action === 'zout') {
      c.zoom = Math.max(MIN_ZOOM, c.zoom / 1.22);
    } else if (action === 'left') {
      c.yaw -= 0.18;
    } else if (action === 'right') {
      c.yaw += 0.18;
    } else if (action === 'up') {
      c.pitch = Math.min(1.32, c.pitch + 0.14);
    } else if (action === 'down') {
      c.pitch = Math.max(-1.2, c.pitch - 0.14);
    }
    syncHud();
  };

  useEffect(() => {
    const container = mountRef.current;
    if (!container) return;

    const isLight = theme === 'light';
    const dpr = Math.min(window.devicePixelRatio || 1, 2);
    const width = container.clientWidth || 800;
    const height = container.clientHeight || 540;

    const renderer = new THREE.WebGLRenderer({ antialias: true });
    renderer.setPixelRatio(dpr);
    renderer.setSize(width, height);
    container.innerHTML = '';
    container.appendChild(renderer.domElement);

    const scene = new THREE.Scene();
    scene.background = new THREE.Color(isLight ? 0xf3f7f5 : 0x0c1211);

    // Subtle isometric blueprint grid floor scaled to cover full network span
    const gridSize = Math.max(
      36,
      Math.ceil((Math.max(sceneData.worldSpanX, sceneData.worldSpanZ) * 1.6) / 4) * 4,
    );
    const gridDivisions = Math.min(96, Math.max(36, Math.round(gridSize)));
    const grid = new THREE.GridHelper(
      gridSize,
      gridDivisions,
      isLight ? 0xb5c9bf : 0x233833,
      isLight ? 0xdbe6e0 : 0x15221f,
    );
    grid.position.y = -0.75;
    scene.add(grid);

    // 5%-perspective schematic camera (FOV = 22 deg from far distance mimics solid.rs PERSPECTIVE_STRENGTH = 0.05)
    const camera = new THREE.PerspectiveCamera(22, width / Math.max(1, height), 0.5, 800);

    const ambient = new THREE.AmbientLight(0xffffff, isLight ? 1.0 : 0.78);
    scene.add(ambient);
    const sun = new THREE.DirectionalLight(0xffffff, isLight ? 0.95 : 1.25);
    sun.position.set(10, 18, 12);
    scene.add(sun);
    const fill = new THREE.DirectionalLight(0x7ee0b6, 0.45);
    fill.position.set(-12, 6, -10);
    scene.add(fill);

    const pickables: THREE.Object3D[] = [];
    const disposables: Array<{ dispose: () => void }> = [];

    interface SliceAnimEntry {
      group: THREE.Group;
      sliceIdx: number;
      sliceCount: number;
      baseY: number;
    }

    interface NodeAnimEntry {
      id: string;
      ordinal: number;
      paramCount: number;
      hopRange: number;
      branchIdx: number;
      root: THREE.Group;
      slices: SliceAnimEntry[];
      labelSprite: THREE.Sprite;
      topBaseY: number;
    }

    const nodeEntries: NodeAnimEntry[] = [];

    sceneData.nodes.forEach((node) => {
      const root = new THREE.Group();
      root.position.set(node.worldX, 0, node.worldZ);
      scene.add(root);

      const isSelected = node.id === selectedNodeId;
      const isFault = sceneData.faultNodeSet.has(node.id);
      const { count, footprint, rgb } = node.sliceStyle;
      const slabW = footprint[0] * 1.68;
      const slabD = footprint[1] * 1.48;
      const slabH = 0.22;
      const slabGap = 0.09;

      const baseColor = new THREE.Color(rgb[0] / 255, rgb[1] / 255, rgb[2] / 255);
      if (isFault) {
        baseColor.lerp(new THREE.Color(0xff6b5b), 0.55);
      } else if (isSelected) {
        baseColor.offsetHSL(0, 0.08, isLight ? -0.06 : 0.12);
      }

      const slices: SliceAnimEntry[] = [];

      for (let s = 0; s < count; s++) {
        const sliceGroup = new THREE.Group();
        const baseY = s * (slabH + slabGap);
        sliceGroup.position.y = baseY;
        root.add(sliceGroup);

        const shadeBoost = 0.84 + (s / Math.max(1, count - 1)) * 0.24;
        const slabColor = baseColor.clone().multiplyScalar(shadeBoost);

        const boxGeo = new THREE.BoxGeometry(slabW, slabH, slabD);
        const boxMat = new THREE.MeshStandardMaterial({
          color: slabColor,
          roughness: 0.36,
          metalness: 0.16,
          emissive: isSelected ? new THREE.Color(0x7ee0b6) : isFault ? new THREE.Color(0xff5544) : new THREE.Color(0x000000),
          emissiveIntensity: isSelected ? 0.18 : isFault ? 0.22 : 0,
        });
        const slabMesh = new THREE.Mesh(boxGeo, boxMat);
        slabMesh.userData = { kind: 'node', nodeId: node.id, paramCount: node.paramCount };
        sliceGroup.add(slabMesh);
        pickables.push(slabMesh);
        disposables.push(boxGeo, boxMat);

        // Edge seam outlines matching solid.rs::EDGES
        const edgeGeo = new THREE.EdgesGeometry(boxGeo);
        const edgeMat = new THREE.LineBasicMaterial({
          color: isFault
            ? 0xff9e91
            : isSelected
              ? isLight
                ? 0x065f46
                : 0xb6ffdf
              : isLight
                ? 0x29423a
                : 0x45695f,
          transparent: true,
          opacity: isSelected || isFault ? 0.95 : 0.65,
        });
        const edgeWire = new THREE.LineSegments(edgeGeo, edgeMat);
        sliceGroup.add(edgeWire);
        disposables.push(edgeGeo, edgeMat);

        // Deterministic Surface Braille Grain Particles (exact port of solid.rs::grain + pixels.rs::particle)
        const grains = generateSliceGrain(
          slabW * 0.5,
          slabD * 0.5,
          node.sliceStyle,
          node.ordinal * 97,
          s,
        );
        if (grains.length > 0) {
          const gPos = new Float32Array(grains.length * 3);
          const gCol = new Float32Array(grains.length * 3);
          const brightCol = slabColor.clone().lerp(new THREE.Color(0xffffff), 0.55);
          const dimCol = slabColor.clone().multiplyScalar(0.52);

          grains.forEach((gp, gi) => {
            gPos[gi * 3] = gp.u * slabW * 0.44;
            gPos[gi * 3 + 1] = slabH * 0.5 + 0.014;
            gPos[gi * 3 + 2] = gp.v * slabD * 0.44;
            const c = gp.bright ? brightCol : dimCol;
            gCol[gi * 3] = c.r;
            gCol[gi * 3 + 1] = c.g;
            gCol[gi * 3 + 2] = c.b;
          });

          const grainGeo = new THREE.BufferGeometry();
          grainGeo.setAttribute('position', new THREE.BufferAttribute(gPos, 3));
          grainGeo.setAttribute('color', new THREE.BufferAttribute(gCol, 3));
          const grainMat = new THREE.PointsMaterial({
            size: isSelected ? 4.4 : 3.5,
            sizeAttenuation: false,
            vertexColors: true,
          });
          const grainPoints = new THREE.Points(grainGeo, grainMat);
          sliceGroup.add(grainPoints);
          disposables.push(grainGeo, grainMat);
        }

        slices.push({
          group: sliceGroup,
          sliceIdx: s,
          sliceCount: count,
          baseY,
        });
      }

      const topBaseY = count * (slabH + slabGap) + 0.48 + (node.ordinal % 2) * 0.12;
      const cue = textureCueText(node.sliceStyle, lang);
      const subText = isFault
        ? `× MISMATCH · ${node.badge}`
        : `${node.badge} · ${node.shapes.output.label} · ${cue}`;
      const badgeTex = makeTextBadgeTexture(node.id, subText, isFault, isSelected, isLight);
      const spriteMat = new THREE.SpriteMaterial({
        map: badgeTex,
        transparent: true,
        depthTest: false,
      });
      const labelSprite = new THREE.Sprite(spriteMat);
      labelSprite.scale.set(1.86, 0.52, 1);
      labelSprite.position.set(0, topBaseY, 0);
      root.add(labelSprite);
      disposables.push(badgeTex, spriteMat);

      nodeEntries.push({
        id: node.id,
        ordinal: node.ordinal,
        paramCount: node.paramCount,
        hopRange: node.hopRange,
        branchIdx: node.branchIdx,
        root,
        slices,
        labelSprite,
        topBaseY,
      });
    });

    // 3D Tensor Handoff Conduits + Flowing Energy Stream Particles
    interface EdgeParticleStream {
      curve: THREE.CatmullRomCurve3;
      points: THREE.Points;
      count: number;
      speed: number;
      alignment: AlignmentKind;
      tubeMat: THREE.MeshBasicMaterial;
    }

    const streams: EdgeParticleStream[] = [];

    sceneData.edges.forEach((eItem, idx) => {
      if (!eItem.src || !eItem.dst) return;
      const sx = eItem.src.worldX;
      const sz = eItem.src.worldZ;
      const dx = eItem.dst.worldX;
      const dz = eItem.dst.worldZ;
      const dist = Math.hypot(dx - sx, dz - sz);
      const flowAxisDist = direction === 'LR' ? Math.abs(dx - sx) : Math.abs(dz - sz);
      const singleRankSpan =
        (direction === 'LR'
          ? (eItem.src.slabW + eItem.dst.slabW) * 0.5
          : (eItem.src.slabD + eItem.dst.slabD) * 0.5) +
        0.74 * sceneData.clampedGap;

      // Over-arch bridge only for true multi-rank skip connections (Anatomy non-pinching pipe rule)
      const isSkip = flowAxisDist > singleRankSpan * 1.45;
      const midY = isSkip ? 1.18 + (idx % 3) * 0.18 : 0.27 + (idx % 2) * 0.06;
      const curve = new THREE.CatmullRomCurve3([
        new THREE.Vector3(sx, 0.26, sz),
        new THREE.Vector3(sx * 0.65 + dx * 0.35, midY, sz * 0.65 + dz * 0.35),
        new THREE.Vector3(sx * 0.35 + dx * 0.65, midY, sz * 0.35 + dz * 0.65),
        new THREE.Vector3(dx, 0.26, dz),
      ]);

      const colHex = alignmentColor(eItem.alignment, theme);
      const isSelEdge = eItem.idx === selectedEdgeIndex;
      const radius = eItem.alignment === 'mismatch' || isSelEdge ? 0.055 : 0.034;

      const tubeGeo = new THREE.TubeGeometry(curve, 24, radius, 6, false);
      const tubeMat = new THREE.MeshBasicMaterial({
        color: new THREE.Color(colHex),
        transparent: true,
        opacity: isSelEdge ? 0.98 : eItem.alignment === 'mismatch' ? 0.92 : 0.56,
      });
      const tubeMesh = new THREE.Mesh(tubeGeo, tubeMat);
      tubeMesh.userData = {
        kind: 'edge',
        edgeIdx: eItem.idx,
        alignment: eItem.alignment,
      };
      scene.add(tubeMesh);
      pickables.push(tubeMesh);
      disposables.push(tubeGeo, tubeMat);

      const pCount = Math.max(3, Math.min(12, Math.round(dist * 1.8)));
      const pPos = new Float32Array(pCount * 3);
      const pGeo = new THREE.BufferGeometry();
      pGeo.setAttribute('position', new THREE.BufferAttribute(pPos, 3));
      const pMat = new THREE.PointsMaterial({
        color: new THREE.Color(eItem.alignment === 'mismatch' ? '#ffb4a8' : '#d6fff0'),
        size: eItem.alignment === 'mismatch' ? 6.0 : 4.6,
        sizeAttenuation: false,
        transparent: true,
        opacity: 0.92,
      });
      const pts = new THREE.Points(pGeo, pMat);
      scene.add(pts);
      disposables.push(pGeo, pMat);

      streams.push({
        curve,
        points: pts,
        count: pCount,
        speed: eItem.alignment === 'mismatch' ? 0.22 : 0.42,
        alignment: eItem.alignment,
        tubeMat,
      });
    });

    const postPass = createTuiPostPass(width * dpr, height * dpr, isLight);
    postPass.resize(width, height, dpr);

    // Pointer Orbit / Pan / Zoom / Raycast Click
    const raycaster = new THREE.Raycaster();
    const pointer = new THREE.Vector2();
    let dragging = false;
    let moved = false;
    let startX = 0;
    let startY = 0;
    let shiftDrag = false;

    const dom = renderer.domElement;
    const onPointerDown = (ev: PointerEvent) => {
      dragging = true;
      moved = false;
      startX = ev.clientX;
      startY = ev.clientY;
      shiftDrag = ev.shiftKey || ev.button === 2;
      dom.setPointerCapture(ev.pointerId);
    };

    const onPointerMove = (ev: PointerEvent) => {
      if (!dragging) return;
      const dx = ev.clientX - startX;
      const dy = ev.clientY - startY;
      if (Math.hypot(dx, dy) > 4) moved = true;
      startX = ev.clientX;
      startY = ev.clientY;

      const c = cameraStateRef.current;
      if (shiftDrag) {
        const panScale = 0.018 * (sceneData.fitRadius / (24 * Math.max(MIN_ZOOM, c.zoom)));
        c.panX -= dx * panScale;
        c.panY += dy * panScale;
      } else {
        c.yaw += dx * 0.0075;
        c.pitch = Math.max(-1.2, Math.min(1.35, c.pitch + dy * 0.0075));
      }
      syncHud();
    };

    const onPointerUp = (ev: PointerEvent) => {
      if (!dragging) return;
      dragging = false;
      dom.releasePointerCapture(ev.pointerId);
      if (!moved) {
        const rect = dom.getBoundingClientRect();
        pointer.x = ((ev.clientX - rect.left) / rect.width) * 2 - 1;
        pointer.y = -((ev.clientY - rect.top) / rect.height) * 2 + 1;
        raycaster.setFromCamera(pointer, camera);
        const hits = raycaster.intersectObjects(pickables, false);
        if (hits.length > 0) {
          const ud = hits[0].object.userData;
          if (ud.kind === 'node') {
            soundEngine.playFocusSlice(ud.paramCount || 0);
            onSelectEdge(null);
            onSelectNode(ud.nodeId);
          } else if (ud.kind === 'edge') {
            soundEngine.playWireAlignment(ud.alignment || 'unknown');
            onSelectNode(null);
            onSelectEdge(ud.edgeIdx);
          }
        }
      }
    };

    const onWheel = (ev: WheelEvent) => {
      ev.preventDefault();
      const c = cameraStateRef.current;
      const factor = ev.deltaY < 0 ? 1.12 : 1 / 1.12;
      c.zoom = Math.max(MIN_ZOOM, Math.min(MAX_ZOOM, c.zoom * factor));
      syncHud();
    };

    dom.addEventListener('pointerdown', onPointerDown);
    dom.addEventListener('pointermove', onPointerMove);
    dom.addEventListener('pointerup', onPointerUp);
    dom.addEventListener('wheel', onWheel, { passive: false });

    const onResize = () => {
      if (!container) return;
      const w = container.clientWidth || 800;
      const h = container.clientHeight || 540;
      camera.aspect = w / Math.max(1, h);
      camera.updateProjectionMatrix();
      renderer.setSize(w, h);
      postPass.resize(w, h, dpr);
    };
    window.addEventListener('resize', onResize);

    // Main 60fps Animation Loop (Hop Physics + Anatomy Spring + Particle Streams)
    let lastTime = performance.now();
    const startTime = lastTime;
    let raf = 0;
    const tempVec = new THREE.Vector3();

    const animate = () => {
      const now = performance.now();
      const dt = (now - lastTime) / 1000;
      lastTime = now;
      const elapsed = (now - startTime) / 1000;

      // Step Anatomy near-critically damped spring
      springRef.current = stepAnatomySpring(springRef.current, targetExplodeRef.current, dt);
      const explodeVal = springRef.current.value;

      // Update camera orbit (auto-fitted base radius guarantees full-model visibility at zoom = 100%)
      const camState = cameraStateRef.current;
      const radius = sceneData.fitRadius / camState.zoom;
      const cosP = Math.cos(camState.pitch);
      camera.position.set(
        camState.panX + Math.sin(camState.yaw) * cosP * radius,
        camState.panY + Math.sin(camState.pitch) * radius,
        Math.cos(camState.yaw) * cosP * radius,
      );
      camera.lookAt(camState.panX, camState.panY, 0);

      // Update 3D Stacked Cuboids: Parameter-weighted Hop + Anatomy Explosion
      nodeEntries.forEach((nEntry) => {
        const hopY = motionEnabled
          ? computeHopProgress(elapsed, nEntry.ordinal) * nEntry.hopRange * 0.22
          : 0;
        nEntry.root.position.y = hopY;

        const isSel = nEntry.id === selectedNodeId;
        let maxTop = 0;
        nEntry.slices.forEach((sl) => {
          const [ex, ey, ez] = computeSliceExplosionOffset(
            sl.sliceIdx,
            sl.sliceCount,
            nEntry.branchIdx,
            explodeVal,
            isSel,
          );
          sl.group.position.set(ex, sl.baseY + ey, ez);
          maxTop = Math.max(maxTop, sl.baseY + ey);
        });
        nEntry.labelSprite.position.y = Math.max(nEntry.topBaseY, maxTop + 0.58);
      });

      // Update Tensor Stream Particles along conduits
      streams.forEach((st, sIdx) => {
        const attr = st.points.geometry.getAttribute('position') as THREE.BufferAttribute;
        for (let i = 0; i < st.count; i++) {
          const basePhase = i / st.count;
          const tRaw = motionEnabled ? (basePhase + elapsed * st.speed + sIdx * 0.13) % 1.0 : basePhase;
          // Mismatch particles recoil before the faulty target socket!
          const tClamped =
            st.alignment === 'mismatch' ? Math.min(0.86, tRaw) : tRaw;
          st.curve.getPointAt(tClamped, tempVec);
          attr.setXYZ(i, tempVec.x, tempVec.y, tempVec.z);
        }
        attr.needsUpdate = true;

        if (st.alignment === 'mismatch' && motionEnabled) {
          st.tubeMat.opacity = 0.58 + 0.38 * Math.abs(Math.sin(elapsed * 4.2));
        }
      });

      if (retroShader) {
        renderer.setRenderTarget(postPass.target);
        renderer.render(scene, camera);
        renderer.setRenderTarget(null);
        renderer.render(postPass.scene, postPass.camera);
      } else {
        renderer.setRenderTarget(null);
        renderer.render(scene, camera);
      }

      raf = window.requestAnimationFrame(animate);
    };
    animate();

    return () => {
      window.cancelAnimationFrame(raf);
      window.removeEventListener('resize', onResize);
      dom.removeEventListener('pointerdown', onPointerDown);
      dom.removeEventListener('pointermove', onPointerMove);
      dom.removeEventListener('pointerup', onPointerUp);
      dom.removeEventListener('wheel', onWheel);
      disposables.forEach((d) => d.dispose());
      postPass.dispose();
      renderer.dispose();
    };
  }, [
    sceneData,
    direction,
    theme,
    lang,
    motionEnabled,
    retroShader,
    selectedNodeId,
    selectedEdgeIndex,
  ]);

  return (
    <div style={{ width: '100%', height: '100%', position: 'relative' }}>
      <div ref={mountRef} style={{ width: '100%', height: '100%' }} />

      {/* Bottom HUD matching CLI GRAPH_TOOLBAR [-][+][<][>][^][v][I][R][E] */}
      <div className="mm-hud-bottom">
        <div className="mm-hud-badge mm-mono">
          <div style={{ color: 'var(--mm-accent)', fontWeight: 600 }}>
            3D Slice Stack · {sceneData.nodes.length} Modules · {sceneData.edges.length} Tensor Streams
          </div>
          <div>
            {hudCameraText} · Drag Orbit · Shift+Drag Pan · Click Slice/Stream to Inspect
          </div>
        </div>

        <div className="mm-toolbar-group mm-mono">
          <button type="button" className="mm-btn" title="Zoom Out [-]" onClick={() => adjustCamera('zout')}>
            <ZoomOut size={13} />
          </button>
          <button type="button" className="mm-btn" title="Zoom In [+]" onClick={() => adjustCamera('zin')}>
            <ZoomIn size={13} />
          </button>
          <button type="button" className="mm-btn" title="Orbit Left [<]" onClick={() => adjustCamera('left')}>
            &lt;
          </button>
          <button type="button" className="mm-btn" title="Orbit Right [>]" onClick={() => adjustCamera('right')}>
            &gt;
          </button>
          <button type="button" className="mm-btn" title="Pitch Up [^]" onClick={() => adjustCamera('up')}>
            ^
          </button>
          <button type="button" className="mm-btn" title="Pitch Down [v]" onClick={() => adjustCamera('down')}>
            v
          </button>
          <button type="button" className="mm-btn" title="Isometric Snap [I]" onClick={() => adjustCamera('iso')}>
            <Compass size={13} /> Iso
          </button>
          <button type="button" className="mm-btn" title="Reset Camera [R]" onClick={() => adjustCamera('reset')}>
            <RotateCcw size={13} /> R
          </button>
          <button
            type="button"
            className={`mm-btn ${explodeTarget > 0.05 ? 'mm-btn-primary' : ''}`}
            title="Anatomy Explode [E]"
            onClick={onToggleExplode}
          >
            <Expand size={13} /> E
          </button>
        </div>
      </div>
    </div>
  );
};
