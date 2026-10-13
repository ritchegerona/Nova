/**
 * View density: "comfortable" (default) or "compact" (the whole UI drawn
 * smaller). Stored per browser; applied as `<html data-density>` for the CSS.
 */
import { useSyncExternalStore } from 'react';

export type Density = 'comfortable' | 'compact';

const KEY = 'nova.density';
const listeners = new Set<() => void>();

export function getDensity(): Density {
  try {
    return localStorage.getItem(KEY) === 'compact' ? 'compact' : 'comfortable';
  } catch {
    return 'comfortable';
  }
}

export function setDensity(density: Density): void {
  try {
    localStorage.setItem(KEY, density);
  } catch {
    // Private mode: the choice lasts for this page only.
  }
  document.documentElement.dataset.density = density;
  listeners.forEach((l) => l());
}

/** The current density; re-renders when either toggle changes it. */
export function useDensity(): Density {
  return useSyncExternalStore(
    (l) => {
      listeners.add(l);
      return () => listeners.delete(l);
    },
    () => (document.documentElement.dataset.density === 'compact' ? 'compact' : 'comfortable'),
  );
}
