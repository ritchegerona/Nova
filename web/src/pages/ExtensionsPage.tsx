/** Plugins, connectors and MCP servers: what NOVA can reach. */
import { useEffect, useState } from 'react';
import { useNavigate } from 'react-router-dom';
import type { AgentSession } from '../hooks/useAgentSession';
import { api, type Extensions } from '../services/api';
import { useComposer } from '../state/composer';

function useExtensions() {
  const [data, setData] = useState<Extensions | null>(null);
  const [error, setError] = useState('');
  useEffect(() => {
    api.extensions().then(setData, (e: Error) => setError(e.message));
  }, []);
  return { data, error };
}

const SHOWN = 60;

export function PluginsPage() {
  const { data, error } = useExtensions();
  const [open, setOpen] = useState('');
  const [query, setQuery] = useState('');
  const go = useNavigate();
  const { prefill } = useComposer();
  const groups = Object.entries(data?.plugins ?? {});
  const words = query.trim().toLowerCase();
  // A search looks through every source; otherwise the opened card is listed.
  const skills = groups
    .filter(([name]) => words || name === open)
    .flatMap(([, list]) => list)
    .filter((s) => !words || `${s.id} ${s.description}`.toLowerCase().includes(words));
  return (
    <div className="page">
      <div className="page__head">
        <h1>Plugins</h1>
        <p>Skills NOVA can read, from its own folder and from the plugins installed for Claude Code on this Mac.</p>
      </div>
      {error ? <p role="alert">{error}</p> : null}
      <input
        className="ext__search"
        type="search"
        value={query}
        onChange={(e) => setQuery(e.target.value)}
        placeholder="Search all skills"
        aria-label="Search all skills"
      />
      {words ? null : (
        <ul className="ext__grid">
          {groups.map(([name, list]) => (
            <li key={name}>
              <button
                type="button"
                className={`panel ext__card ext__pick${open === name ? ' is-on' : ''}`}
                aria-expanded={open === name}
                onClick={() => setOpen(open === name ? '' : name)}
              >
                <h2>{name}</h2>
                <small>
                  {list.length} {list.length === 1 ? 'skill' : 'skills'}
                </small>
              </button>
            </li>
          ))}
        </ul>
      )}
      {words || open ? (
        <ul className="ext__skills" ref={(list) => (words ? undefined : list?.scrollIntoView({ block: 'nearest' }))}>
          {skills.slice(0, SHOWN).map((s) => (
            <li key={s.id} className="panel">
              <div>
                <strong>{s.id}</strong>
                <small>{s.description}</small>
              </div>
              <button
                type="button"
                className="btn"
                onClick={() => {
                  prefill(`Use the skill \`${s.id}\` to `);
                  go('/');
                }}
              >
                Use
              </button>
            </li>
          ))}
          {skills.length > SHOWN ? <li className="empty">{skills.length - SHOWN} more: search to narrow the list.</li> : null}
          {words && !skills.length ? <li className="empty">No skill matches.</li> : null}
        </ul>
      ) : null}
    </div>
  );
}

export function McpPage() {
  const { data, error } = useExtensions();
  const servers = Object.entries(data?.mcp ?? {});
  return (
    <div className="page">
      <div className="page__head">
        <h1>MCP servers</h1>
        <p>
          Connected servers and their tools. To add one, edit <code>{data?.mcp_config ?? 'mcp.json'}</code>, then quit and
          open NOVA again.
        </p>
      </div>
      {error ? <p role="alert">{error}</p> : null}
      {data && !servers.length ? <p className="empty">No MCP server is connected.</p> : null}
      {data?.mcp_failed.length ? (
        <p role="alert">Did not connect: {data.mcp_failed.join(', ')}. Check its command in that file, then reopen NOVA.</p>
      ) : null}
      <ul className="ext__grid">
        {servers.map(([name, tools]) => (
          <li key={name} className="panel ext__card">
            <h2>
              {name}
              <span className="ext__tag">{tools.length} tools</span>
            </h2>
            <details>
              <summary>Show tools</summary>
              <small>{tools.join(', ')}</small>
            </details>
          </li>
        ))}
      </ul>
    </div>
  );
}

const APPS: Array<[string, string, string]> = [
  ['Gmail', 'mail.google.com', 'Read and draft email'],
  ['Google Calendar', 'calendar.google.com', 'Check and plan your schedule'],
  ['Google Drive', 'drive.google.com', 'Find and open your files'],
  ['Facebook', 'facebook.com', 'Posts, pages and messages'],
  ['YouTube', 'youtube.com', 'Search, watch and manage videos'],
  ['GitHub', 'github.com', 'Repositories, issues and pull requests'],
];

export function ConnectorsPage({ session }: { session: AgentSession }) {
  const { data } = useExtensions();
  const go = useNavigate();
  const ready = Boolean(data?.mcp.browser);
  return (
    <div className="page">
      <div className="page__head">
        <h1>Connectors</h1>
        <p>
          NOVA reaches these through its own browser. Sign in once in the window it opens; NOVA never sees your password.
          {data && !ready ? ' The browser MCP server is not connected, so these will not work yet.' : ''}
        </p>
      </div>
      <ul className="ext__grid">
        {APPS.map(([name, site, what]) => {
          // Google's one sign-in covers Gmail, Calendar, Drive and YouTube.
          const on = data?.signed_in.some((s) => site === s || site.endsWith(`.${s}`) || (s === 'google.com' && site === 'youtube.com'));
          return (
            <li key={name} className="panel ext__card">
              <h2>
                {name}
                {on ? <span className="ext__tag">Signed in</span> : null}
              </h2>
              <small>{what}</small>
              <div className="ext__bar">
                <button
                  type="button"
                  className="btn"
                  disabled={!ready}
                  onClick={() => {
                    session.sendMessage(on ? `Open ${site} in your browser.` : `Open ${site} in your browser and wait while I sign in.`);
                    go('/');
                  }}
                >
                  {on ? 'Open' : 'Connect'}
                </button>
              </div>
            </li>
          );
        })}
      </ul>
    </div>
  );
}
