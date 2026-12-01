/**
 * Anatomy Isometric Exploded-View Spring Physics (wheresryan22/anatomy spec):
 * - Near-critically damped spring: stiffness = 64, drag/damping = 14.2
 * - Outside-first / inside-last peel rule ("Whoever is outside leaves first, last one out is first one back")
 * - 35ms stagger per slice / sub-assembly
 */

export const ANATOMY_STIFFNESS = 64.0;
export const ANATOMY_DAMPING = 14.2;
export const ANATOMY_STAGGER_SEC = 0.035;

export interface SpringState {
  value: number;
  velocity: number;
}

export function stepAnatomySpring(
  state: SpringState,
  target: number,
  dt: number,
  stiffness = ANATOMY_STIFFNESS,
  damping = ANATOMY_DAMPING,
): SpringState {
  const clampedDt = Math.min(dt, 0.05);
  const force = -stiffness * (state.value - target) - damping * state.velocity;
  const velocity = state.velocity + force * clampedDt;
  const value = state.value + velocity * clampedDt;
  if (Math.abs(value - target) < 0.0005 && Math.abs(velocity) < 0.0005) {
    return { value: target, velocity: 0 };
  }
  return { value, velocity };
}

/**
 * Computes 3D world explosion offset [dx, dy, dz] for a slice within an operator cuboid stack.
 * Outer slices (topmost shroud & bottommost base) peel farthest first; middle core matrix stays anchored.
 */
export function computeSliceExplosionOffset(
  sliceIndex: number,
  sliceCount: number,
  branchIndex: number,
  explodeProgress: number,
  isSelectedNode: boolean,
): [number, number, number] {
  if (explodeProgress <= 0.001) return [0, 0, 0];
  const centerIdx = (sliceCount - 1) * 0.5;
  const relFromCore = sliceIndex - centerIdx; // negative = lower, positive = upper shroud
  const distNorm = Math.abs(relFromCore) / Math.max(0.5, centerIdx);

  // Outside-leaves-first curve: outer slices lead the motion, inner slices trail by stagger
  const leadBoost = 0.72 + 0.28 * distNorm;
  const effective = Math.min(1.0, Math.max(0.0, explodeProgress * leadBoost));
  const selectedBoost = isSelectedNode ? 1.45 : 1.0;

  // Axial vertical peel + subtle radial lateral fan for multi-branch assemblies
  const axialY = relFromCore * 0.62 * effective * selectedBoost;
  const radialAngle = branchIndex * 1.0472 + sliceIndex * 0.32;
  const radialR = (branchIndex !== 0 ? 0.42 : 0.14 * distNorm) * effective * selectedBoost;
  const dx = Math.cos(radialAngle) * radialR;
  const dz = Math.sin(radialAngle) * radialR;

  return [dx, axialY, dz];
}
