/**
 * The NOVA star: a slowly turning ball of particles with spiral arms. It reads
 * what NOVA is doing from its `.core` parent (`data-state`, `data-mood` and the
 * voice `--level`), so it takes no props:
 *
 * idle turns slowly, listening opens up, thinking and running tools pull in and
 * spin fast, speaking pulses with the voice, a finished turn bursts once, and
 * an error turns it rose. Colours come from the `--star-*` tokens.
 */

import { useEffect, useRef } from 'react';
import { reduceMotion } from '../lib/motion';
import { project, starPoints } from '../lib/star';

const POINTS = starPoints(800);

type Pose = 'standby' | 'listening' | 'speaking' | 'thinking' | 'found' | 'asleep';

/** How far the star opens and how fast it turns (radians per second). */
const POSES: Record<Pose, { radius: number; spin: number }> = {
  standby: { radius: 1, spin: 0.12 },
  listening: { radius: 1.12, spin: 0.2 },
  speaking: { radius: 1.05, spin: 0.3 },
  thinking: { radius: 0.68, spin: 1.5 },
  found: { radius: 1.2, spin: 0.25 },
  asleep: { radius: 0.86, spin: 0.04 },
};

function poseOf(core: HTMLElement | null): Pose {
  const state = core?.dataset.state;
  if (state === 'listening' || state === 'speaking') return state;
  if (state === 'thinking' || state === 'executing' || state === 'transcribing') return 'thinking';
  if (core?.dataset.mood === 'happy') return 'found';
  if (core?.dataset.mood === 'sleepy') return 'asleep';
  return 'standby';
}

const isError = (core: HTMLElement | null) => core?.dataset.state === 'error' || core?.dataset.mood === 'sad';
const numberVar = (el: HTMLElement | null, name: string) => parseFloat(el?.style.getPropertyValue(name) ?? '') || 0;

/** `#rrggbb` with an alpha from 0 to 1. */
const alpha = (hex: string, a: number) => hex + Math.round(a * 255).toString(16).padStart(2, '0');

