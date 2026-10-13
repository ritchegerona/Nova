/**
 * Tasks: the agent's real task queue (with schedules), prompts waiting behind
 * the current turn, saved sessions, and the live turn/provider state.
 */

import { useEffect, useState } from 'react';
import { Empty, Panel } from '../components/Hud';
import type { AgentSession } from '../hooks/useAgentSession';
import { useOverview } from '../hooks/useOverview';
import { ago, until } from '../lib/format';
import { api } from '../services/api';
import type { Providers } from '../services/protocol';
import { Stat } from './MemoryCenterPage';

export function AgentOpsPage({ session }: { session: AgentSession }) {
  const { overview, sessions, error } = useOverview(session.turnSeq);
  const [providers, setProviders] = useState<Providers | null>(null);

  useEffect(() => {
    api.providers().then(setProviders).catch(() => setProviders(null));
  }, [session.status]);

  const tasks = overview?.tasks ?? [];
  const scheduled = tasks.filter((t) => t.schedule);
  const count = (s: string) => tasks.filter((t) => t.status === s).length;

  return (
    <div className="page">
      <div className="page__head">
        <h1>Tasks & Operations</h1>
        <p>The agent's own task queue and schedules, read live. Ask NOVA to add or schedule a task.</p>
      </div>
      {error ? <div className="notice notice--error">{error}</div> : null}

      <div className="stats">
        <Stat label="Turn" value={session.busy ? 'RUNNING' : 'IDLE'} />
        <Stat label="Pending" value={String(count('pending'))} />
        <Stat label="Scheduled" value={String(scheduled.length)} />
        <Stat label="Done" value={String(count('done'))} />
        <Stat label="Failed" value={String(count('failed'))} />
      </div>

      <div className="grid2">
        <Panel title="Schedules" tag={`${scheduled.length}`}>
          {scheduled.length ? (
            <ul className="rows">
              {scheduled.map((t) => (
                <li className="row row--stack" key={t.id}>
                  <span className="row__text">{t.prompt}</span>
                  <span className="row__meta">
                    ⟳ {t.schedule} · next {until(t.next_run) || '—'} · {t.status}
                  </span>
                </li>
              ))}
            </ul>
          ) : (
            <Empty>No scheduled tasks.</Empty>
          )}
        </Panel>

        <Panel title="Queue" tag={`${overview?.queue.length ?? 0}`}>
          {overview?.queue.length ? (
            <ul className="rows">
              {overview.queue.map((q, i) => (
                <li className="row" key={i}>
                  <span className="badge badge--warn">#{i + 1}</span>
                  <span className="row__text">{q}</span>
                </li>
              ))}
            </ul>
          ) : (
            <Empty>Nothing waiting behind the current turn.</Empty>
          )}
          <button
            type="button"
            className="ctl ctl--danger"
            onClick={session.interrupt}
            disabled={!session.busy}
            style={{ marginTop: 12 }}
          >
            INTERRUPT TURN
          </button>
        </Panel>
      </div>

      <Panel title="All tasks" tag={`${tasks.length}`}>
        {tasks.length ? (
          <ul className="rows">
            {tasks.map((t) => (
              <li className="row" key={t.id}>
                <span className={`badge badge--${t.status === 'done' ? 'ok' : t.status === 'failed' ? 'bad' : t.status === 'running' ? 'live' : 'dim'}`}>
                  {t.status}
                </span>
                <span className="row__text" title={t.prompt}>
                  {t.prompt}
                </span>
                <span className="row__meta">{ago(t.updated_at)}</span>
              </li>
            ))}
          </ul>
        ) : (
          <Empty>The task queue is empty.</Empty>
        )}
      </Panel>

      <div className="grid2">
        <Panel title="Saved sessions" tag={`${sessions?.length ?? 0}`}>
          {sessions?.length ? (
            <ul className="rows">
              {sessions.map((c) => (
                <li className="row row--stack" key={c.path}>
                  <span className="row__text">{c.label || c.preview || 'untitled'}</span>
                  <span className="row__meta">
                    {c.turns} turns · {ago(c.updated)}
                    {c.workspace ? ` · ${c.workspace}` : ''}
                  </span>
                </li>
              ))}
            </ul>
          ) : (
            <Empty>No saved sessions.</Empty>
          )}
        </Panel>
        <Panel title="Model link">
          {providers ? (
            <dl className="kv kv--tight">
              <dt>Provider</dt>
              <dd>{providers.active.provider}</dd>
              <dt>Model</dt>
              <dd>{providers.active.model}</dd>
              <dt>Endpoint</dt>
              <dd>{providers.active.base_url}</dd>
              <dt>Key</dt>
              <dd>{providers.active.key_configured ? 'configured' : 'missing'}</dd>
              <dt>Policy</dt>
              <dd>{session.info?.tool_policy ?? '—'}</dd>
              <dt>Presets</dt>
              <dd>{providers.presets.length}</dd>
            </dl>
          ) : (
            <Empty>Loading…</Empty>
          )}
        </Panel>
      </div>
    </div>
  );
}
