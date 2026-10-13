/**
 * The dashboard's user profiles, shared by Settings (edit) and the chat
 * (the active user's name and avatar). One fetch, one store, every view in step.
 */
import { useSyncExternalStore } from 'react';
import { api, type UserProfile, type Users } from '../services/api';

let current: Users | null = null;
const listeners = new Set<() => void>();
const emit = () => listeners.forEach((l) => l());

function subscribe(l: () => void) {
  listeners.add(l);
  if (!current) void load();
  return () => listeners.delete(l);
}

export async function load(): Promise<void> {
  current = await api.users().catch(() => current);
  emit();
}

/** Saves the whole list; the store updates only once the server accepted it. */
export async function save(next: Users): Promise<void> {
  current = await api.saveUsers(next);
  emit();
}

export function useUsers(): Users | null {
  return useSyncExternalStore(subscribe, () => current);
}

export function activeUser(users: Users | null): UserProfile | null {
  return users?.users.find((u) => u.id === users.active) ?? null;
}

/** Reads a picked image and shrinks it to a 256 px square JPEG data URL. */
export function toAvatar(file: File): Promise<string> {
  return new Promise((resolve, reject) => {
    const url = URL.createObjectURL(file);
    const img = new Image();
    img.onload = () => {
      const size = 256;
      const side = Math.min(img.width, img.height);
      const canvas = document.createElement('canvas');
      canvas.width = canvas.height = size;
      const ctx = canvas.getContext('2d');
      if (!ctx) return reject(new Error('canvas unavailable'));
      // Centre crop to a square, then scale.
      ctx.drawImage(img, (img.width - side) / 2, (img.height - side) / 2, side, side, 0, 0, size, size);
      URL.revokeObjectURL(url);
      resolve(canvas.toDataURL('image/jpeg', 0.85));
    };
    img.onerror = () => {
      URL.revokeObjectURL(url);
      reject(new Error('that file is not a picture this browser can read'));
    };
    img.src = url;
  });
}
