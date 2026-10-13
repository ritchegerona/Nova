/**
 * Geometry of the NOVA particle star, shared by the live canvas (`Mascot`) and
 * the still mark (`Emblem`), so both are always the same star.
 */

/** Which of the three star colours a point takes. */
export type Tone = 0 | 1 | 2; // 0 main light, 1 rose, 2 warm core

export interface Point {
  x: number;
  y: number;
  z: number;
  /** Distance from the centre: points on the seven arms reach further out. */
  reach: number;
  tone: Tone;
  /** 0..1, fixed per point: offsets its wobble and how far a burst throws it. */
  seed: number;
}

/** `count` points spread evenly over a sphere, pulled outward along spiral arms. */
export function starPoints(count: number): Point[] {
  return Array.from({ length: count }, (_, i) => {
    const y = 1 - (2 * (i + 0.5)) / count;
    const a = i * 2.39996; // golden angle: even spacing without visible rows
    const ring = Math.sqrt(1 - y * y);
    const arm = Math.abs(Math.sin(a * 3.5 + y * 4)) ** 6;
    return {
      x: Math.cos(a) * ring,
      y,
      z: Math.sin(a) * ring,
      reach: 0.62 + (0.38 * ((i * 7919) % 997)) / 997 + arm * 0.55,
      tone: i % 5 === 0 ? 2 : i % 3 === 0 ? 1 : 0,
      seed: ((i * 31) % 100) / 100,
    };
  });
}

export interface Projected {
  /** Offsets from the centre, in star radii. */
  x: number;
  y: number;
  /** 0 (far) to about 1 (near). */
  depth: number;
}

/** Turns a point by the spin angle (given as its cos and sin), tilts it toward the viewer, adds perspective. */
export function project(p: Point, cos: number, sin: number, tilt: number, reach = p.reach): Projected {
  const x = p.x * cos + p.z * sin;
  const z = p.z * cos - p.x * sin;
  const y = p.y * 0.94 + z * tilt;
  const scale = (1.75 / (1.9 - z * 0.5)) * reach;
  return { x: x * scale, y: y * scale, depth: (z + 1.3) / 2.3 };
}
