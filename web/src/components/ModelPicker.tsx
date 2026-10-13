import { useEffect, useRef, useState, type KeyboardEvent as ReactKeyboardEvent } from 'react';
import type { AgentSession } from '../hooks/useAgentSession';
import { api } from '../services/api';
import { Icon } from './Icons';

type ModelGroups = Awaited<ReturnType<typeof api.models>>['groups'];

/**
 * The active model, in the top bar, with a picker of every model the
 * configured providers serve. Lives in the header so it stays visible (and
 * the hero stays uncluttered) in compact mode.
 */
export function ModelPicker({ session }: { session: AgentSession }) {
  const [open, setOpen] = useState(false);
  const [groups, setGroups] = useState<ModelGroups | null>(null);
  const [active, setActive] = useState<{ preset: string; model: string } | null>(null);
  const [query, setQuery] = useState('');
  const [note, setNote] = useState('');
  const [switching, setSwitching] = useState(false);
  const [refresh, setRefresh] = useState(false);

  // Loads on mount (not on first open), so the list is ready when clicked.
  useEffect(() => {
    if (groups) return;
    setNote('');
    api.models(refresh).then(
      (r) => {
        setGroups(r.groups);
        setActive(r.active);
      },
      (e: Error) => setNote(`Could not list models: ${e.message}`),
    );
  }, [groups, refresh]);

  const pick = (provider: string, model: string) => {
    setSwitching(true);
    setNote(`Switching to ${model}…`);
    api.setModel(provider, model).then(
      (r) => {
        setActive({ preset: r.preset, model: r.model });
        setNote('');
        setOpen(false);
        session.refreshStatus();
        session.log('system', `Model switched: ${r.model} · ${r.provider}`);
      },
      (e: Error) => setNote(e.message),
    ).finally(() => setSwitching(false));
  };

  // Show the active model once per opening. A scrolling ref would run again on
  // every redraw and keep pulling the list back while it is being scrolled.
  const list = useRef<HTMLDivElement>(null);
  const placed = useRef(false);
  useEffect(() => {
    if (!open) {
      placed.current = false;
      return;
    }
    const current = list.current?.querySelector('.model__opt.is-current');
    if (placed.current || !current) return;
    placed.current = true;
    current.scrollIntoView({ block: 'center' });
  }, [open, groups]);

  const q = query.trim().toLowerCase();
  const shown = (groups ?? [])
    .map((g) => ({ ...g, models: g.models.filter((m) => !q || m.toLowerCase().includes(q) || g.label.toLowerCase().includes(q)) }))
    .filter((g) => g.models.length);

  // Close on a click elsewhere or Escape, as a header dropdown should.
  const root = useRef<HTMLDivElement>(null);
  useEffect(() => {
    if (!open) return;
    const away = (e: MouseEvent) => {
      if (!root.current?.contains(e.target as Node)) setOpen(false);
    };
    const esc = (e: globalThis.KeyboardEvent) => {
      if (e.key === 'Escape') setOpen(false);
    };
    document.addEventListener('mousedown', away);
    document.addEventListener('keydown', esc);
    return () => {
      document.removeEventListener('mousedown', away);
      document.removeEventListener('keydown', esc);
    };
  }, [open]);

  // Up/Down walks the search box and the selectable models; Enter on a
  // focused model button picks it (native button behavior).
  const arrows = (e: ReactKeyboardEvent<HTMLDivElement>) => {
    if (e.key !== 'ArrowDown' && e.key !== 'ArrowUp') return;
    const stops = Array.from(
      e.currentTarget.querySelectorAll<HTMLElement>('.model__search, .model__opt:not(:disabled)'),
    );
    if (stops.length < 2) return;
    e.preventDefault();
    const at = stops.indexOf(document.activeElement as HTMLElement);
    const next = e.key === 'ArrowDown' ? (at + 1) % stops.length : (at - 1 + stops.length) % stops.length;
    stops[next].focus();
    stops[next].scrollIntoView({ block: 'nearest' });
  };

  return (
    <div className="mpick" ref={root}>
      <button
        type="button"
        className="pill pill--model mpick__btn"
        aria-expanded={open}
        aria-label={`Active model: ${session.model ?? 'connecting'}. Click to switch`}
        title={`Active model: ${session.provider ?? ''} · ${session.model ?? 'connecting…'} (click to switch)`}
        onClick={() => setOpen((o) => !o)}
      >
        <Icon name="cube" size={14} />
        {session.provider ? <span className="mpick__prov">{session.provider} ·</span> : null}
        <span className="mpick__model">{session.model ?? 'connecting…'}</span>
        <span className={`model__chev${open ? ' is-open' : ''}`}>
          <Icon name="chevron" size={14} />
        </span>
      </button>
      {open ? (
        <div className="model__more model__picker" role="dialog" aria-label="Choose a model" onKeyDown={arrows}>
          <input
            className="model__search"
            value={query}
            onChange={(e) => setQuery(e.target.value)}
            placeholder="Search models…"
            aria-label="Search models"
            autoFocus
          />
          {session.busy ? <p className="model__note">NOVA is working; you can switch when the task ends.</p> : null}
          {note ? <p className="model__note">{note}</p> : null}
          {!groups && !note ? <p className="model__note">Asking your providers for their models…</p> : null}
          {groups && !shown.length ? <p className="model__note">No models match.</p> : null}
          <div className="model__list" ref={list}>
            {shown.map((g) => (
              <section key={g.id}>
                <h4>{g.label}</h4>
                {g.models.map((m) => {
                  const current = active?.preset === g.id && active.model === m;
                  return (
                    <button
                      key={m}
                      type="button"
                      className={`model__opt${current ? ' is-current' : ''}`}
                      disabled={switching || session.busy || current}
                      onClick={() => pick(g.id, m)}
                      title={m}
                    >
                      {m}
                      {current ? <span>active</span> : null}
                    </button>
                  );
                })}
              </section>
            ))}
          </div>
          <button type="button" className="model__reload" onClick={() => {
              setRefresh(true);
              setGroups(null);
            }} disabled={!groups}>
            Refresh list
          </button>
        </div>
      ) : null}
    </div>
  );
}
