/**
 * Agents: the main agent's live model link, every provider it can use (add,
 * check or remove an API key; browse, star and switch models), and quick
 * starts for multi-agent work (the `multi_agent_orchestrate` tool).
 */

import { useCallback, useEffect, useMemo, useState } from 'react';
import { useNavigate } from 'react-router-dom';
import { Empty, Panel } from '../components/Hud';
import type { AgentSession } from '../hooks/useAgentSession';
import { api } from '../services/api';
import type { Providers } from '../services/protocol';
import { useComposer } from '../state/composer';

const TEAM_PROMPTS = [
  ['Architecture review', 'Use multiple agents (architect, engineer, critic) to review the design of '],
  ['Parallel research', 'Use multiple agents in parallel to research and compare '],
  ['Bug hunt', 'Use multiple agents to independently find bugs in '],
];

type Preset = Providers['presets'][number];
type Groups = Array<{ id: string; label: string; models: string[] }>;

export function AgentsPage({ session }: { session: AgentSession }) {
  const [providers, setProviders] = useState<Providers | null>(null);
  const [groups, setGroups] = useState<Groups | null>(null);
  const [favorites, setFavorites] = useState<string[]>([]);
  const [filter, setFilter] = useState<'connected' | 'all'>('connected');
  const [open, setOpen] = useState<string | null>(null);
  const { prefill } = useComposer();
  const go = useNavigate();

  const loadProviders = useCallback(() => api.providers().then(setProviders, () => setProviders(null)), []);
  const loadModels = useCallback((refresh = false) => {
    setGroups(null);
    api.models(refresh).then(
      (m) => {
        setGroups(m.groups);
        setFavorites(m.favorites ?? []);
      },
      () => setGroups([]),
    );
  }, []);
  useEffect(() => {
    void loadProviders();
    loadModels();
  }, [session.status, loadProviders, loadModels]);

  // A key change adds or drops a provider's models: reload both lists.
  const changed = useCallback(() => {
    void loadProviders();
    loadModels(true);
  }, [loadProviders, loadModels]);

  // Keyed, active, or a local server that is up (it served models).
  const isConnected = (p: Preset) =>
    p.key_configured || p.id === providers?.active.preset || (p.local && !!groups?.some((g) => g.id === p.id));
  const shown = (providers?.presets ?? []).filter(
    (p) => filter === 'all' || isConnected(p),
  );
  const connected = (providers?.presets ?? []).filter(isConnected).length;

  return (
    <div className="page">
      <div className="page__head">
        <h1>Agents</h1>
        <p>The main NOVA agent, the AI providers it can use, and multi-agent work.</p>
      </div>
      <div className="grid2">
        <Panel title="Main agent" tag={session.busy ? 'WORKING' : 'READY'}>
          <dl className="kv kv--tight">
            <dt>Provider</dt>
            <dd>{session.provider ?? '—'}</dd>
            <dt>Model</dt>
            <dd>{session.model ?? '—'}</dd>
            <dt>Tool policy</dt>
            <dd>{session.info?.tool_policy ?? '—'}</dd>
            <dt>Memory</dt>
            <dd>{session.info ? (session.info.memory_attached ? 'attached' : 'detached') : '—'}</dd>
            <dt>Switch model</dt>
            <dd>Open a provider below and pick a model, or use the model menu in the top bar.</dd>
          </dl>
        </Panel>
        <Panel title="Multi-agent" tag="ORCHESTRATE">
          <p className="voice-pick__hint" style={{ marginTop: 0 }}>
            NOVA can split work across several agents and merge the result.
          </p>
          <div className="chips">
            {TEAM_PROMPTS.map(([label, prompt]) => (
              <button
                key={label}
                type="button"
                className="suggest"
                onClick={() => {
                  prefill(prompt);
                  go('/');
                }}
              >
                {label}
              </button>
            ))}
          </div>
        </Panel>
      </div>
      <Panel title="AI providers" tag={providers ? `${connected} connected` : ''}>
        <div className="prov__bar">
          <div className="seg" role="tablist" aria-label="Show providers">
            {(['connected', 'all'] as const).map((f) => (
              <button
                key={f}
                type="button"
                role="tab"
                aria-selected={filter === f}
                className={`seg__btn${filter === f ? ' is-on' : ''}`}
                onClick={() => setFilter(f)}
              >
                {f === 'connected' ? 'Connected' : `All (${providers?.presets.length ?? 0})`}
              </button>
            ))}
          </div>
          <button type="button" className="btn" onClick={() => loadModels(true)} disabled={groups === null}>
            {groups === null ? 'Loading models…' : 'Refresh models'}
          </button>
        </div>
        {providers ? (
          shown.length ? (
            <ul className="prov">
              {shown.map((p) => (
                <ProviderRow
                  key={p.id}
                  preset={p}
                  active={p.id === providers.active.preset}
                  activeModel={providers.active.model}
                  open={open === p.id}
                  onToggle={() => setOpen((o) => (o === p.id ? null : p.id))}
                  models={groups?.find((g) => g.id === p.id)?.models ?? (groups === null ? null : [])}
                  favorites={favorites}
                  setFavorites={setFavorites}
                  busy={session.busy}
                  onChanged={changed}
                />
              ))}
            </ul>
          ) : (
            <Empty>No provider has a key yet. Choose “All” and add one.</Empty>
          )
        ) : (
          <Empty>Loading…</Empty>
        )}
      </Panel>
    </div>
  );
}

