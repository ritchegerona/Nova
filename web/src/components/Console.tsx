/**
 * The command console: Chat / Output / Terminal / Logs tabs over the live
 * session, and the composer (mic, attach a workspace file, code block, image
 * prompt, send). Everything shown comes from server events.
 */

import { UndoButton } from './UndoButton';
import { useEffect, useRef, useState, type FormEvent, type KeyboardEvent } from 'react';
import type { AgentSession } from '../hooks/useAgentSession';
import type { ActivityItem, ToolMark, TranscriptEntry } from '../services/protocol';
import { api } from '../services/api';
import { useComposer } from '../state/composer';
import { Emblem } from './Emblem';
import { Icon, type IconName } from './Icons';
import { CodeBlock, Markdown } from './Markdown';
import { Terminal } from './Terminal';
import { exportChat, exportReport } from '../lib/exports';
import { activeUser, useUsers } from '../lib/users';
import { UserAvatar } from './UserAvatar';
import { talkPress, talkRelease } from '../lib/talk';

type Tab = 'chat' | 'output' | 'terminal' | 'logs';
const TABS: Array<{ id: Tab; label: string; icon: IconName }> = [
  { id: 'chat', label: 'Chat', icon: 'chat' },
  { id: 'output', label: 'Output', icon: 'output' },
  { id: 'terminal', label: 'Terminal', icon: 'terminal' },
  { id: 'logs', label: 'Logs', icon: 'logs' },
];
const SHELL_TOOLS = new Set(['run_command', 'ssh_run', 'run_tests', 'autonomous_execute', 'graphify_build']);

/** One click sends the prompt right away (no Send needed). */
const SUGGESTIONS = [
  'Brief me on this workspace',
  'What tasks are scheduled?',
  'What do you remember about my projects?',
  'Run a quick system health check',
  'Summarize the newest document in this workspace',
  'Draft a short status report from my notes',
  'Check my network for problems',
  'List the USB devices connected to this computer',
];

export function Console({
  session,
  maximized,
  onMaximize,
}: {
  session: AgentSession;
  maximized?: boolean;
  onMaximize?: () => void;
}) {
  const [tab, setTab] = useState<Tab>('chat');
  const [collapsed, setCollapsed] = useState(false);

  // Other panels (Live Ops) open a tab with `nova:console-tab` (detail = tab id).
  useEffect(() => {
    const show = (e: Event) => {
      const next = (e as CustomEvent<Tab>).detail;
      if (TABS.some((t) => t.id === next)) {
        setTab(next);
        setCollapsed(false);
      }
    };
    window.addEventListener('nova:console-tab', show);
    return () => window.removeEventListener('nova:console-tab', show);
  }, []);
  const bodyRef = useRef<HTMLDivElement>(null);

  useEffect(() => {
    const el = bodyRef.current;
    if (el) el.scrollTop = el.scrollHeight;
  }, [session.transcript, session.activity, tab]);

  const tools = session.transcript.flatMap((e) => e.tools ?? []);

  return (
    <section className={`console2${collapsed ? ' is-collapsed' : ''}`} aria-label="Command console">
      <header className="console2__bar">
        <div className="console2__tabs" role="tablist">
          {TABS.map((t) => (
            <button
              key={t.id}
              type="button"
              role="tab"
              aria-selected={tab === t.id}
              className={`console2__tab${tab === t.id ? ' is-active' : ''}`}
              onClick={() => {
                setTab(t.id);
                setCollapsed(false);
              }}
            >
              <Icon name={t.icon} size={16} />
              {t.label}
              {t.id === 'terminal' && tools.some((m) => m.running && SHELL_TOOLS.has(m.name)) ? (
                <span className="console2__live" aria-label="running" />
              ) : null}
            </button>
          ))}
        </div>
        <ExportButtons session={session} />
        <div className="console2__win">
          <button type="button" title={collapsed ? 'Expand' : 'Minimize'} onClick={() => setCollapsed((c) => !c)}>
            <Icon name="minimize" size={15} />
          </button>
          {onMaximize ? (
            <button type="button" title={maximized ? 'Restore' : 'Maximize'} onClick={onMaximize}>
              <Icon name="maximize" size={13} />
            </button>
          ) : null}
          <button
            type="button"
            title="Stop the turn and any spoken reply (Esc)"
            disabled={!session.busy && session.voice !== 'speaking'}
            onClick={session.interrupt}
          >
            <Icon name="close" size={15} />
          </button>
        </div>
      </header>

      {collapsed ? null : (
        <div className="console2__body" ref={bodyRef} role="log" aria-live="polite">
          {tab === 'chat' ? <ChatView session={session} /> : null}
          {tab === 'output' ? <OutputView tools={tools} /> : null}
          {tab === 'logs' ? <LogsView session={session} /> : null}
          {/* Always mounted, so history and a running command survive tab switches. */}
          <Terminal session={session} active={tab === 'terminal'} />
        </div>
      )}

      {tab === 'chat' ? <UndoButton turn={session.turnSeq} busy={session.busy} /> : null}
      {tab === 'terminal' ? null : <Composer session={session} />}
    </section>
  );
}

