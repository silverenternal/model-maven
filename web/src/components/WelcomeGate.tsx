import React, { useEffect, useMemo, useRef, useState } from 'react';
import * as THREE from 'three';
import { Sparkles, Terminal, Volume2, VolumeX, CornerDownLeft } from 'lucide-react';
import { COPY, type Lang } from '../i18n';
import {
  computePenrosePose,
  penroseFaces,
  rasterizePenroseBraille,
  type BrailleLineSpan,
} from '../engine/penroseMath';
import { createTuiPostPass } from '../engine/tuiShader';
import { soundEngine } from '../engine/soundEngine';

interface Props {
  lang: Lang;
  theme: 'dark' | 'light';
  motionEnabled: boolean;
  projectName: string;
  projectState: 'configured' | 'unconfigured' | 'needs_review' | 'unavailable';
  soundOn: boolean;
  onToggleSound: () => void;
  onEnterWorkbench: (unlockAudio: boolean) => void;
}

const SCRAMBLE_GLYPHS = '⠁⠃⠇⠏⠟⠿⡿⣿01ΔΛΣΩ#%';

/**
 * React Bits style decrypted terminal text reveal
 */
const DecryptedTitle: React.FC<{ text: string }> = ({ text }) => {
  const [display, setDisplay] = useState(text);
  useEffect(() => {
    let frame = 0;
    const total = 18;
    const timer = window.setInterval(() => {
      frame += 1;
      if (frame >= total) {
        setDisplay(text);
        window.clearInterval(timer);
        return;
      }
      const revealed = Math.floor((frame / total) * text.length);
      const next = text
        .split('')
        .map((ch, idx) => {
          if (ch === ' ' || ch === '-' || idx < revealed) return ch;
          return SCRAMBLE_GLYPHS[(idx * 7 + frame * 3) % SCRAMBLE_GLYPHS.length];
        })
        .join('');
      setDisplay(next);
    }, 28);
    return () => window.clearInterval(timer);
  }, [text]);

  return <h1 className="mm-welcome-title mm-mono">{display}</h1>;
};