function ProviderRow({
  preset: p,
  active,
  activeModel,
  open,
  onToggle,
  models,
  favorites,
  setFavorites,
  busy,
  onChanged,
}: {
  preset: Preset;
  active: boolean;
  activeModel: string;
  open: boolean;
  onToggle: () => void;
  models: string[] | null;
  favorites: string[];
  setFavorites: (f: string[]) => void;
  busy: boolean;
  onChanged: () => void;
}) {
  const status = p.local
    ? 'runs on this computer'
    : p.key_source === 'env'
      ? 'key from environment'
      : p.key_source === 'saved'
        ? 'key saved'
        : 'no key';
  return (
    <li className={`prov__item${open ? ' is-open' : ''}${active ? ' is-active' : ''}`}>
      <button type="button" className="prov__head" aria-expanded={open} onClick={onToggle}>
        <span className={`dot${p.key_configured || p.local ? ' is-ok' : ''}`} aria-hidden="true" />
        <span className="prov__name">{p.label}</span>
        {active ? <span className="prov__badge">active · {activeModel}</span> : null}
        <span className="prov__status">{status}</span>
        {models && models.length ? <span className="prov__count">{models.length} models</span> : null}
        <span className="prov__chev" aria-hidden="true">
          {open ? '▴' : '▾'}
        </span>
      </button>
      {open ? (
        <div className="prov__body">
          {p.local ? (
            <p className="voice-pick__hint">
              No key needed. Start {p.label} on this computer ({p.base_url}) and its models appear here.
            </p>
          ) : (
            <KeyForm preset={p} busy={busy && active} onChanged={onChanged} />
          )}
          <ModelList
            provider={p.id}
            label={p.label}
            models={models}
            active={active}
            activeModel={activeModel}
            favorites={favorites}
            setFavorites={setFavorites}
            busy={busy}
            onChanged={onChanged}
          />
        </div>
      ) : null}
    </li>
  );
}

