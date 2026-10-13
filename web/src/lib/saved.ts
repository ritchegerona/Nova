/** Small lists the dashboard remembers in this browser: pinned chats and projects. */
import { useSyncExternalStore } from 'react';

export interface Project {
  path: string;
  name: string;
}

function store<T>(key: string) {
  const listeners = new Set<() => void>();
  let cache: T[] | null = null;
  const read = (): T[] => {
    if (cache) return cache;
    try {
      const saved: unknown = JSON.parse(localStorage.getItem(key) ?? '[]');
      cache = Array.isArray(saved) ? (saved as T[]) : [];
    } catch {
      cache = [];
    }
    return cache;
  };
  const write = (list: T[]) => {
    cache = list;
    try {
      localStorage.setItem(key, JSON.stringify(list));
    } catch {
      // Private mode: the list lasts for this page only.
    }
    listeners.forEach((l) => l());
  };
  const subscribe = (l: () => void) => {
    listeners.add(l);
    return () => listeners.delete(l);
  };
  return function useList(): [T[], (list: T[]) => void] {
    return [useSyncExternalStore(subscribe, read), write];
  };
}

export const usePins = store<string>('nova.pins');
export const useProjects = store<Project>('nova.projects');

export const folderName = (path: string) => path.split('/').filter(Boolean).pop() ?? path;
