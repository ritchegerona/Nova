/**
 * Command center (home): greeting, quick actions around the NOVA core and the
 * console. The system panels (monitor, AI engine, live ops, privacy) stay
 * closed until asked for, so the chat gets the room. Real backend data only.
 */

import { useEffect, useRef, useState } from 'react';
import { Link } from 'react-router-dom';
import { Console } from '../components/Console';
import { Mascot } from '../components/Mascot';
import { Icon, type IconName } from '../components/Icons';
import type { AgentSession } from '../hooks/useAgentSession';
import { useOverview } from '../hooks/useOverview';
import { ago, until } from '../lib/format';
import { api, type SystemStats } from '../services/api';
import type { Insights } from '../services/protocol';
import { useComposer } from '../state/composer';
import { talkPress, talkRelease } from '../lib/talk';

const LEFT_ACTIONS: Action[] = [
  { icon: 'plus', title: 'New Task', sub: 'Create and run a task', prompt: 'Create a task to ' },
  { icon: 'terminal', title: 'Run Command', sub: 'Execute system command', prompt: 'Run this command and show me the output: ' },
  { icon: 'fileSearch', title: 'Analyze File', sub: 'Review and extract insights', prompt: 'Analyze the file ' },
  { icon: 'globe', title: 'Browse Web', sub: 'Open and read a page', prompt: 'Open this page and summarize it: ' },
];
const RIGHT_ACTIONS: Action[] = [
  { icon: 'code', title: 'Code & Develop', sub: 'Write, debug, and build', prompt: 'Help me write code that ' },
  { icon: 'gear', title: 'System Control', sub: 'Manage system and services', prompt: 'Check the system and ' },
  { icon: 'research', title: 'Research', sub: 'Gather and synthesize info', prompt: 'Research and summarize ' },
  { icon: 'bolt', title: 'Automation', sub: 'Create workflows and scripts', prompt: 'Automate this workflow: ' },
];

interface Action {
  icon: IconName;
  title: string;
  sub: string;
  prompt: string;
}

function partOfDay(): string {
  const h = new Date().getHours();
  return h < 12 ? 'Morning' : h < 18 ? 'Afternoon' : 'Evening';
}

/** A yes/no choice remembered per browser. */
function useStoredFlag(key: string, initial: boolean) {
  const [on, setOn] = useState(() => {
    try {
      const saved = localStorage.getItem(key);
      return saved === null ? initial : saved === 'true';
    } catch {
      return initial;
    }
  });
  const toggle = () => {
    setOn(!on);
    try {
      localStorage.setItem(key, String(!on));
    } catch {
      // Private mode: the choice lasts for this page only.
    }
  };
  return [on, toggle] as const;
}

export function CommandPage({ session }: { session: AgentSession }) {
  const [focus, setFocus] = useState(false);
  const [panels, togglePanels] = useStoredFlag('nova.panels', false);

  return (
    <div className={`cmd${focus ? ' is-focus' : ''}${panels ? ' has-rail' : ''}${session.transcript.length ? ' is-chatting' : ''}`}>
      <section className="cmd__center">
        {focus ? null : <Hero session={session} panels={panels} onPanels={togglePanels} />}
        <Console session={session} maximized={focus} onMaximize={() => setFocus((f) => !f)} />
      </section>
      {panels ? <SystemPanels session={session} /> : null}
    </div>
  );
}

/** The right rail. Mounted only while open, so its live readings are not polled when nobody looks. */
function SystemPanels({ session }: { session: AgentSession }) {
  const { overview, error } = useOverview(session.turnSeq);
  const insights = useInsights(session.turnSeq);
  return (
    <aside className="cmd__rail" id="system-panels" aria-label="System panels">
      {error ? <div className="notice notice--error">{error}</div> : null}
      <SystemMonitor />
      <EnginePanel insights={insights} online={session.status === 'open'} />
      <LiveOpsPanel session={session} overview={overview} />
      <ShieldPanel insights={insights} />
    </aside>
  );
}

type Mood = 'none' | 'happy' | 'sad' | 'wave' | 'sleepy';
const SLEEP_AFTER_MS = 60_000;
const WAVE_EVERY_MS = 20_000;

