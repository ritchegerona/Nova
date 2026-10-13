/** Automation: tasks NOVA runs by itself at set times. */

import { useState, type FormEvent } from 'react';
import { ConfirmButton } from '../components/ConfirmButton';
import { Empty, Panel } from '../components/Hud';
import type { AgentSession } from '../hooks/useAgentSession';
import { useOverview } from '../hooks/useOverview';
import { ago, until } from '../lib/format';
import { api } from '../services/api';

const STARTERS = [
  ['Daily briefing', 'Brief me on my workspace changes and pending tasks.'],
  ['Health check', 'Run a quick system health check and tell me only if something is wrong.'],
  ['Backup check', 'Check when my last backup was and tell me if it is older than a week.'],
];
const DAYS = ['mon', 'tue', 'wed', 'thu', 'fri', 'sat', 'sun'];

export function AutomationPage({ session }: { session: AgentSession }) {
  const [changed, setChanged] = useState(0);
  const { overview } = useOverview(session.turnSeq + changed);
  const [name, setName] = useState('');
  const [prompt, setPrompt] = useState('');
  const [repeat, setRepeat] = useState('at');
  const [time, setTime] = useState('08:00');
  const [days, setDays] = useState<string[]>([]);
  const [error, setError] = useState('');
  const scheduled = (overview?.tasks ?? []).filter((t) => t.schedule);

  const send = (request: Parameters<typeof api.schedule>[0]) =>
    api.schedule(request).then(
      () => {
        setError('');
        setChanged((n) => n + 1);
        return true;
      },
      (e: Error) => {
        setError(e.message);
        return false;
      },
    );
  const create = (event: FormEvent) => {
    event.preventDefault();
    const schedule = repeat === 'at' ? `at ${time}${days.length ? ` ${days.join(',')}` : ''}` : repeat;
    void send({ action: 'create', name: name || prompt.slice(0, 40), prompt, schedule }).then((ok) => {
      if (!ok) return;
      setName('');
      setPrompt('');
    });
  };

  return (
    <div className="page">
      <div className="page__head">
        <h1>Automation</h1>
        <p>
          Tasks NOVA runs by itself while it is open, on this computer&apos;s clock. A missed time runs once when NOVA is back.
          Anything that changes files or runs commands still waits for your yes.
        </p>
      </div>
      <Panel title="New task">
        <div className="chips">
          {STARTERS.map(([label, text]) => (
            <button
              key={label}
              type="button"
              className="suggest"
              onClick={() => {
                setName(label);
                setPrompt(text);
              }}
            >
              {label}
            </button>
          ))}
        </div>
        <form className="sched" onSubmit={create}>
          <input value={name} onChange={(e) => setName(e.target.value)} placeholder="Name" aria-label="Name" />
          <textarea
            value={prompt}
            onChange={(e) => setPrompt(e.target.value)}
            placeholder="What should NOVA do?"
            aria-label="What should NOVA do?"
            rows={2}
            required
          />
          <div className="sched__when">
            <select value={repeat} onChange={(e) => setRepeat(e.target.value)} aria-label="How often">
              <option value="at">At a time</option>
              <option value="every 30 m">Every 30 minutes</option>
              <option value="hourly">Every hour</option>
            </select>
            {repeat === 'at' ? (
              <>
                <input type="time" value={time} onChange={(e) => setTime(e.target.value)} aria-label="Time" required />
                {DAYS.map((d) => (
                  <label key={d}>
                    <input
                      type="checkbox"
                      checked={days.includes(d)}
                      onChange={() => setDays(days.includes(d) ? days.filter((x) => x !== d) : [...days, d])}
                    />
                    {d}
                  </label>
                ))}
                <small>No day ticked means every day.</small>
              </>
            ) : null}
            <button type="submit" className="btn" disabled={!prompt.trim()}>
              Schedule
            </button>
          </div>
        </form>
        {error ? <p role="alert">{error}</p> : null}
      </Panel>
      <Panel title="Scheduled" tag={`${scheduled.length}`}>
        {scheduled.length ? (
          <ul className="rows">
            {scheduled.map((t) => (
              <li className="row row--stack" key={t.id}>
                <span className="row__text">
                  <strong>{t.name}</strong> {t.prompt}
                </span>
                <span className="row__meta">
                  {t.schedule}, {t.paused ? 'paused' : t.status === 'running' ? 'running now' : `next ${until(t.next_run)}`}
                  {t.result != null ? `, last run ${ago(t.updated_at)}` : ''}
                </span>
                {t.result ? (
                  <details>
                    <summary>Last result</summary>
                    <p>{t.result}</p>
                  </details>
                ) : null}
                <span className="sched__when">
                  <button type="button" className="btn" onClick={() => void send({ action: t.paused ? 'resume' : 'pause', id: t.id })}>
                    {t.paused ? 'Resume' : 'Pause'}
                  </button>
                  <ConfirmButton className="btn" ask="Press again to delete" onConfirm={() => void send({ action: 'delete', id: t.id })}>
                    Delete
                  </ConfirmButton>
                </span>
              </li>
            ))}
          </ul>
        ) : (
          <Empty>Nothing scheduled yet.</Empty>
        )}
      </Panel>
    </div>
  );
}