function ChatView({ session }: { session: AgentSession }) {
  if (session.transcript.length === 0) {
    return (
      <div className="console2__empty">
        <p>Ask anything, or try one of these:</p>
        <div className="chips">
          {SUGGESTIONS.map((s) => (
            <button key={s} type="button" className="suggest" onClick={() => session.sendMessage(s)}>
              {s}
            </button>
          ))}
        </div>
      </div>
    );
  }
  return (
    <>
      {session.transcript.map((entry) => (
        <Message key={entry.id} entry={entry} />
      ))}
      {session.heard ? <p className="heard">“{session.heard}”</p> : null}
      {session.voiceError ? (
        <p className="heard heard--error" role="alert">
          Voice: {session.voiceError}
        </p>
      ) : null}
    </>
  );
}

const clock = (at?: number) =>
  at ? new Date(at).toLocaleTimeString([], { hour: '2-digit', minute: '2-digit' }) : '';

function Message({ entry }: { entry: TranscriptEntry }) {
  const user = entry.role === 'user';
  // Fenced code in a typed message renders as a code block; plain text stays verbatim.
  const fenced = user && /^\s*(```|~~~)/m.test(entry.text);
  const me = activeUser(useUsers());
  return (
    <article className={`m2 m2--${entry.role}${entry.kind ? ` m2--${entry.kind}` : ''}`}>
      <div className="m2__avatar" aria-hidden="true">
        {user ? <UserAvatar user={me} size={22} /> : <Emblem size={34} />}
      </div>
      <div className="m2__main">
        <header className="m2__head">
          <span className="m2__who">{user ? (me?.name ?? 'You') : entry.role === 'assistant' ? 'NOVA' : 'System'}</span>
          <span className="m2__time">{clock(entry.at)}</span>
          {entry.streaming ? <span className="m2__live">● live</span> : null}
          {entry.interrupted ? <span className="m2__time">interrupted</span> : null}
          {entry.elapsedMs ? <span className="m2__time">{(entry.elapsedMs / 1000).toFixed(1)}s</span> : null}
        </header>
        {entry.tools?.length ? <Steps tools={entry.tools} /> : null}
        {user ? (
          <div className={`m2__bubble${fenced ? ' m2__bubble--md' : ''}`}>
            {fenced ? <Markdown text={entry.text} /> : entry.text}
          </div>
        ) : entry.text ? (
          <div className="m2__body">
            <Markdown text={entry.text} />
            {entry.streaming ? <span className="m2__caret" aria-hidden="true" /> : null}
          </div>
        ) : entry.streaming ? (
          <div className="m2__body m2__thinking">Processing</div>
        ) : null}
      </div>
    </article>
  );
}

/** Code-block label for a step's preview: the file's extension, or what it is. */
function stepLang(t: ToolMark): string {
  if (t.name === 'run_command' || t.name === 'ssh_run') return 'shell';
  if (t.name === 'edit_file') return 'diff';
  const ext = /\.([\w+-]+)$/.exec(t.detail?.split(/\s/)[0] ?? '');
  return ext ? ext[1] : t.name.replace(/_/g, ' ');
}

/** "Wrote app.py", "Running `npm test`": what a step did, in words. */
function stepLabel(t: ToolMark): string {
  const past = !t.running;
  const verbs: Record<string, [string, string]> = {
    write_file: ['Writing', 'Wrote'],
    edit_file: ['Editing', 'Edited'],
    read_file: ['Reading', 'Read'],
    run_command: ['Running', 'Ran'],
    ssh_run: ['Running remotely', 'Ran remotely'],
    list_files: ['Listing', 'Listed'],
    search_files: ['Searching', 'Searched'],
  };
  const v = verbs[t.name];
  const verb = v ? v[past ? 1 : 0] : t.name.replace(/_/g, ' ');
  return t.detail ? `${verb} ${t.detail}` : verb;
}

/** What the server says about a call the owner refused (`runtime.rs`). */
const refused = (t: ToolMark) => t.error?.startsWith('not allowed') ?? false;

/** One tool call, Claude-desktop style: a row that opens to show the code. */
function Step({ t }: { t: ToolMark }) {
  // Follows the run (open while running, closed when done) until the user clicks.
  const [pinned, setPinned] = useState<boolean | null>(null);
  const hasBody = Boolean(t.preview || t.output?.trim() || t.error);
  const open = hasBody && (pinned ?? t.running);
  return (
    <li className={`step${t.running ? ' is-running' : t.ok === false ? ' is-bad' : ''}`}>
      <button
        type="button"
        className="step__row"
        aria-expanded={hasBody ? open : undefined}
        disabled={!hasBody}
        onClick={() => setPinned(!open)}
      >
        <span className="step__dot" aria-hidden="true">
          {t.running ? null : <Icon name={t.ok === false ? 'close' : 'check'} size={11} />}
        </span>
        <span className="step__text" title={t.detail}>
          {stepLabel(t)}
        </span>
        <span className="step__state">
          {t.running ? 'Running…' : refused(t) ? 'Not allowed' : t.ok === false ? 'Failed' : 'Done'}
          {t.ms != null && !t.running ? ` · ${t.ms < 1000 ? `${t.ms}ms` : `${(t.ms / 1000).toFixed(1)}s`}` : ''}
        </span>
        {hasBody ? <span className={`step__chev${open ? ' is-open' : ''}`} aria-hidden="true">▸</span> : null}
      </button>
      {open ? (
        <div className="step__body">
          {t.preview ? <CodeBlock lang={stepLang(t)} body={t.preview} fold={false} /> : null}
          {t.output?.trim() ? <CodeBlock lang="output" body={t.output} fold={false} /> : null}
          {t.error ? <CodeBlock lang="error" body={t.error} fold={false} /> : null}
        </div>
      ) : null}
    </li>
  );
}

/** The calls of one reply under one header: open and naming the current step
 *  while NOVA works, then folded into a summary. A single call needs no header. */
function Steps({ tools }: { tools: ToolMark[] }) {
  const [pinned, setPinned] = useState<boolean | null>(null);
  const current = [...tools].reverse().find((t) => t.running);
  const open = tools.length === 1 || (pinned ?? Boolean(current));
  const failed = tools.filter((t) => !t.running && t.ok === false).length;
  const summary = current
    ? `${stepLabel(current)}…`
    : `Used ${tools.length} tools${failed ? ` · ${failed} did not work` : ''}`;
  return (
    <div className="steps">
      {tools.length > 1 ? (
        <button type="button" className="step__row steps__head" aria-expanded={open} onClick={() => setPinned(!open)}>
          <span className="step__text">{summary}</span>
          {current ? <span className="step__state">{tools.length} steps</span> : null}
          <span className={`step__chev${open ? ' is-open' : ''}`} aria-hidden="true">▸</span>
        </button>
      ) : null}
      {open ? (
        <ul className="steps__list">
          {tools.map((t, i) => (
            <Step key={`${t.name}${i}`} t={t} />
          ))}
        </ul>
      ) : null}
    </div>
  );
}

/** Export chat / Export report: PDFs saved to `exports/` and opened. */
function ExportButtons({ session }: { session: AgentSession }) {
  const [working, setWorking] = useState<'chat' | 'report' | null>(null);
  const [note, setNote] = useState('');
  const run = (kind: 'chat' | 'report') => {
    setWorking(kind);
    setNote(kind === 'chat' ? 'Making the chat PDF…' : 'Building the full report…');
    (kind === 'chat' ? exportChat(session) : exportReport(session)).then(
      (path) => setNote(`Saved ${path}`),
      (e: Error) => {
        setNote(`Export failed: ${e.message}`);
        session.log('error', `Export ${kind} failed: ${e.message}`);
      },
    ).finally(() => setWorking(null));
  };
  return (
    <div className="console2__export">
      {note ? (
        <span className="console2__note" role="status" title={note}>
          {note}
        </span>
      ) : null}
      <button
        type="button"
        disabled={session.busy}
        onClick={() => {
          setNote('');
          session.newSession();
        }}
        aria-label="New session"
        data-tip={session.busy ? 'New session: stop or wait for the current task first' : 'New session: save this chat (it stays in Recent sessions) and start a new one'}
      >
        <Icon name="plus" size={17} />
      </button>
      <button
        type="button"
        disabled={working !== null}
        onClick={() => run('chat')}
        aria-label={working === 'chat' ? 'Exporting chat' : 'Export chat'}
        aria-busy={working === 'chat'}
        data-tip="Export chat: save the whole conversation as a PDF"
      >
        <Icon name={working === 'chat' ? 'clock' : 'output'} size={17} />
      </button>
      <button
        type="button"
        disabled={working !== null}
        onClick={() => run('report')}
        aria-label={working === 'report' ? 'Building report' : 'Export report'}
        aria-busy={working === 'report'}
        data-tip="Export report: save a full session report as a PDF"
      >
        <Icon name={working === 'report' ? 'clock' : 'chart'} size={17} />
      </button>
    </div>
  );
}

/** Every tool call this session, newest first: what ran, what it printed, how it ended. */
function OutputView({ tools }: { tools: ToolMark[] }) {
  if (!tools.length) {
    return (
      <p className="console2__empty">
        Nothing has run yet. When NOVA uses a tool (a command, a file read, a web search), its input, output and
        result appear here.
      </p>
    );
  }
  return (
    <ol className="out2">
      {[...tools].reverse().map((t, i) => {
        const state = t.running ? 'running' : t.ok === false ? 'failed' : 'done';
        return (
          <li key={`${t.name}${i}`} className={`out2__item is-${state}`}>
            <header className="out2__head">
              <span className="out2__dot" aria-hidden="true" />
              <b className="out2__name">{t.name}</b>
              {t.detail ? <span className="out2__detail">{t.detail}</span> : null}
              <span className="out2__meta">
                {t.startedAt ? stamp(t.startedAt).slice(11, 19) + ' · ' : ''}
                {refused(t) ? 'not allowed' : state}
                {t.ms != null ? ` · ${(t.ms / 1000).toFixed(1)}s` : ''}
              </span>
            </header>
            {t.preview ? <pre className="out2__pre out2__pre--in">{t.preview}</pre> : null}
            {t.output ? <pre className="out2__pre">{t.output}</pre> : null}
            {t.error ? <pre className="out2__pre out2__pre--err">{t.error}</pre> : null}
            {!t.preview && !t.output && !t.error ? (
              <p className="out2__none">{t.running ? 'Running…' : 'No printed output (the result went to NOVA).'}</p>
            ) : null}
          </li>
        );
      })}
    </ol>
  );
}

const LOG_FILTERS: Array<[string, (k: ActivityItem['kind']) => boolean]> = [
  ['All', () => true],
  ['Errors', (k) => k === 'error'],
  ['Chat', (k) => k === 'chat' || k === 'success' || k === 'info'],
  ['Tools', (k) => k === 'tool' || k === 'success' || k === 'error'],
  ['Terminal', (k) => k === 'terminal'],
  ['Voice', (k) => k === 'voice'],
  ['System', (k) => k === 'system'],
];

/** Local date and time with milliseconds: `2026-12-07 21:41:16.123`. */
function stamp(at: number): string {
  const d = new Date(at);
  const p = (n: number, w = 2) => String(n).padStart(w, '0');
  return `${d.getFullYear()}-${p(d.getMonth() + 1)}-${p(d.getDate())} ${p(d.getHours())}:${p(d.getMinutes())}:${p(d.getSeconds())}.${p(d.getMilliseconds(), 3)}`;
}

/** The activity log, oldest first like a real log, with filters and export. */
function LogsView({ session }: { session: AgentSession }) {
  const [filter, setFilter] = useState(0);
  const end = useRef<HTMLLIElement>(null);
  const rows = [...session.activity].reverse().filter((a) => LOG_FILTERS[filter][1](a.kind));
  // Braces: newer Chrome returns a Promise from scrollIntoView, and React would call it as a cleanup.
  useEffect(() => {
    end.current?.scrollIntoView({ block: 'end' });
  }, [rows.length]);
  const exportLog = () => {
    const text = [...session.activity]
      .reverse()
      .map((a) => `${stamp(a.at)}  ${a.kind.toUpperCase().padEnd(8)}  ${a.text}`)
      .join('\n');
    const url = URL.createObjectURL(new Blob([text + '\n'], { type: 'text/plain' }));
    const link = Object.assign(document.createElement('a'), { href: url, download: `nova-${stamp(Date.now()).slice(0, 10)}.log` });
    link.click();
    URL.revokeObjectURL(url);
  };
  return (
    <div className="logs">
      <div className="logs__bar">
        {LOG_FILTERS.map(([label], i) => (
          <button key={label} type="button" className={i === filter ? 'is-active' : ''} onClick={() => setFilter(i)}>
            {label}
          </button>
        ))}
        <span className="logs__count">{rows.length} entries</span>
        <button type="button" onClick={exportLog} disabled={!session.activity.length} title="Download as a .log file">
          Export
        </button>
      </div>
      {rows.length ? (
        <ol className="logs__list">
          {rows.map((a) => (
            <li key={a.id} className={`logs__row logs__row--${a.kind}`}>
              <time dateTime={new Date(a.at).toISOString()}>{stamp(a.at)}</time>
              <span className="logs__kind">{a.kind}</span>
              <span className="logs__text">{a.text}</span>
            </li>
          ))}
          <li ref={end} aria-hidden="true" />
        </ol>
      ) : (
        <p className="console2__empty">No activity in this view yet.</p>
      )}
    </div>
  );
}

function Composer({ session }: { session: AgentSession }) {
  const { draft, setDraft, inputRef } = useComposer();
  const [attachNote, setAttachNote] = useState('');
  const listening = session.voice === 'listening';
  const speaking = session.voice === 'speaking';

  const submit = (event?: FormEvent) => {
    event?.preventDefault();
    if (!draft.trim()) return;
    session.sendMessage(draft);
    setDraft('');
  };
  const onKeyDown = (event: KeyboardEvent<HTMLTextAreaElement>) => {
    if (event.key === 'Enter' && !event.shiftKey) {
      event.preventDefault();
      submit();
    }
  };
  const insert = (text: string) => {
    const next = draft && !draft.endsWith(' ') && !draft.endsWith('\n') ? `${draft} ${text}` : `${draft}${text}`;
    setDraft(next);
    window.setTimeout(() => inputRef.current?.focus(), 0);
  };
  const attach = () => {
    setAttachNote('Choose files in the window that opened…');
    api.pickAttachments().then(
      ({ files, skipped }) => {
        // Pictures are sent to the model; other files are named for NOVA to read.
        const ref = (f: string) => (/\.(jpe?g|png|webp|heic)$/i.test(f) ? `[photo: ${f}]` : `\`${f}\``);
        if (files.length) insert(files.map(ref).join(' ') + ' ');
        setAttachNote(skipped.length ? `Skipped: ${skipped.join('; ')}` : '');
      },
      (e: Error) => setAttachNote(`Attach failed: ${e.message}`),
    );
  };

  return (
    <form className="composer2" onSubmit={submit}>
      <button
        type="button"
        className={`mic2${listening ? ' is-live' : ''}${speaking ? ' is-speaking' : ''}`}
        onPointerDown={() => talkPress(session)}
        onPointerUp={() => talkRelease(session)}
        onPointerLeave={() => talkRelease(session)}
        aria-pressed={listening}
        title={listening ? 'Listening: sends when you stop talking, or press to send now' : speaking ? 'Interrupt and talk' : 'Tap or hold to talk (Space)'}
      >
        <Icon name="mic" size={20} />
      </button>
      <div className="composer2__field">
        <textarea
          ref={inputRef}
          className="composer2__input"
          // Keeps macOS from floating its writing-suggestion bubble over the field.
          {...{ writingsuggestions: 'false' }}
          value={draft}
          onChange={(e) => setDraft(e.target.value)}
          onKeyDown={onKeyDown}
          placeholder={
            listening ? 'Listening… press Space to send' : session.busy ? 'Working… new messages are queued' : 'Message NOVA…'
          }
          aria-label="Message NOVA"
          rows={1}
        />
        {attachNote ? (
          <span className="composer2__note" role="status">
            {attachNote}
          </span>
        ) : null}
        <div className="composer2__tools">
          <button type="button" aria-label="Attach files" data-tip="Attach files (opens Finder)" onClick={attach}>
            <Icon name="clip" />
          </button>
          <button type="button" aria-label="Insert a code block" data-tip="Insert a code block" onClick={() => insert('\n```\n\n```\n')}>
            <Icon name="code" />
          </button>
          <button type="button" aria-label="Analyze an image" data-tip="Analyze an image" onClick={() => insert('Read the text in the image at ')}>
            <Icon name="image" />
          </button>
        </div>
      </div>
      <label className="composer2__speak" title="Read replies aloud">
        <input type="checkbox" checked={session.speakReplies} onChange={(e) => session.setSpeakReplies(e.target.checked)} />
        <span>Voice</span>
      </label>
      <button type="submit" className="send2" disabled={!draft.trim()} title="Send (Enter)">
        <Icon name="send" size={20} />
      </button>
    </form>
  );
}
