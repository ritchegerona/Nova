/**
 * What the agent is aware of: workspace files, tasks and their schedules,
 * memory, the prompt queue and recent sessions. Real backend data only
 * (`/api/v1/overview`, `/api/v1/conversations`); refreshed after each finished
 * turn and every 30 s, since a turn is what usually changes it.
 */

import { useEffect, useState } from 'react';
import { api } from '../services/api';
import type { Conversation, Overview } from '../services/protocol';

const REFRESH_MS = 30_000;

export function useOverview(refreshKey: unknown) {
  const [overview, setOverview] = useState<Overview | null>(null);
  const [sessions, setSessions] = useState<Conversation[] | null>(null);
  const [error, setError] = useState<string | null>(null);
  const [tick, setTick] = useState(0);

  useEffect(() => {
    const timer = window.setInterval(() => setTick((n) => n + 1), REFRESH_MS);
    return () => window.clearInterval(timer);
  }, []);

  useEffect(() => {
    let cancelled = false;
    Promise.all([api.overview(), api.conversations(8).catch(() => null)])
      .then(([o, c]) => {
        if (cancelled) return;
        setOverview(o);
        if (c) setSessions(c.conversations);
        setError(null);
      })
      .catch((e) => {
        if (!cancelled) setError(String(e));
      });
    return () => {
      cancelled = true;
    };
  }, [refreshKey, tick]);

  const reload = () => setTick((n) => n + 1);
  return { overview, sessions, error, reload };
}