/**
 * Short-lived moods layered on the core state: happy after a turn finishes,
 * sad after an error, a wave on arrival and now and then, sleepy when the
 * mouse has been still a while. Also where the eyes look (toward the pointer).
 */
export function useMascotMood(state: string) {
  const [mood, setMood] = useState<Mood>('wave');
  const [look, setLook] = useState<[number, number]>([0, 0]);
  const ref = useRef<HTMLButtonElement>(null);
  const prev = useRef(state);
  const lastMove = useRef(Date.now());
  const timer = useRef<number>();

  const flash = (m: Mood, ms: number) => {
    setMood(m);
    window.clearTimeout(timer.current);
    timer.current = window.setTimeout(() => setMood('none'), ms);
  };

  useEffect(() => {
    const was = prev.current;
    prev.current = state;
    if (state === 'error') flash('sad', 2600);
    else if (state === 'idle' && (was === 'thinking' || was === 'executing' || was === 'speaking')) flash('happy', 2400);
    else if (state !== 'idle') setMood('none');
  }, [state]);

  useEffect(() => {
    flash('wave', 1800);
    const onMove = (e: PointerEvent) => {
      lastMove.current = Date.now();
      setMood((m) => (m === 'sleepy' ? 'none' : m));
      const r = ref.current?.getBoundingClientRect();
      if (!r) return;
      const dx = e.clientX - (r.left + r.width / 2);
      const dy = e.clientY - (r.top + r.height * 0.35);
      const d = Math.hypot(dx, dy) || 1;
      const k = Math.min(1, d / 300);
      setLook([Math.round((dx / d) * 8 * k), Math.round((dy / d) * 5 * k)]);
    };
    window.addEventListener('pointermove', onMove);
    const tick = window.setInterval(() => {
      if (prev.current !== 'idle') return;
      if (Date.now() - lastMove.current > SLEEP_AFTER_MS) setMood('sleepy');
      else setMood((m) => (m === 'none' ? 'wave' : m));
      window.setTimeout(() => setMood((m) => (m === 'wave' ? 'none' : m)), 1800);
    }, WAVE_EVERY_MS);
    return () => {
      window.removeEventListener('pointermove', onMove);
      window.clearInterval(tick);
      window.clearTimeout(timer.current);
    };
  }, []);

  return [mood, look, ref] as const;
}

function Hero({ session, panels, onPanels }: { session: AgentSession; panels: boolean; onPanels: () => void }) {
  const { prefill } = useComposer();
  const state = session.core.state;
  const [mood, look, coreRef] = useMascotMood(state);
  const subtitle =
    session.status !== 'open'
      ? 'Reconnecting to the NOVA core…'
      : session.busy
        ? 'NOVA is working on your command.'
        : session.voice === 'listening'
          ? 'Listening. Let go of Space or the core to send.'
          : 'NOVA is online and ready for your command.';
  const action = (a: Action) => (
    <button key={a.title} type="button" className="qa" onClick={() => prefill(a.prompt)}>
      <span className="qa__icon">
        <Icon name={a.icon} size={22} />
      </span>
      <span className="qa__text">
        <b>{a.title}</b>
        <small>{a.sub}</small>
      </span>
    </button>
  );
  return (
    <div className="hero">
      <div className="hero__greet">
        <h1>
          Good {partOfDay()}, <em>Sir.</em>
        </h1>
        <p>{subtitle}</p>
      </div>
      <button
        type="button"
        className="hero__panels"
        aria-expanded={panels}
        aria-controls={panels ? 'system-panels' : undefined}
        onClick={onPanels}
      >
        <Icon name={panels ? 'close' : 'chart'} size={16} />
        {panels ? 'Hide system' : 'Show system'}
      </button>
      <div className="hero__actions hero__actions--left">{LEFT_ACTIONS.map(action)}</div>
      <button
        type="button"
        className="core"
        ref={coreRef}
        data-state={state}
        data-mood={mood}
        style={{
          ['--level' as string]: String(Math.min(1, session.voiceLevel * 2.5)),
          ['--lx' as string]: `${look[0]}px`,
          ['--ly' as string]: `${look[1]}px`,
        }}
        onPointerDown={() => talkPress(session)}
        onPointerUp={() => talkRelease(session)}
        onPointerLeave={() => talkRelease(session)}
        aria-label={`${session.core.label}. Tap or hold to talk`}
        title="Tap and talk, or hold (Space works too) and let go to send"
      >
        <Mascot />
        <span className="core__platform" aria-hidden="true" />
        <span className="core__label">{session.core.label}</span>
      </button>
      <div className="hero__actions hero__actions--right">{RIGHT_ACTIONS.map(action)}</div>
    </div>
  );
}

