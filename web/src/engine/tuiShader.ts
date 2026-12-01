/**
 * Retro TUI Braille & 4x4 Bayer Ordered Dithering WebGL Post-Processing Shader
 * Recreates the unmistakable visual signature of model-maven-tui's solid.rs & pixels.rs
 * inside hardware-accelerated Three.js viewports with zero CPU overhead.
 */

import * as THREE from 'three';

export const TUI_BRAILLE_VERTEX_SHADER = /* glsl */ `
  varying vec2 vUv;
  void main() {
    vUv = uv;
    gl_Position = vec4(position.xy, 0.0, 1.0);
  }
`;

export const TUI_BRAILLE_FRAGMENT_SHADER = /* glsl */ `
  precision highp float;
  uniform sampler2D tDiffuse;
  uniform vec2 uResolution;
  uniform vec3 uBgColor;
  uniform float uCellSize;
  varying vec2 vUv;

  float bayer4x4(vec2 pos) {
    int x = int(mod(pos.x, 4.0));
    int y = int(mod(pos.y, 4.0));
    int idx = y * 4 + x;
    if (idx == 0) return 0.0 / 16.0;
    if (idx == 1) return 8.0 / 16.0;
    if (idx == 2) return 2.0 / 16.0;
    if (idx == 3) return 10.0 / 16.0;
    if (idx == 4) return 12.0 / 16.0;
    if (idx == 5) return 4.0 / 16.0;
    if (idx == 6) return 14.0 / 16.0;
    if (idx == 7) return 6.0 / 16.0;
    if (idx == 8) return 3.0 / 16.0;
    if (idx == 9) return 11.0 / 16.0;
    if (idx == 10) return 1.0 / 16.0;
    if (idx == 11) return 9.0 / 16.0;
    if (idx == 12) return 15.0 / 16.0;
    if (idx == 13) return 7.0 / 16.0;
    if (idx == 14) return 13.0 / 16.0;
    return 5.0 / 16.0;
  }

  void main() {
    // Subdivide viewport into Braille sub-dots (each Braille character cell = 2x4 dots)
    vec2 dotGrid = max(vec2(1.0), floor(uResolution / uCellSize));
    vec2 dotCoord = floor(vUv * dotGrid);
    vec2 cellCenterUv = (dotCoord + 0.5) / dotGrid;
    vec2 localInDot = fract(vUv * dotGrid) - 0.5;

    vec4 texel = texture2D(tDiffuse, cellCenterUv);
    vec3 diffFromBg = abs(texel.rgb - uBgColor);
    float signal = max(max(diffFromBg.r, diffFromBg.g), diffFromBg.b);
    float luma = dot(texel.rgb, vec3(0.299, 0.587, 0.114));

    if (signal < 0.035) {
      // Subtle terminal cell matrix guide dots in empty space
      vec2 charLocal = fract(vUv * (dotGrid * vec2(0.5, 0.25))) - 0.5;
      float faintGrid = smoothstep(0.11, 0.04, length(charLocal));
      gl_FragColor = vec4(uBgColor + vec3(faintGrid * 0.025), 1.0);
      return;
    }

    float threshold = bayer4x4(dotCoord);
    float density = clamp(signal * 1.65 + luma * 0.35, 0.0, 1.0);
    bool activeDot = density > threshold * 0.88;

    float dist = length(localInDot);
    float dotMask = activeDot ? smoothstep(0.43, 0.24, dist) : 0.0;

    // Quantize chroma slightly toward xterm-256 terminal palette crispness
    vec3 quantized = floor(texel.rgb * 10.0 + 0.5) / 10.0;
    vec3 boosted = mix(quantized, quantized * 1.28, smoothstep(0.45, 0.9, density));
    vec3 outRgb = mix(uBgColor, boosted, dotMask);

    gl_FragColor = vec4(outRgb, 1.0);
  }
`;

export function createTuiPostPass(width: number, height: number, isLight: boolean) {
  const target = new THREE.WebGLRenderTarget(Math.max(2, width), Math.max(2, height), {
    minFilter: THREE.LinearFilter,
    magFilter: THREE.LinearFilter,
    format: THREE.RGBAFormat,
    depthBuffer: true,
  });

  const scene = new THREE.Scene();
  const camera = new THREE.OrthographicCamera(-1, 1, 1, -1, 0, 1);
  const bg = isLight ? new THREE.Vector3(0.953, 0.969, 0.961) : new THREE.Vector3(0.047, 0.071, 0.067);

  const material = new THREE.ShaderMaterial({
    uniforms: {
      tDiffuse: { value: target.texture },
      uResolution: { value: new THREE.Vector2(width, height) },
      uBgColor: { value: bg },
      uCellSize: { value: 4.5 },
    },
    vertexShader: TUI_BRAILLE_VERTEX_SHADER,
    fragmentShader: TUI_BRAILLE_FRAGMENT_SHADER,
    depthTest: false,
    depthWrite: false,
  });

  const quad = new THREE.Mesh(new THREE.PlaneGeometry(2, 2), material);
  scene.add(quad);

  return {
    target,
    scene,
    camera,
    material,
    resize(w: number, h: number, dpr: number) {
      const pw = Math.max(2, Math.floor(w * dpr));
      const ph = Math.max(2, Math.floor(h * dpr));
      target.setSize(pw, ph);
      material.uniforms.uResolution.value.set(pw, ph);
      material.uniforms.uCellSize.value = 4.2 * dpr;
    },
    setTheme(light: boolean) {
      if (light) {
        material.uniforms.uBgColor.value.set(0.953, 0.969, 0.961);
      } else {
        material.uniforms.uBgColor.value.set(0.047, 0.071, 0.067);
      }
    },
    dispose() {
      target.dispose();
      quad.geometry.dispose();
      material.dispose();
    },
  };
}
