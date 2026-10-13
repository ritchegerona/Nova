/** Small display helpers shared by the HUD panels. */

/** "3m ago" style age from unix seconds (or ms when `ms` is set). */
export function ago(at: number, ms = false): string {
  if (!at) return '—';
  const secs = Math.max(0, Math.round((Date.now() - (ms ? at : at * 1000)) / 1000));
  if (secs < 60) return `${secs}s ago`;
  if (secs < 3600) return `${Math.floor(secs / 60)}m ago`;
  if (secs < 86400) return `${Math.floor(secs / 3600)}h ago`;
  return `${Math.floor(secs / 86400)}d ago`;
}

/** "in 2h" for a future unix-seconds time, "due" once it has passed. */
export function until(at: number | null): string {
  if (!at) return '';
  const secs = Math.round(at - Date.now() / 1000);
  if (secs <= 0) return 'due';
  if (secs < 3600) return `in ${Math.ceil(secs / 60)}m`;
  if (secs < 86400) return `in ${Math.round(secs / 3600)}h`;
  return `in ${Math.round(secs / 86400)}d`;
}

export function bytes(n: number): string {
  if (n < 1024) return `${n} B`;
  if (n < 1024 ** 2) return `${(n / 1024).toFixed(1)} KB`;
  if (n < 1024 ** 3) return `${(n / 1024 ** 2).toFixed(1)} MB`;
  return `${(n / 1024 ** 3).toFixed(1)} GB`;
}