// ---------- right rail ----------

function useSystemStats(): SystemStats | null {
  const [stats, setStats] = useState<SystemStats | null>(null);
  useEffect(() => {
    let alive = true;
    const load = () => api.system().then((s) => alive && setStats(s), () => undefined);
    load();
    const t = window.setInterval(load, 2000);
    return () => {
      alive = false;
      window.clearInterval(t);
    };
  }, []);
  return stats;
}

const mbps = (bytesPerSec?: number | null) => (bytesPerSec == null ? '—' : `${((bytesPerSec * 8) / 1e6).toFixed(1)} Mbps`);

function Gauge({
  label,
  value,
  trail,
}: {
  label: string;
  value: number | null | undefined;
  /** Recent history (0-100 scale), oldest first, for a live trend trail under the dial. */
  trail?: number[];
}) {
  const pct = value == null ? 0 : Math.max(0, Math.min(100, value));
  const r = 34;
  const arc = 2 * Math.PI * r * 0.75; // 270° dial
  return (
    <div className="gauge" role="meter" aria-label={label} aria-valuenow={Math.round(pct)} aria-valuemin={0} aria-valuemax={100}>
      <div className="gauge__dial">
        <svg viewBox="0 0 84 84" aria-hidden="true">
          <circle className="gauge__track" cx="42" cy="42" r={r} strokeDasharray={`${arc} 999`} transform="rotate(135 42 42)" />
          <circle
            className={`gauge__value${pct > 85 ? ' is-hot' : ''}`}
            cx="42"
            cy="42"
            r={r}
            strokeDasharray={`${(arc * pct) / 100} 999`}
            transform="rotate(135 42 42)"
          />
        </svg>
        <span className="gauge__text">
          <small>{label}</small>
          <b>{value == null ? '—' : `${Math.round(pct)}%`}</b>
        </span>
      </div>
      {trail && trail.length > 1 ? <Sparkline values={trail} className="gauge__trail" /> : null}
    </div>
  );
}

function Sparkline({ values, className = 'spark' }: { values: number[]; className?: string }) {
  if (values.length < 2) return <svg className={className} viewBox="0 0 120 32" aria-hidden="true" />;
  const max = Math.max(...values, 1);
  const pts = values.map((v, i) => `${(i / (values.length - 1)) * 120},${30 - (v / max) * 28}`).join(' ');
  return (
    <svg className={className} viewBox="0 0 120 32" preserveAspectRatio="none" aria-hidden="true">
      <polygon className="spark__fill" points={`0,32 ${pts} 120,32`} />
      <polyline className="spark__line" points={pts} />
    </svg>
  );
}

function RailPanel({
  icon,
  title,
  count,
  actions,
  fill = false,
  children,
}: {
  icon: IconName;
  title: string;
  count?: number | string | null;
  actions?: React.ReactNode;
  /** Shares the rail's leftover height; its body scrolls inside the panel. */
  fill?: boolean;
  children: React.ReactNode;
}) {
  const [open, toggle] = useStoredFlag(`nova.panel.${title}`, true);
  return (
    <section className={`rp${fill ? ' rp--fill' : ''}${open ? '' : ' is-folded'}`}>
      <header className="rp__head">
        <h2>
          <button type="button" className="rp__fold" aria-expanded={open} onClick={toggle}>
            <Icon name={icon} size={22} />
            {title}
            <span className="rp__chev" aria-hidden="true">
              ▸
            </span>
          </button>
        </h2>
        {count != null && count !== '' ? <span className="rp__count">{count}</span> : null}
        <span className="rp__actions">{actions}</span>
      </header>
      {open ? <div className="rp__body">{children}</div> : null}
    </section>
  );
}

const INSIGHTS_MS = 5000;

