/**
 * Animation preference. NOVA's HUD animates by default ("on"), even when the
 * OS asks for reduced motion; "system" follows macOS Reduce Motion instead.
 * Stored per browser; applied as `<html data-motion>` for the CSS.
 */

export type Motion = 'on' | 'system';

const KEY = 'nova.motion';

export function getMotion(): Motion {
  try {
    return localStorage.getItem(KEY) === 'system' ? 'system' : 'on';
  } catch {
    return 'on';
  }
}

export function setMotion(motion: Motion): void {
  try {
    localStorage.setItem(KEY, motion);
  } catch {
    // Private mode: the choice lasts for this page only.
  }
  document.documentElement.dataset.motion = motion;
}

/** True when animation should stand still right now. */
export function reduceMotion(): boolean {
  return (
    document.documentElement.dataset.motion === 'system' &&
    Boolean(window.matchMedia?.('(prefers-reduced-motion: reduce)').matches)
  );
}