function KeyForm({ preset: p, busy, onChanged }: { preset: Preset; busy: boolean; onChanged: () => void }) {
  const [key, setKey] = useState('');
  const [state, setState] = useState<'idle' | 'checking' | 'failed'>('idle');
  const [note, setNote] = useState('');

  const save = async (anyway: boolean) => {
    setState('checking');
    setNote(anyway ? 'Saving…' : 'Checking the key with the provider…');
    try {
      const r = await api.saveProviderKey(p.id, key, anyway);
      setKey('');
      setState('idle');
      setNote(r.checked ? `Saved. The key works: ${r.models} models available.` : 'Saved without a check.');
      onChanged();
    } catch (e) {
      setState('failed');
      setNote(`${(e as Error).message}. Nothing was saved.`);
    }
  };
  const remove = async () => {
    try {
      await api.removeProviderKey(p.id);
      setNote('Key removed.');
      onChanged();
    } catch (e) {
      setNote((e as Error).message);
    }
  };

  return (
    <form
      className="prov__key"
      onSubmit={(e) => {
        e.preventDefault();
        if (key.trim()) void save(false);
      }}
    >
      <label className="prov__label" htmlFor={`key-${p.id}`}>
        API key
      </label>
      <div className="prov__keyrow">
        <input
          id={`key-${p.id}`}
          className="field"
          type="password"
          autoComplete="off"
          spellCheck={false}
          placeholder={p.key_configured ? 'Paste a new key to replace the saved one' : `Paste your ${p.label} API key`}
          value={key}
          onChange={(e) => {
            setKey(e.target.value);
            if (state === 'failed') setState('idle');
          }}
          disabled={busy || state === 'checking'}
        />
        <button type="submit" className="btn btn--primary" disabled={busy || !key.trim() || state === 'checking'}>
          Save &amp; check
        </button>
        {state === 'failed' ? (
          <button type="button" className="btn" onClick={() => void save(true)}>
            Save anyway
          </button>
        ) : null}
        {p.key_source === 'saved' ? (
          <button type="button" className="btn btn--danger" disabled={busy} onClick={() => void remove()}>
            Remove key
          </button>
        ) : null}
      </div>
      <p className="voice-pick__hint">
        {note ||
          (p.key_source === 'env'
            ? 'A key is set in your environment; it is used before any key saved here.'
            : 'Saved in your NOVA config on this computer (private to you). It is never shown again.')}
        {busy ? ' NOVA is working: change this key when the task ends.' : ''}
      </p>
      {/* Some providers list models without a key; then the check only proves they can be reached. */}
    </form>
  );
}

function ModelList({
  provider,
  label,
  models,
  active,
  activeModel,
  favorites,
  setFavorites,
  busy,
  onChanged,
}: {
  provider: string;
  label: string;
  models: string[] | null;
  active: boolean;
  activeModel: string;
  favorites: string[];
  setFavorites: (f: string[]) => void;
  busy: boolean;
  onChanged: () => void;
}) {
  const [q, setQ] = useState('');
  const [note, setNote] = useState('');
  const fav = useMemo(() => new Set(favorites.map((f) => f.toLowerCase())), [favorites]);
  const list = useMemo(() => {
    const needle = q.trim().toLowerCase();
    const hits = (models ?? []).filter((m) => !needle || m.toLowerCase().includes(needle));
    // Starred first, then A–Z (the server already sorts).
    return [...hits.filter((m) => fav.has(m.toLowerCase())), ...hits.filter((m) => !fav.has(m.toLowerCase()))];
  }, [models, q, fav]);

  if (models === null) return <p className="voice-pick__hint">Loading models…</p>;
  if (!models.length)
    return (
      <p className="voice-pick__hint">No models yet: {label} needs a working key (or to be running) before its models show.</p>
    );

  const use = async (model: string) => {
    setNote(`Switching to ${model}…`);
    try {
      const r = await api.setModel(provider, model);
      setNote(r.note);
      onChanged();
    } catch (e) {
      setNote((e as Error).message);
    }
  };
  const star = async (model: string) => {
    try {
      setFavorites((await api.toggleFavorite(model)).favorites);
    } catch (e) {
      setNote((e as Error).message);
    }
  };

  return (
    <div className="prov__models">
      <div className="prov__keyrow">
        <input
          className="field"
          type="search"
          placeholder={`Search ${models.length} models`}
          value={q}
          onChange={(e) => setQ(e.target.value)}
          aria-label={`Search ${label} models`}
        />
      </div>
      <ul className="prov__mlist">
        {list.slice(0, 200).map((m) => {
          const current = active && m === activeModel;
          const starred = fav.has(m.toLowerCase());
          return (
            <li key={m} className={`prov__model${current ? ' is-current' : ''}`}>
              <button
                type="button"
                className={`prov__star${starred ? ' is-on' : ''}`}
                aria-pressed={starred}
                aria-label={starred ? `Unstar ${m}` : `Star ${m}`}
                onClick={() => void star(m)}
              >
                {starred ? '★' : '☆'}
              </button>
              <span className="prov__mname">{m}</span>
              {current ? (
                <span className="prov__badge">in use</span>
              ) : (
                <button type="button" className="btn" disabled={busy} onClick={() => void use(m)}>
                  Use
                </button>
              )}
            </li>
          );
        })}
      </ul>
      {list.length > 200 ? <p className="voice-pick__hint">Showing 200 of {list.length}. Search to narrow it down.</p> : null}
      {note ? (
        <p className="voice-pick__note" role="status">
          {note}
        </p>
      ) : null}
    </div>
  );
}