/** `/api/v1/insights`, polled while the page is open and after every turn. */
function useInsights(turnSeq: number): Insights | null {
  const [data, setData] = useState<Insights | null>(null);
  useEffect(() => {
    let alive = true;
    const load = () => api.insights().then((d) => alive && setData(d), () => {});
    load();
    const timer = window.setInterval(load, INSIGHTS_MS);
    return () => {
      alive = false;
      window.clearInterval(timer);
    };
  }, [turnSeq]);
  return data;
}

const secs = (v: number | null | undefined) => (v == null ? '—' : v < 10 ? `${v.toFixed(1)}s` : `${Math.round(v)}s`);

/** AI Engine: which model answers, how fast, and how reliably. */
function EnginePanel({ insights, online }: { insights: Insights | null; online: boolean }) {
  const e = insights?.engine;
  const up = online && !e?.offline;
  return (
    <RailPanel
      icon="cube"
      title="AI Engine"
      actions={
        <span className={`eng__link${up ? ' is-up' : ''}`} title={up ? 'Connected' : 'Not connected'}>
          <span className="pill__dot" aria-hidden="true" />
          {up ? 'Linked' : 'Offline'}
        </span>
      }
    >
      <p className="eng__model" title={e ? `${e.provider} · ${e.model}` : ''}>
        {e ? (
          <>
            <b>{e.provider}</b> {e.model}
          </>
        ) : (
          'Connecting…'
        )}
      </p>
      <div className="eng__stats">
        <span className={e?.last_error ? 'is-bad' : ''}>
          <b>{e?.last_error ? 'Error' : secs(e?.last_secs)}</b>
          <small>Last reply</small>
        </span>
        <span>
          <b>{e?.last_tokens_per_sec ? Math.round(e.last_tokens_per_sec) : '—'}</b>
          <small>Tokens/s</small>
        </span>
        <span>
          <b>{secs(e?.avg_secs)}</b>
          <small>Average</small>
        </span>
        <span className={e?.errors ? 'is-bad' : ''}>
          <b>
            {e?.replies ?? 0}
            {e?.errors ? <em> · {e.errors}✕</em> : null}
          </b>
          <small>Replies</small>
        </span>
      </div>
      <div className="eng__trend" title="Response time of the latest replies">
        <Sparkline values={(e?.history ?? []).map((h) => h.secs)} />
      </div>
    </RailPanel>
  );
}

/** Privacy Shield: whether personal data is masked before it leaves, and how much was. */
function ShieldPanel({ insights }: { insights: Insights | null }) {
  const p = insights?.privacy;
  const mode = !p ? 'wait' : !p.remote_model ? 'local' : p.masking_active ? 'on' : 'off';
  const headline = {
    wait: 'Checking…',
    local: 'Local model: nothing leaves',
    on: 'PII masking active',
    off: 'PII masking OFF',
  }[mode];
  return (
    <RailPanel icon="shield" title="Privacy Shield">
      <div className={`shield shield--${mode}`}>
        <span className="shield__badge" aria-hidden="true">
          <Icon name="shield" size={26} />
        </span>
        <span className="shield__text">
          <b>{headline}</b>
          <small>
            {mode === 'on'
              ? p && p.protected
                ? `${p.protected} personal item${p.protected === 1 ? '' : 's'} kept off the AI server`
                : 'Nothing personal sent so far'
              : mode === 'off'
                ? 'Set pii_redaction = true under [privacy] in config.toml'
                : ' '}
          </small>
        </span>
      </div>
      {p?.kinds.length ? (
        <div className="shield__kinds">
          {p.kinds.map((k) => (
            <span key={k.kind}>
              {k.kind.toLowerCase()} {k.count}
            </span>
          ))}
        </div>
      ) : null}
      {p ? (
        <ul className="shield__checks">
          <li className={p.dashboard_loopback_only || p.token_required ? 'ok' : 'warn'}>
            {p.dashboard_loopback_only ? 'Dashboard on this computer only' : p.token_required ? 'Network access needs a token' : 'Dashboard open to the network'}
          </li>
          <li className="ok">API key stays on this device</li>
          {p.remote_model ? (
            <li className="ok">
              {p.masked_requests} of {p.requests} request{p.requests === 1 ? '' : 's'} had data masked
            </li>
          ) : null}
        </ul>
      ) : null}
    </RailPanel>
  );
}

