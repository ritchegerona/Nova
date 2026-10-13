/**
 * Application shell: top bar (brand, workspace, live status, clock, alerts)
 * and the sidebar, which is the one navigation. Every page reads real
 * backend state.
 *
 * Keyboard (no Alt needed): hold Space (when not typing) to talk, release to
 * stop and send; Esc stops the turn and any reply being read aloud.
 */

import { useEffect, useState } from 'react';
import { Link, NavLink, Route, Routes } from 'react-router-dom';
import { Emblem } from './components/Emblem';
import { Icon, type IconName } from './components/Icons';
import { ModelPicker } from './components/ModelPicker';
import { VoiceWave } from './components/VoiceWave';
import { useAgentSession, type AgentSession } from './hooks/useAgentSession';
import { AgentOpsPage } from './pages/AgentOpsPage';
import { AgentsPage } from './pages/AgentsPage';
import { AutomationPage } from './pages/AutomationPage';
import { CommandPage } from './pages/CommandPage';
import { PermissionPrompt } from './components/PermissionPrompt';
import { DocumentsPage } from './pages/DocumentsPage';
import { MemoryCenterPage } from './pages/MemoryCenterPage';
import { SessionsPage } from './pages/SessionsPage';
import { SettingsPage } from './pages/SettingsPage';
import { ToolsPage } from './pages/ToolsPage';
import { ChatList } from './components/ChatList';
import { ProjectsPage } from './pages/ProjectsPage';
import { ConnectorsPage, McpPage, PluginsPage } from './pages/ExtensionsPage';
import { SideResizer } from './components/SideResizer';
import { VoiceCenterPage } from './pages/VoiceCenterPage';
import { VoiceModePage } from './pages/VoiceModePage';
import { WorkspacePage } from './pages/WorkspacePage';
import { api } from './services/api';
import type { Overview } from './services/protocol';
import { ComposerProvider } from './state/composer';
import { setDensity, useDensity } from './lib/density';
import { THEME_NAMES, nextTheme, setTheme, useTheme } from './lib/theme';
import { talkPress, talkRelease } from './lib/talk';

type NavItem = { to: string; label: string; icon: IconName };

const NAV: NavItem[] = [
  { to: '/', label: 'Command', icon: 'home' },
  { to: '/projects', label: 'Projects', icon: 'output' },
  { to: '/plugins', label: 'Plugins', icon: 'puzzle' },
  { to: '/connectors', label: 'Connectors', icon: 'plug' },
  { to: '/mcp', label: 'MCP', icon: 'server' },
  { to: '/settings', label: 'Systems', icon: 'gear' },
];

/** Folded under "More" so the chat list has room. */
const MORE: NavItem[] = [
  { to: '/agents', label: 'Agents', icon: 'agents' },
  { to: '/operations', label: 'Tasks', icon: 'tasks' },
  { to: '/workspace', label: 'Workspace', icon: 'folder' },
  { to: '/documents', label: 'Documents', icon: 'doc' },
  { to: '/sessions', label: 'Sessions', icon: 'clock' },
  { to: '/memory', label: 'Memory', icon: 'memory' },
  { to: '/tools', label: 'Tools', icon: 'tools' },
  { to: '/voice', label: 'Voice', icon: 'mic' },
  { to: '/automation', label: 'Automation', icon: 'bolt' },
];