export const WelcomeGate: React.FC<Props> = ({
  lang,
  theme,
  motionEnabled,
  projectName,
  projectState,
  soundOn,
  onToggleSound,
  onEnterWorkbench,
}) => {
  const t = COPY[lang];
  const mountRef = useRef<HTMLDivElement | null>(null);
  const [retroMode, setRetroMode] = useState<'webgl' | 'shader' | 'braille'>('webgl');
  const [exiting, setExiting] = useState(false);
  const [brailleLines, setBrailleLines] = useState<BrailleLineSpan[][]>([]);

  const statusText = useMemo(() => {
    switch (projectState) {
      case 'configured':
        return t.welcomeResume;
      case 'needs_review':
        return t.welcomeReview;
      case 'unavailable':
        return t.welcomeUnavailable;
      default:
        return t.welcomeConnect;
    }
  }, [projectState, t]);

  const triggerEnter = async () => {
    if (exiting) return;
    setExiting(true);
    await soundEngine.unlockAndEnable(true);
    soundEngine.playWelcomeEnter();
    window.setTimeout(() => {
      onEnterWorkbench(true);
    }, 210);
  };

  useEffect(() => {
    const onKeyDown = (e: KeyboardEvent) => {
      if (e.key === 'Enter' || e.key === ' ') {
        e.preventDefault();
        triggerEnter();
      } else if (e.key === 'b' || e.key === 'B') {
        setRetroMode((m) => (m === 'webgl' ? 'shader' : m === 'shader' ? 'braille' : 'webgl'));
      }
    };
    window.addEventListener('keydown', onKeyDown);
    return () => window.removeEventListener('keydown', onKeyDown);
  });

  // Authentic Unicode 0x2800 Braille mode loop (direct port of penrose.rs)
  useEffect(() => {
    if (retroMode !== 'braille') return;
    let raf = 0;
    const start = performance.now();
    const tick = () => {
      const sec = (performance.now() - start) / 1000;
      setBrailleLines(rasterizePenroseBraille(36, 17, sec, motionEnabled));
      raf = window.requestAnimationFrame(tick);
    };
    tick();
    return () => window.cancelAnimationFrame(raf);
  }, [retroMode, motionEnabled]);

  // WebGL Three.js 3D Crystalline Penrose Tribar + Orbital Particle Cloud
  useEffect(() => {
    if (retroMode === 'braille') return;
    const container = mountRef.current;
    if (!container) return;

    const width = container.clientWidth || 480;
    const height = container.clientHeight || 340;
    const dpr = Math.min(window.devicePixelRatio || 1, 2);

    const renderer = new THREE.WebGLRenderer({ antialias: true, alpha: true });
    renderer.setPixelRatio(dpr);
    renderer.setSize(width, height);
    container.innerHTML = '';
    container.appendChild(renderer.domElement);

    const scene = new THREE.Scene();
    const isLight = theme === 'light';
    const bgHex = isLight ? 0xf3f7f5 : 0x0c1211;
    scene.background = new THREE.Color(bgHex);

    const aspect = width / Math.max(1, height);
    const frustum = 4.6;
    const camera = new THREE.OrthographicCamera(
      -frustum * aspect,
      frustum * aspect,
      frustum,
      -frustum,
      -20,
      20,
    );
    camera.position.set(0, 0, 10);
    camera.lookAt(0, 0, 0);

    const ambient = new THREE.AmbientLight(0xffffff, isLight ? 0.95 : 0.72);
    scene.add(ambient);
    const keyLight = new THREE.DirectionalLight(0xafffd7, 1.35);
    keyLight.position.set(3, 5, 7);
    scene.add(keyLight);
    const rimLight = new THREE.PointLight(0x38bdf8, 1.1, 18);
    rimLight.position.set(-4, -3, 5);
    scene.add(rimLight);

    const rootGroup = new THREE.Group();
    scene.add(rootGroup);

    // Construct the 3 cyclic impossible Penrose beams from penroseFaces(0)
    const baseFaces = penroseFaces(0);
    const faceColors = isLight
      ? [0x06634c, 0x0f766e, 0x155e75]
      : [0x7ee0b6, 0x34b399, 0x1d7a6c];
    const beamMeshes: THREE.Mesh[] = [];
    const edgeLines: THREE.LineSegments[] = [];

    baseFaces.forEach((pts, idx) => {
      const shape = new THREE.Shape();
      pts.forEach((pt, i) => {
        // Invert Y so screen-down lattice matches WebGL Y-up
        if (i === 0) shape.moveTo(pt.x, -pt.y);
        else shape.lineTo(pt.x, -pt.y);
      });
      shape.closePath();

      const extrude = new THREE.ExtrudeGeometry(shape, {
        depth: 0.36,
        bevelEnabled: true,
        bevelThickness: 0.055,
        bevelSize: 0.045,
        bevelSegments: 2,
      });
      const mat = new THREE.MeshPhysicalMaterial({
        color: faceColors[idx],
        roughness: 0.26,
        metalness: 0.18,
        clearcoat: 0.65,
        transparent: true,
        opacity: 0.94,
      });
      const mesh = new THREE.Mesh(extrude, mat);
      // Cyclic Z offset preserves Penrose overlap illusion cleanly
      mesh.position.z = (2 - idx) * 0.18;
      rootGroup.add(mesh);
      beamMeshes.push(mesh);

      const edgesGeo = new THREE.EdgesGeometry(extrude, 18);
      const edgesMat = new THREE.LineBasicMaterial({
        color: isLight ? 0x042f2e : 0xc6ffea,
        transparent: true,
        opacity: 0.65,
      });
      const wire = new THREE.LineSegments(edgesGeo, edgesMat);
      mesh.add(wire);
      edgeLines.push(wire);
    });

    // Surface & orbital Braille-inspired particle halo around the Penrose tribar
    const particleCount = 720;
    const positions = new Float32Array(particleCount * 3);
    const colors = new Float32Array(particleCount * 3);
    const phases = new Float32Array(particleCount);
    const c1 = new THREE.Color(isLight ? 0x06634c : 0x7ee0b6);
    const c2 = new THREE.Color(isLight ? 0x1d5d90 : 0x78b9eb);

    for (let i = 0; i < particleCount; i++) {
      const arm = i % 3;
      const tNorm = ((i * 29) % 240) / 240;
      const poly = baseFaces[arm];
      const eIdx = i % poly.length;
      const a = poly[eIdx];
      const b = poly[(eIdx + 1) % poly.length];
      const jitterR = 0.08 + ((i * 17) % 100) / 240;
      const jitterAng = i * 2.39996;
      const px = a.x + (b.x - a.x) * tNorm + Math.cos(jitterAng) * jitterR;
      const py = -(a.y + (b.y - a.y) * tNorm) + Math.sin(jitterAng) * jitterR;
      const pz = (((i * 13) % 100) / 100 - 0.5) * 1.35;

      positions[i * 3] = px;
      positions[i * 3 + 1] = py;
      positions[i * 3 + 2] = pz;
      phases[i] = (i * 0.17) % (Math.PI * 2);

      const mixed = c1.clone().lerp(c2, (i % 7) / 7);
      colors[i * 3] = mixed.r;
      colors[i * 3 + 1] = mixed.g;
      colors[i * 3 + 2] = mixed.b;
    }

    const pGeo = new THREE.BufferGeometry();
    pGeo.setAttribute('position', new THREE.BufferAttribute(positions, 3));
    pGeo.setAttribute('color', new THREE.BufferAttribute(colors, 3));
    const pMat = new THREE.PointsMaterial({
      size: isLight ? 3.6 : 4.2,
      sizeAttenuation: false,
      vertexColors: true,
      transparent: true,
      opacity: 0.85,
    });
    const particles = new THREE.Points(pGeo, pMat);
    rootGroup.add(particles);

    const postPass = createTuiPostPass(width * dpr, height * dpr, isLight);
    postPass.resize(width, height, dpr);

    const onResize = () => {
      if (!container) return;
      const w = container.clientWidth || 480;
      const h = container.clientHeight || 340;
      const asp = w / Math.max(1, h);
      camera.left = -frustum * asp;
      camera.right = frustum * asp;
      camera.top = frustum;
      camera.bottom = -frustum;
      camera.updateProjectionMatrix();
      renderer.setSize(w, h);
      postPass.resize(w, h, dpr);
    };
    window.addEventListener('resize', onResize);

    const startTime = performance.now();
    let raf = 0;
    const renderLoop = () => {
      const seconds = (performance.now() - startTime) / 1000;
      const pose = computePenrosePose(seconds, motionEnabled);

      rootGroup.rotation.z = -pose.angle;
      // Subtle 3D gyroscopic breathing tilt
      rootGroup.rotation.x = motionEnabled ? Math.sin(seconds * 0.9) * 0.14 : 0.08;
      rootGroup.rotation.y = motionEnabled ? Math.cos(seconds * 0.7) * 0.14 : -0.08;
      rootGroup.scale.setScalar(pose.zoom * 0.95);

      beamMeshes.forEach((m, i) => {
        const mat = m.material as THREE.MeshPhysicalMaterial;
        mat.emissive.setHex(faceColors[i]);
        mat.emissiveIntensity = 0.08 + pose.glow * 0.24;
      });
      pMat.opacity = 0.52 + pose.glow * 0.42;

      if (retroMode === 'shader') {
        renderer.setRenderTarget(postPass.target);
        renderer.render(scene, camera);
        renderer.setRenderTarget(null);
        renderer.render(postPass.scene, postPass.camera);
      } else {
        renderer.setRenderTarget(null);
        renderer.render(scene, camera);
      }

      raf = window.requestAnimationFrame(renderLoop);
    };
    renderLoop();

    return () => {
      window.cancelAnimationFrame(raf);
      window.removeEventListener('resize', onResize);
      beamMeshes.forEach((m) => {
        m.geometry.dispose();
        (m.material as THREE.Material).dispose();
      });
      edgeLines.forEach((l) => {
        l.geometry.dispose();
        (l.material as THREE.Material).dispose();
      });
      pGeo.dispose();
      pMat.dispose();
      postPass.dispose();
      renderer.dispose();
    };
  }, [retroMode, theme, motionEnabled]);

  const faceSpanColor = (face: number, tone: 'base' | 'rim' | 'shine') => {
    if (theme === 'light') {
      return ['#065f46', '#0f766e', '#155e75'][face] || '#065f46';
    }
    if (tone === 'shine') return ['#c6ffea', '#99f6e4', '#7dd3fc'][face];
    if (tone === 'rim') return ['#86efac', '#5eead4', '#38bdf8'][face];
    return ['#6ee7b7', '#2dd4bf', '#0ea5e9'][face];
  };

  return (
    <div className={`mm-welcome-gate ${exiting ? 'exiting' : ''}`} role="dialog" aria-modal="true">
      <DecryptedTitle text="Model-Maven" />
      <p className="mm-welcome-tagline">{t.tagline}</p>

      <div className="mm-welcome-stage" onClick={triggerEnter} style={{ cursor: 'pointer' }}>
        {retroMode !== 'braille' ? (
          <div ref={mountRef} style={{ width: '100%', height: '100%' }} />
        ) : (
          <div className="mm-braille-overlay mm-mono" aria-label="Penrose Braille Tribar">
            <div>
              {brailleLines.map((row, rIdx) => (
                <div key={rIdx}>
                  {row.map((span, sIdx) => (
                    <span key={sIdx} style={{ color: faceSpanColor(span.face, span.tone) }}>
                      {span.text}
                    </span>
                  ))}
                </div>
              ))}
            </div>
          </div>
        )}
      </div>

      <div
        className="mm-mono"
        style={{
          fontSize: 13,
          color: 'var(--mm-secondary)',
          marginBottom: 14,
          display: 'flex',
          alignItems: 'center',
          gap: 8,
        }}
      >
        <span style={{ color: 'var(--mm-text)', fontWeight: 600 }}>{projectName || 'workspace'}</span>
        <span>·</span>
        <span className={projectState === 'configured' ? 'mm-pill mm-pill-ok' : 'mm-pill'}>
          {statusText}
        </span>
      </div>

      <button type="button" className="mm-welcome-enter-btn" onClick={triggerEnter}>
        <span className="mm-kbd mm-mono">[Enter]</span>
        <span>{t.welcomeEnter}</span>
        <CornerDownLeft size={15} />
      </button>

      <div
        style={{
          marginTop: 18,
          display: 'flex',
          alignItems: 'center',
          gap: 8,
          flexWrap: 'wrap',
          justifyContent: 'center',
        }}
      >
        <div className="mm-segmented">
          <button
            type="button"
            className={`mm-seg-btn ${retroMode === 'webgl' ? 'active' : ''}`}
            onClick={() => setRetroMode('webgl')}
          >
            <Sparkles size={12} /> 3D Crystal + Particles
          </button>
          <button
            type="button"
            className={`mm-seg-btn ${retroMode === 'shader' ? 'active' : ''}`}
            onClick={() => setRetroMode('shader')}
          >
            <Terminal size={12} /> Bayer GLSL Dither
          </button>
          <button
            type="button"
            className={`mm-seg-btn ${retroMode === 'braille' ? 'active' : ''}`}
            onClick={() => setRetroMode('braille')}
          >
            ⣿ CLI Unicode Braille
          </button>
        </div>

        <button type="button" className="mm-btn" onClick={onToggleSound}>
          {soundOn ? <Volume2 size={13} /> : <VolumeX size={13} />}
          <span>Tone.js {soundOn ? 'ON' : 'AUTO'}</span>
        </button>
      </div>

      <div style={{ marginTop: 8, fontSize: 11.5, color: 'var(--mm-secondary)' }}>
        {t.welcomeAudioHint} · <span className="mm-mono">[B]</span> {t.welcomeRetroToggle}
      </div>
    </div>
  );
};
