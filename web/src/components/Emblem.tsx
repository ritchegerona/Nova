import { project, starPoints } from '../lib/star';

/**
 * The NOVA emblem: the particle star, standing still on a dark disc so it
 * reads the same on any background, including white PDF exports. Used for the
 * brand, chat avatars and export covers. `glow` adds a soft bloom.
 */

const TONES = ['#8ff0e2', '#ff6680', '#fff1d9'];
const COS = Math.cos(0.5);
const SIN = Math.sin(0.5);
const round = (n: number) => Math.round(n * 10) / 10;

/** Fewer, bigger dots than the live star: 800 points turn to mush at 34 px. */
const DOTS = starPoints(90)
  .map((p) => ({ ...project(p, COS, SIN, 0.3), tone: p.tone }))
  .sort((a, b) => a.depth - b.depth)
  .map((d) => ({
    cx: round(100 + d.x * 56),
    cy: round(100 + d.y * 56),
    r: round(2 + d.depth * 3),
    fill: TONES[d.tone],
    opacity: round(Math.min(1, Math.max(0.3, d.depth))),
  }));

let uid = 0;

export function Emblem({ size = 48, glow = false, className }: { size?: number; glow?: boolean; className?: string }) {
  const id = `em${(uid += 1)}`;
  return (
    <svg
      className={`emblem${glow ? ' emblem--glow' : ''}${className ? ` ${className}` : ''}`}
      width={size}
      height={size}
      viewBox="0 0 200 200"
      role="img"
      aria-label="NOVA"
    >
      <defs>
        <radialGradient id={id}>
          <stop offset="0" stopColor="#fff1d9" />
          <stop offset="0.16" stopColor="#fff1d9" stopOpacity="0.85" />
          <stop offset="0.38" stopColor="#ff6680" stopOpacity="0.6" />
          <stop offset="0.72" stopColor="#8ff0e2" stopOpacity="0.14" />
          <stop offset="1" stopColor="#8ff0e2" stopOpacity="0" />
        </radialGradient>
      </defs>
      <circle cx="100" cy="100" r="100" fill="#031c21" />
      <circle cx="100" cy="100" r="84" fill={`url(#${id})`} />
      {DOTS.map((d, i) => (
        <circle key={i} {...d} />
      ))}
    </svg>
  );
}