export function AppShell() {
  const session = useAgentSession();
  useHotkeys(session);
  return (
    <ComposerProvider>
      <div className="app">
        <TopBar session={session} />
        <Sidebar session={session} />
        <SideResizer />
        <main className="app__main">
          <Routes>
            <Route path="/" element={<CommandPage session={session} />} />
            <Route path="/agents" element={<AgentsPage session={session} />} />
            <Route path="/operations" element={<AgentOpsPage session={session} />} />
            <Route path="/workspace" element={<WorkspacePage session={session} />} />
            <Route path="/documents" element={<DocumentsPage session={session} />} />
            <Route path="/sessions" element={<SessionsPage session={session} />} />
            <Route path="/memory" element={<MemoryCenterPage session={session} />} />
            <Route path="/tools" element={<ToolsPage />} />
            <Route path="/projects" element={<ProjectsPage session={session} />} />
            <Route path="/plugins" element={<PluginsPage />} />
            <Route path="/connectors" element={<ConnectorsPage session={session} />} />
            <Route path="/mcp" element={<McpPage />} />
            <Route path="/voice" element={<VoiceCenterPage session={session} />} />
            <Route path="/voice/full" element={<VoiceModePage session={session} />} />
            <Route path="/automation" element={<AutomationPage session={session} />} />
            <Route path="/settings" element={<SettingsPage session={session} />} />
            <Route path="*" element={<CommandPage session={session} />} />
          </Routes>
        </main>
        <PermissionPrompt session={session} />
      </div>
    </ComposerProvider>
  );
}

// ---------- top bar ----------

function TopBar({ session }: { session: AgentSession }) {
  const now = useClock();
  const live = session.status === 'open';
  const workspace = useWorkspaceName(session.turnSeq);
  return (
    <header className="top">
      <Link to="/" className="top__brand" aria-label="NOVA home">
        <Emblem size={58} />
        <span className="top__name">
          <b>NOVA</b>
          <small>AI Assistant</small>
        </span>
      </Link>

      {/* flex spacer; holds the voice waveform while someone is talking */}
      <div className="top__center">
        {session.voice === 'speaking' || session.voice === 'listening' ? (
          <VoiceWave speaking={session.voice === 'speaking'} level={session.voiceLevel} />
        ) : null}
      </div>

      <Link to="/workspace" className="top__ws" title={`Workspace: ${workspace.full}. Click to switch`}>
        <Icon name="folder" size={16} />
        <span>{workspace.name || '…'}</span>
      </Link>

      <div className="top__status" aria-live="polite">
        <span className={`pill pill--${live ? 'ok' : 'bad'}`}>
          <span className="pill__dot" aria-hidden="true" />
          {live ? 'Online' : session.status}
        </span>
        <span className="pill" data-state={session.core.state}>
          {session.core.label}
        </span>
      </div>

      <ModelPicker session={session} />

      <ThemeToggle />
      <DensityToggle />

      <time className="top__clock" dateTime={now.toISOString()}>
        <b>{now.toLocaleTimeString([], { hour: '2-digit', minute: '2-digit', second: '2-digit' })}</b>
        <small>{now.toLocaleDateString([], { weekday: 'short', month: 'short', day: 'numeric', year: 'numeric' })}</small>
      </time>
      <Link to="/settings" className="top__icon" title="Systems & settings">
        <Icon name="gear" size={24} />
      </Link>
      <Alerts session={session} />
    </header>
  );
}

/**
 * Ambient insights NOVA surfaces on its own: hacker findings and failed
 * tasks, read from the same `/api/v1/overview` every page already polls
 * (not a new store — `recent_findings` in web_server.rs derives it from the
 * existing findings DB and task log).
 */
function useAmbientInsights() {
  const [insights, setInsights] = useState<Overview['insights']>([]);
  useEffect(() => {
    let cancelled = false;
    const load = () =>
      api.overview().then(
        (o) => !cancelled && setInsights(o.insights),
        () => undefined,
      );
    load();
    const timer = window.setInterval(load, 30_000);
    return () => {
      cancelled = true;
      window.clearInterval(timer);
    };
  }, []);
  return insights;
}

