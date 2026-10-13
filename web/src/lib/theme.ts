/**
 * Color theme. Every theme shares one layout (the NOVA look) and differs only
 * in its palette. Stored per browser; applied as `<html data-palette>`, with
 * `data-theme` telling light from dark for the base rules.
 */
import { useSyncExternalStore } from 'react';

export const THEMES = ['nova', 'dark', 'jarvis', 'graphite', 'aurora', 'gold', 'light'] as const;
export type Theme = (typeof THEMES)[number];

/** "dark" and "light" keep their old ids, so a saved choice still applies. */
export const THEME_NAMES: Record<Theme, string> = {
  nova: 'NOVA',
  dark: 'Midnight',
  jarvis: 'JARVIS',
  graphite: 'Graphite',
  aurora: 'Aurora',
  gold: 'Obsidian Gold',
  light: 'Daylight',
};
const valid = (t: string | null | undefined): Theme => THEMES.find((x) => x === t) ?? 'nova';

/** Not the earlier `nova.theme`: every browser has that saved, which would hide the new look. */
const KEY = 'nova.look';
const listeners = new Set<() => void>();

export function getTheme(): Theme {
  try {
    return valid(localStorage.getItem(KEY));
  } catch {
    return 'nova';
  }
}

export function setTheme(theme: Theme): void {
  try {
    localStorage.setItem(KEY, theme);
  } catch {
    // Private mode: the choice lasts for this page only.
  }
  const root = document.documentElement.dataset;
  root.theme = theme === 'light' ? 'light' : 'dark';
  root.look = 'nova';
  root.palette = theme;
  listeners.forEach((l) => l());
}

/** The current theme; re-renders when either toggle changes it. */
export function useTheme(): Theme {
  return useSyncExternalStore(
    (l) => {
      listeners.add(l);
      return () => listeners.delete(l);
    },
    () => valid(document.documentElement.dataset.palette),
  );
}

/** The theme after `t` in the top-bar cycle. */
export const nextTheme = (t: Theme): Theme => THEMES[(THEMES.indexOf(t) + 1) % THEMES.length];
