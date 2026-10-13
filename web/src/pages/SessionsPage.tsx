/**
 * Sessions: every saved conversation (saved after each reply), searchable by
 * what was said. Continue one, delete one, or clear them all.
 */

import { useEffect, useState } from 'react';
import { useNavigate } from 'react-router-dom';
import { ConfirmButton } from '../components/ConfirmButton';
import { Icon } from '../components/Icons';
import type { AgentSession } from '../hooks/useAgentSession';
import { ago } from '../lib/format';
import { api } from '../services/api';
import type { Conversation } from '../services/protocol';

export function SessionsPage({ session }: { session: AgentSession }) {
  const go = useNavigate();
  const [query, setQuery] = useState('');
  const [list, setList] = useState<Conversation[] | null>(null);
  const [note, setNote] = useState<{ text: string; error?: boolean } | null>(null);
  const [working, setWorking] = useState(false);
  const [tick, setTick] = useState(0);

  useEffect(() => {
    let cancelled = false;
    const timer = window.setTimeout(() => {
      api.conversations(200, query.trim() || undefined).then(
        (r) => !cancelled && setList(r.conversations),
        (e: Error) => !cancelled && setNote({ text: e.message, error: true }),
      );
    }, 300);
    return () => {
      cancelled = true;
      window.clearTimeout(timer);
    };
  }, [query, tick, session.turnSeq]);

  const run = (action: Promise<unknown>, done: string, then?: () => void) => {
    setWorking(true);
    action
      .then(
        () => {
          setNote({ text: done });
          then?.();
        },
        (e: Error) => setNote({ text: e.message, error: true }),
      )
      .finally(() => {
        setWorking(false);
        setTick((n) => n + 1);
      });
  };
  const blocked = session.busy || working;
  const why = session.busy ? ' (wait for the current task to finish)' : '';
  const name = (c: Conversation) => c.preview || c.label || 'untitled';

  return (
    <div className="page sessp">
      <div className="page__head">
        <h1>Sessions</h1>
        <p>Every conversation is saved after each reply. Search what was said, continue one, or delete it.</p>
      </div>

      <div className="docs__bar">
        <label className="docs__search">
          <Icon name="search" size={16} />
          <input
            value={query}
            onChange={(e) => setQuery(e.target.value)}
            placeholder="Search inside conversations…"
            aria-label="Search sessions"
          />
        </label>
        <span className="sessp__count">{list ? `${list.length} session${list.length === 1 ? '' : 's'}` : ''}</span>
        <ConfirmButton
          ask="Press again to delete ALL"
          className="ctl ctl--danger"
          disabled={blocked || !list?.length || !!query.trim()}
          title={query.trim() ? 'Clear the search first' : `Delete every saved session${why}`}
          onConfirm={() => run(api.clearSessions(), 'All sessions deleted.')}
        >
          <Icon name="trash" size={15} /> Clear all
        </ConfirmButton>
      </div>
      {note ? (
        <p className={`docs__note${note.error ? ' docs__note--error' : ''}`} role="status">
          {note.text}
        </p>
      ) : null}

      {!list ? (
        <p className="empty">Loading…</p>
      ) : list.length ? (
        <ul className="docs__list">
          {list.map((c) => (
            <li key={c.id} className="docs__row">
              <Icon name="chat" size={20} />
              <button
                type="button"
                className="docs__name"
                disabled={blocked}
                title={`Continue: ${name(c)}`}
                onClick={() => run(api.resumeSession(c.id), `Continued: ${name(c)}`, () => go('/'))}
              >
                <b>{name(c)}</b>
                {c.snippet ? <small>“{c.snippet}”</small> : c.workspace ? <small>{c.workspace}</small> : null}
              </button>
              <span className="docs__meta">
                {c.turns} {c.turns === 1 ? 'turn' : 'turns'} · {ago(c.updated)}
              </span>
              <button
                type="button"
                className="docs__icon"
                disabled={blocked}
                aria-label={`Continue session: ${name(c)}`}
                data-tip={`Continue this session${why}`}
                onClick={() => run(api.resumeSession(c.id), `Continued: ${name(c)}`, () => go('/'))}
              >
                <Icon name="play" size={16} />
              </button>
              <ConfirmButton
                ask="Delete?"
                className="docs__icon docs__icon--danger"
                disabled={blocked}
                aria-label={`Delete session: ${name(c)}`}
                data-tip={`Delete this session${why}`}
                onConfirm={() => run(api.deleteSession(c.id), 'Session deleted.')}
              >
                <Icon name="trash" size={16} />
              </ConfirmButton>
            </li>
          ))}
        </ul>
      ) : (
        <p className="empty">{query.trim() ? 'No conversation mentions that.' : 'No saved sessions yet.'}</p>
      )}
    </div>
  );
}