function Alerts({ session }: { session: AgentSession }) {
  const [open, setOpen] = useState(false);
  const [seen, setSeen] = useState(0);
  const ambient = useAmbientInsights();
  const alerts = [
    ...session.activity
      .filter((a) => a.kind === 'error' || a.kind === 'success')
      .map((a) => ({ id: a.id, kind: a.kind as string, text: a.text, at: a.at })),
    ...ambient.map((i, idx) => ({
      id: `insight-${idx}`,
      kind: i.kind === 'finding' ? 'finding' : 'warn',
      text: i.kind === 'finding' ? `NOVA noticed: ${i.text}` : `Task failed: ${i.text}`,
      at: typeof i.at === 'number' ? i.at : Date.parse(i.at) || 0,
    })),
  ];
  const unseen = Math.max(0, alerts.length - seen);
  return (
    <div className="alerts">
      <button
        type="button"
        className="top__icon"
        aria-expanded={open}
        title="Notifications"
        onClick={() => {
          setOpen((o) => !o);
          setSeen(alerts.length);
        }}
      >
        <Icon name="bell" size={24} />
        {unseen ? <span className="alerts__badge">{unseen > 9 ? '9+' : unseen}</span> : null}
      </button>
      {open ? (
        <div className="alerts__menu" role="dialog" aria-label="Notifications">
          {alerts.length ? (
            <ul className="feed">
              {[...alerts]
                .sort((a, b) => b.at - a.at)
                .slice(0, 12)
                .map((a) => (
                  <li key={a.id} className={`feed__item feed__item--${a.kind}`}>
                    <span className="feed__time">
                      {a.at ? new Date(a.at).toLocaleTimeString([], { hour: '2-digit', minute: '2-digit' }) : ''}
                    </span>
                    <span className="feed__text">{a.text}</span>
                  </li>
                ))}
            </ul>
          ) : (
            <p className="empty">No notifications.</p>
          )}
        </div>
      ) : null}
    </div>
  );
}

// ---------- sidebar ----------

function Sidebar({ session }: { session: AgentSession }) {
  const facts = useFacts();
  const info = session.info;
  const status: Array<[string, boolean, string]> = [
    ['AI Engine', session.status === 'open', session.status === 'open' ? 'Online' : 'Offline'],
    [
      'Voice',
      !info?.voice.unavailable && !info?.voice.cannot_listen,
      info?.voice.unavailable ? 'Unavailable' : info?.voice.cannot_listen ? 'Speaks, cannot listen' : session.voice === 'idle' ? 'Ready' : session.core.label,
    ],
    ['Tools', facts.tools > 0, facts.tools ? `${facts.tools} loaded` : '…'],
    ['Memory', Boolean(info?.memory_attached), info ? (info.memory_attached ? 'Synced' : 'Detached') : '…'],
  ];
  const navLink = (n: NavItem) => (
    <NavLink key={n.to} to={n.to} end={n.to === '/'} className={({ isActive }) => `side__link${isActive ? ' is-active' : ''}`}>
      <Icon name={n.icon} size={20} />
      {n.label}
    </NavLink>
  );
  return (
    <aside className="side">
      <h2 className="side__title">AI Command Center</h2>
      <div className="side__scroll">
      <nav className="side__nav" aria-label="Primary">
        {NAV.map(navLink)}
        <details className="side__more">
          <summary className="side__link">
            <Icon name="down" size={20} />
            More
          </summary>
          {MORE.map(navLink)}
        </details>
      </nav>
      <ChatList session={session} />
      </div>
      <details className="side__status">
        <summary>
          <span className={`dot${status.every((x) => x[1]) ? ' is-ok' : ' is-bad'}`} aria-hidden="true" />
          Systems status
        </summary>
        <ul>
          {status.map(([label, ok, value]) => (
            <li key={label}>
              <span className={`dot${ok ? ' is-ok' : ' is-bad'}`} aria-hidden="true" />
              {label}
              <b className={ok ? 'is-ok' : 'is-bad'}>{value}</b>
            </li>
          ))}
        </ul>
      </details>
      <footer className="side__foot">
        <span>
          <b>NOVA {facts.version ? `v${facts.version}` : ''}</b>
          <small>Rust-Powered</small>
          <small className="side__by">Built by Ritche Gerona</small>
        </span>
      </footer>
    </aside>
  );
}

