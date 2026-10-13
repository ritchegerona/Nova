/**
 * The NOVA star stretched into a waveform for the top bar: the same particles,
 * colours and glowing core, shown while someone is talking.
 */

import { useEffect, useRef } from 'react';
import { reduceMotion } from '../lib/motion';

const COLUMNS = 72;
const DOTS = 9;

export function VoiceWave({ speaking, level }: { speaking: boolean; level: number }) {
  const ref = useRef<HTMLCanvasElement>(null);
  const loud = useRef(level);
  loud.current = level;

  useEffect(() => {
    const canvas = ref.current;
    const g = canvas?.getContext('2d');
    if (!canvas || !g) return;
    const css = getComputedStyle(canvas);
    const token = (name: string, fallback: string) => css.getPropertyValue(name).trim() || fallback;
    const main = token('--star-main', '#8ff0e2');
    const rose = token('--star-rose', '#ff6680');
    const core = token('--star-core', '#fff1d9');
    let frame = 0;

    const draw = (now: number) => {
      const width = canvas.clientWidth;
      const height = canvas.clientHeight;
      const ratio = window.devicePixelRatio || 1;
      if (canvas.width !== Math.round(width * ratio)) {
        canvas.width = Math.round(width * ratio);
        canvas.height = Math.round(height * ratio);
      }
      g.setTransform(ratio, 0, 0, ratio, 0, 0);
      g.clearRect(0, 0, width, height);
      const t = reduceMotion() ? 0 : now / 1000;
      const mid = height / 2;
      // NOVA's own voice reports no level, so it moves on a rhythm of its own.
      const strength = speaking
        ? 0.6 + 0.4 * Math.abs(Math.sin(t * 5.3) * Math.sin(t * 2.1))
        : 0.25 + Math.min(1, loud.current * 2.5) * 0.75;

      const glow = g.createRadialGradient(width / 2, mid, 0, width / 2, mid, height);
      glow.addColorStop(0, core);
      glow.addColorStop(0.25, `${rose}99`);
      glow.addColorStop(1, `${main}00`);
      g.fillStyle = glow;
      g.fillRect(0, 0, width, height);

      for (let i = 0; i < COLUMNS; i++) {
        const x = (i + 0.5) / COLUMNS;
        const taper = Math.sin(Math.PI * x) ** 1.5;
        const wave = Math.abs(Math.sin(i * 0.55 - t * 7) * 0.6 + Math.sin(i * 0.23 + t * 4) * 0.4);
        const reach = Math.max(1, taper * wave * strength * (mid - 1));
        for (let d = 0; d < DOTS; d++) {
          const at = (d / (DOTS - 1)) * 2 - 1;
          g.globalAlpha = 1 - Math.abs(at) * 0.6;
          g.fillStyle = Math.abs(x - 0.5) < 0.07 ? core : (i + d) % 7 === 0 ? rose : main;
          g.fillRect(x * width - 1, mid + at * reach - 1, 2, 2);
        }
      }
      g.globalAlpha = 1;
      if (!reduceMotion()) frame = requestAnimationFrame(draw);
    };

    frame = requestAnimationFrame(draw);
    return () => cancelAnimationFrame(frame);
  }, [speaking]);

  return (
    <canvas
      ref={ref}
      className="top__wave"
      role="img"
      aria-label={speaking ? 'NOVA is speaking' : 'NOVA is listening'}
    />
  );
}
