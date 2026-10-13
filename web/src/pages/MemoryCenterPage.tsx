/**
 * Memory Center: the memory engine's real records, read-only.
 *
 * Reads go through `/api/v1/overview`, which passes `MemoryPolicy`. Writes and
 * deletes stay with the agent's own tools (ask NOVA to remember or forget).
 */

import { useMemo, useState } from 'react';
import { Empty, Panel } from '../components/Hud';
import type { AgentSession } from '../hooks/useAgentSession';
import { useOverview } from '../hooks/useOverview';
import { ago } from '../lib/format';

export function MemoryCenterPage({ session }: { session: AgentSession }) {
  const { overview, error } = useOverview(session.turnSeq);
  const [filter, setFilter] = useState('');
  const memory = overview?.memory;
  const rows = useMemo(() => {
    const needle = filter.trim().toLowerCase();
    const all = memory?.recent ?? [];
    return needle
      ? all.filter(
          (m) =>
            m.text.toLowerCase().includes(needle) ||
            m.category.includes(needle) ||
            m.tags.some((t) => t.toLowerCase().includes(needle)),
        )
      : all;
  }, [memory, filter]);

  return (
    <div className="page">
      <div className="page__head">
        <h1>Memory</h1>
        <p>
          What NOVA remembers: one SQLite engine behind the memory policy gate.
          Ask it to remember or forget something; this view is read-only.
        </p>
      </div>
      {error ? <div className="notice notice--error">{error}</div> : null}

      <div className="stats">
        <Stat label="Engine" value={!memory ? '…' : memory.attached ? 'ONLINE' : 'DETACHED'} />
        <Stat label="Records" value={memory?.total != null ? String(memory.total) : '—'} />
        <Stat label="Shown" value={String(rows.length)} />
      </div>

      <Panel title="Recent memories" tag={`${rows.length}`}>
        <input
          className="field"
          value={filter}
          onChange={(e) => setFilter(e.target.value)}
          placeholder="Filter by text, category or tag…"
          aria-label="Filter memories"
        />
        {rows.length ? (
          <ul className="rows">
            {rows.map((m) => (
              <li className="row row--stack" key={m.id}>
                <span className="row__text">{m.text}</span>
                <span className="row__meta">
                  {m.category} · {ago(m.updated_at)}
                  {m.tags.length ? ` · #${m.tags.join(' #')}` : ''}
                </span>
              </li>
            ))}
          </ul>
        ) : (
          <Empty>
            {memory && !memory.attached
              ? 'The memory engine is not attached (NOVA_MEMORY=0 or attach failed).'
              : 'No memories match.'}
          </Empty>
        )}
      </Panel>
    </div>
  );
}

export function Stat({ label, value }: { label: string; value: string }) {
  return (
    <div className="stat">
      <span className="stat__value">{value}</span>
      <span className="stat__label">{label}</span>
    </div>
  );
}