function SystemMonitor() {
  const s = useSystemStats();
  return (
    <RailPanel icon="chart" title="System monitor">
      <div className="gauges">
        <Gauge label="CPU" value={s?.cpu} trail={s?.history.cpu} />
        <Gauge label="RAM" value={s?.mem_percent} trail={s?.history.mem} />
        <Gauge label="DISK" value={s?.disk_percent} />
      </div>
      <div className="net">
        <span title="Download">
          <Icon name="down" size={14} /> {mbps(s?.net_rx)}
        </span>
        <span title="Upload">
          <Icon name="up" size={14} /> {mbps(s?.net_tx)}
        </span>
        <Sparkline values={s?.history.net ?? []} />
      </div>
    </RailPanel>
  );
}


/** Live Ops: what NOVA is doing right now, the latest events, and what is next. */
function LiveOpsPanel({ session, overview }: { session: AgentSession; overview: ReturnType<typeof useOverview>['overview'] }) {
  const [now, setNow] = useState(Date.now());
  useEffect(() => {
    const timer = window.setInterval(() => setNow(Date.now()), 1000);
    return () => window.clearInterval(timer);
  }, []);

  const live = [...session.transcript].reverse().find((e) => e.role === 'assistant' && e.streaming);
  const tool = live?.tools ? [...live.tools].reverse().find((t) => t.running) : undefined;
  const busy = session.busy;
  const step = tool
    ? `Running ${tool.name}${tool.detail ? ` · ${tool.detail}` : ''}`
    : busy
      ? 'Thinking…'
      : session.core.state === 'listening'
        ? 'Listening…'
        : session.core.state === 'speaking'
          ? 'Speaking…'
          : 'Ready for your command';
  const started = live?.at;
  const secs = busy && started ? Math.max(0, Math.floor((now - started) / 1000)) : 0;
  const clock = `${String(Math.floor(secs / 60)).padStart(2, '0')}:${String(secs % 60).padStart(2, '0')}`;

  const feed = session.activity.slice(0, 6); // newest first
  const openTab = (kind: string) =>
    window.dispatchEvent(
      new CustomEvent('nova:console-tab', { detail: kind === 'tool' ? 'output' : kind === 'terminal' ? 'terminal' : 'logs' }),
    );

  const next = (overview?.tasks ?? [])
    .filter((t) => t.next_run)
    .sort((a, b) => (a.next_run ?? 0) - (b.next_run ?? 0))[0];
  const queued = overview?.queue.length ?? 0;

  return (
    <RailPanel
      icon="bolt"
      title="Live Ops"
      fill
      actions={
        <button
          type="button"
          className="tip-up"
          disabled={!busy && session.voice !== 'speaking'}
          aria-label="Stop"
          data-tip="Stop the turn and any spoken reply (Esc)"
          onClick={session.interrupt}
        >
          <Icon name="stop" size={16} />
        </button>
      }
    >
      <div className="lops__hud" data-state={session.core.state}>
        <span
          className="lops__radar"
          aria-hidden="true"
          style={{ ['--level' as string]: String(Math.min(1, session.voiceLevel * 2.5)) }}
        >
          <i />
        </span>
        <span className="lops__now">
          <b>{session.core.label}</b>
          <small title={step}>{step}</small>
        </span>
        {busy ? <time className="lops__clock">{clock}</time> : null}
      </div>
      {feed.length ? (
        <ul className="lops__feed" aria-label="Latest events">
          {feed.map((a) => (
            <li key={a.id}>
              <button type="button" className={`lops__ev lops__ev--${a.kind}`} title={a.text} onClick={() => openTab(a.kind)}>
                <span className="lops__dot" aria-hidden="true" />
                <span className="lops__text">{a.text}</span>
                <span className="lops__ago">{ago(a.at, true)}</span>
              </button>
            </li>
          ))}
        </ul>
      ) : (
        <p className="empty">No activity yet this session.</p>
      )}
      {next || queued ? (
        <Link to="/operations" className="lops__next">
          <Icon name="clock" size={14} />
          <span>
            {next ? (
              <>
                Next: {next.prompt} · {until(next.next_run) || 'soon'}
              </>
            ) : null}
            {next && queued ? ' · ' : null}
            {queued ? `${queued} queued` : null}
          </span>
        </Link>
      ) : null}
    </RailPanel>
  );
}