// ---------- data hooks ----------

function useFacts() {
  const [facts, setFacts] = useState({ version: '', tools: 0 });
  useEffect(() => {
    Promise.all([api.system().catch(() => null), api.capabilities().catch(() => null)]).then(([s, c]) =>
      setFacts({ version: s?.version ?? '', tools: c?.tools.catalog.length ?? 0 }),
    );
  }, []);
  return facts;
}

function useWorkspaceName(refreshKey: unknown) {
  const [full, setFull] = useState('');
  useEffect(() => {
    api.workspace().then((w) => setFull(w.current), () => undefined);
  }, [refreshKey]);
  const name = full.split('/').filter(Boolean).pop() ?? full;
  return { full, name };
}

function useClock(): Date {
  const [now, setNow] = useState(() => new Date());
  useEffect(() => {
    const t = window.setInterval(() => setNow(new Date()), 1000);
    return () => window.clearInterval(t);
  }, []);
  return now;
}

/** Tap or hold Space to talk (not while typing), as in `lib/talk`. Esc stops whatever runs in the chat (works while typing too). */
function useHotkeys(session: AgentSession) {
  useEffect(() => {
    const onKeyDown = (e: KeyboardEvent) => {
      const el = e.target as HTMLElement | null;
      const typing = el?.tagName === 'INPUT' || el?.tagName === 'TEXTAREA' || el?.isContentEditable;
      if (e.key === 'Escape') {
        // Anything still running in the chat: a turn, a tool, a reply being
        // streamed or read aloud. The server escalates to a force stop.
        const running = session.busy || session.voice === 'speaking' || session.transcript.some((m) => m.streaming);
        if (running) session.interrupt();
        return;
      }
      if (typing || e.repeat || e.metaKey || e.ctrlKey) return;
      if (e.code === 'Space' && el?.tagName !== 'BUTTON' && session.voice !== 'transcribing') {
        e.preventDefault();
        talkPress(session);
      }
    };
    const onKeyUp = (e: KeyboardEvent) => {
      const el = e.target as HTMLElement | null;
      const typing = el?.tagName === 'INPUT' || el?.tagName === 'TEXTAREA' || el?.isContentEditable;
      if (typing) return;
      if (e.code === 'Space' && session.voice === 'listening') {
        e.preventDefault();
        talkRelease(session);
      }
    };
    window.addEventListener('keydown', onKeyDown);
    window.addEventListener('keyup', onKeyUp);
    return () => {
      window.removeEventListener('keydown', onKeyDown);
      window.removeEventListener('keyup', onKeyUp);
    };
  }, [session]);
}

/** Top-bar switch to the next theme. */
function ThemeToggle() {
  const theme = useTheme();
  const next = nextTheme(theme);
  return (
    <button
      type="button"
      className="top__density"
      aria-label={`${THEME_NAMES[theme]} theme: switch to ${THEME_NAMES[next]}`}
      onClick={() => setTheme(next)}
      title={`${THEME_NAMES[theme]} theme · click for ${THEME_NAMES[next]}`}
    >
      <Icon name={next === 'light' ? 'sun' : next === 'nova' || next === 'jarvis' ? 'reactor' : 'moon'} size={16} />
    </button>
  );
}

/** Top-bar switch between the comfortable and the compact view. */
function DensityToggle() {
  const compact = useDensity() === 'compact';
  return (
    <button
      type="button"
      className="top__density"
      aria-pressed={compact}
      onClick={() => setDensity(compact ? 'comfortable' : 'compact')}
      title={compact ? 'Compact view on: click for the comfortable view' : 'Compact view: fit more on screen'}
    >
      <Icon name={compact ? 'grow' : 'shrink'} size={16} />
    </button>
  );
}