export function Mascot() {
  const ref = useRef<HTMLCanvasElement>(null);

  useEffect(() => {
    const canvas = ref.current;
    const g = canvas?.getContext('2d');
    if (!canvas || !g) return;
    const core = canvas.closest<HTMLElement>('.core');
    const root = document.documentElement;

    let colors = ['#8ff0e2', '#ff6680', '#fff1d9'];
    let additive = true;
    let width = 0;
    let height = 0;
    let onScreen = true;
    let frame = 0;
    let last = 0;
    let time = 0;
    let angle = 0;
    let radius = 1;
    let spin = POSES.standby.spin;
    let burst = 0;
    let turn = 0;
    let tilt = 0.3;
    let pose: Pose = poseOf(core);

    const readTokens = () => {
      const css = getComputedStyle(canvas);
      const token = (name: string, fallback: string) => css.getPropertyValue(name).trim() || fallback;
      colors = [token('--star-main', colors[0]), token('--star-rose', colors[1]), token('--star-core', colors[2])];
      additive = token('--star-blend', 'add') === 'add';
    };

    const resize = () => {
      width = canvas.clientWidth;
      height = canvas.clientHeight;
      // The on-screen size also counts CSS zoom and scale (compact view, voice mode).
      const zoom = width ? Math.max(1, canvas.getBoundingClientRect().width / width) : 1;
      const ratio = Math.min(3, (window.devicePixelRatio || 1) * zoom);
      canvas.width = Math.round(width * ratio);
      canvas.height = Math.round(height * ratio);
      g.setTransform(ratio, 0, 0, ratio, 0, 0);
    };

    const draw = () => {
      g.globalCompositeOperation = 'source-over';
      g.clearRect(0, 0, width, height);
      const error = isError(core);
      const level = numberVar(core, '--level');
      const cx = width / 2;
      const cy = height / 2;
      const R = Math.min(width, height) * 0.27 * radius;
      const flare = burst * (1 - burst) * 4;

      const main = error ? colors[1] : colors[0];
      const glow = g.createRadialGradient(cx, cy, 0, cx, cy, R * (1.5 + flare * 0.7 + level * 0.4));
      glow.addColorStop(0, colors[2]);
      glow.addColorStop(0.09, alpha(colors[2], 0.8));
      glow.addColorStop(0.22, alpha(colors[1], 0.55));
      glow.addColorStop(0.55, alpha(main, 0.13));
      glow.addColorStop(1, alpha(main, 0));
      g.fillStyle = glow;
      g.fillRect(0, 0, width, height);

      if (additive) g.globalCompositeOperation = 'lighter';
      const cos = Math.cos(angle + turn);
      const sin = Math.sin(angle + turn);
      const voice = pose === 'listening' || pose === 'speaking';
      for (const p of POINTS) {
        const wobble = voice
          ? (0.05 + level * 0.22) * Math.sin(time * 7 + p.y * 9)
          : 0.03 * Math.sin(time * 1.4 + p.seed * 20);
        const at = project(p, cos, sin, tilt, p.reach + wobble + flare * p.seed * 5);
        const size = 0.6 + at.depth * 1.2;
        g.globalAlpha = Math.min(1, Math.max(0.12, at.depth * 0.95));
        g.fillStyle = error && p.tone === 0 ? colors[1] : colors[p.tone];
        g.fillRect(cx + at.x * R - size / 2, cy + at.y * R - size / 2, size, size);
      }
      g.globalAlpha = 1;
    };

    const step = (now: number) => {
      const dt = Math.min(0.05, (now - last) / 1000);
      last = now;
      time += dt;
      const next = poseOf(core);
      if (next !== pose) {
        if (next === 'found') burst = 1;
        pose = next;
      }
      const goal = POSES[pose];
      radius += (goal.radius - radius) * Math.min(1, dt * 4);
      spin += (goal.spin - spin) * Math.min(1, dt * 3);
      burst = Math.max(0, burst - dt * 0.7);
      angle += spin * dt;
      // Leans a little toward the pointer.
      turn += (numberVar(core, '--lx') * 0.03 - turn) * Math.min(1, dt * 3);
      tilt += (0.3 + numberVar(core, '--ly') * 0.03 - tilt) * Math.min(1, dt * 3);
      draw();
      frame = requestAnimationFrame(step);
    };

    /** Runs the loop only while the star can be seen and motion is wanted; otherwise one still frame. */
    const restart = () => {
      cancelAnimationFrame(frame);
      if (!onScreen || document.hidden) return;
      if (reduceMotion()) {
        pose = poseOf(core);
        radius = POSES[pose].radius;
        burst = 0;
        draw();
        return;
      }
      last = performance.now();
      frame = requestAnimationFrame(step);
    };

    const refresh = () => {
      readTokens();
      resize();
      restart();
    };
    const sizes = new ResizeObserver(() => {
      resize();
      restart();
    });
    const visible = new IntersectionObserver(([entry]) => {
      onScreen = entry.isIntersecting;
      restart();
    });
    const settings = new MutationObserver(refresh);
    // A still star has no loop to notice a new state, so it redraws on change.
    const states = new MutationObserver(() => {
      if (reduceMotion()) restart();
    });
    const system = window.matchMedia('(prefers-reduced-motion: reduce)');

    refresh();
    sizes.observe(canvas);
    visible.observe(canvas);
    settings.observe(root, { attributes: true, attributeFilter: ['data-theme', 'data-palette', 'data-motion', 'data-density'] });
    if (core) states.observe(core, { attributes: true, attributeFilter: ['data-state', 'data-mood'] });
    system.addEventListener('change', restart);
    document.addEventListener('visibilitychange', restart);
    return () => {
      cancelAnimationFrame(frame);
      sizes.disconnect();
      visible.disconnect();
      settings.disconnect();
      states.disconnect();
      system.removeEventListener('change', restart);
      document.removeEventListener('visibilitychange', restart);
    };
  }, []);

  return <canvas ref={ref} className="star" aria-hidden="true" />;
}
