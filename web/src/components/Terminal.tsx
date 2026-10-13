/**
 * A working terminal in the browser: each command runs in your login shell on
 * this Mac (`/api/v1/terminal`) and its output streams in as it prints.
 * Keeps the folder between commands (`cd` works), ↑/↓ history, Ctrl+C or Stop
 * to end a command, `clear` to wipe the screen. No TTY: full-screen programs
 * (vim, top) and prompts that wait for typed input do not work here.
 */

import { useEffect, useRef, useState, type KeyboardEvent } from 'react';
import type { AgentSession } from '../hooks/useAgentSession';
import { api, runTerminal } from '../services/api';

interface Block {
  id: number;
  cwd: string;
  command: string;
  output: string;
  status: number | null; // null while running
  stopped?: boolean;
}

const MAX_OUTPUT = 200_000; // chars kept per command, the latest
const TRAILER = /\n?\u001e(\d+)\u001e([^\n]*)\n?$/;
// eslint-disable-next-line no-control-regex
const ANSI = /\u001b\[[0-9;?]*[ -/]*[@-~]|\u001b[@-_]/g;

let seq = 0;

export function Terminal({ session, active }: { session: AgentSession; active: boolean }) {
  const [blocks, setBlocks] = useState<Block[]>([]);
  const [cwd, setCwd] = useState('');
  const [home, setHome] = useState('');
  const [input, setInput] = useState('');
  const history = useRef<string[]>([]);
  const cursor = useRef(-1);
  const running = useRef<AbortController | null>(null);
  const screen = useRef<HTMLDivElement>(null);
  const field = useRef<HTMLInputElement>(null);

  useEffect(() => {
    api.workspace().then(
      (w) => {
        setCwd((c) => c || w.current);
        setHome(w.home ?? '');
      },
      () => undefined,
    );
  }, []);
  useEffect(() => {
    if (active) field.current?.focus();
  }, [active]);
  useEffect(() => {
    screen.current?.scrollTo({ top: screen.current.scrollHeight });
  }, [blocks]);
  useEffect(() => () => running.current?.abort(), []);

  const short = (path: string) => (home && path.startsWith(home) ? `~${path.slice(home.length)}` : path) || '~';
  const busy = blocks.some((b) => b.status === null);

  const update = (id: number, fn: (b: Block) => Block) => setBlocks((all) => all.map((b) => (b.id === id ? fn(b) : b)));

  async function run(raw: string) {
    const command = raw.trim();
    if (!command) return;
    history.current = [command, ...history.current.filter((h) => h !== command)].slice(0, 100);
    cursor.current = -1;
    if (command === 'clear') {
      setBlocks([]);
      return;
    }
    const id = (seq += 1);
    const at = cwd;
    setBlocks((all) => [...all, { id, cwd: at, command, output: '', status: null }]);
    const ctl = new AbortController();
    running.current = ctl;
    let text = '';
    try {
      const response = await runTerminal(command, at || null, ctl.signal);
      const reader = response.body!.getReader();
      const decoder = new TextDecoder();
      for (;;) {
        const { value, done } = await reader.read();
        if (done) break;
        text += decoder.decode(value, { stream: true }).replace(/\r(?!\n)/g, '\n').replace(ANSI, '');
        if (text.length > MAX_OUTPUT) text = text.slice(-MAX_OUTPUT);
        const shown = text.replace(/\n?\u001e[\s\S]*$/, '');
        update(id, (b) => ({ ...b, output: shown }));
      }
      const end = TRAILER.exec(text);
      const status = end ? Number(end[1]) : 0;
      if (end?.[2]) setCwd(end[2]);
      update(id, (b) => ({ ...b, output: text.replace(TRAILER, ''), status }));
      session.log(status === 0 ? 'terminal' : 'error', `Terminal: $ ${command} → exit ${status} (${short(end?.[2] || at)})`);
    } catch (e) {
      const stopped = ctl.signal.aborted;
      update(id, (b) => ({
        ...b,
        output: b.output + (stopped ? '^C' : `\n${(e as Error).message}`),
        status: stopped ? 130 : 1,
        stopped,
      }));
      session.log(stopped ? 'info' : 'error', `Terminal: $ ${command} → ${stopped ? 'stopped' : (e as Error).message}`);
    } finally {
      if (running.current === ctl) running.current = null;
    }
  }

  const onKey = (e: KeyboardEvent<HTMLInputElement>) => {
    if (e.key === 'Enter') {
      e.preventDefault();
      if (busy) return;
      const c = input;
      setInput('');
      void run(c);
    } else if (e.key === 'c' && e.ctrlKey) {
      e.preventDefault();
      running.current?.abort();
    } else if (e.key === 'l' && e.ctrlKey) {
      e.preventDefault();
      setBlocks([]);
    } else if (e.key === 'ArrowUp' || e.key === 'ArrowDown') {
      e.preventDefault();
      const h = history.current;
      cursor.current = Math.max(-1, Math.min(h.length - 1, cursor.current + (e.key === 'ArrowUp' ? 1 : -1)));
      setInput(cursor.current === -1 ? '' : h[cursor.current]);
    }
  };

  const prompt = (path: string) => (
    <span className="term__prompt">
      <b>nova</b> <span>{short(path)}</span> %
    </span>
  );

  return (
    <div className="term" hidden={!active} onClick={() => window.getSelection()?.isCollapsed && field.current?.focus()}>
      <div className="term__screen" ref={screen}>
        <p className="term__hello">
          NOVA terminal · commands run in your login shell on this Mac. Ctrl+C stops · ↑/↓ history · clear
        </p>
        {blocks.map((b) => (
          <div key={b.id} className="term__block">
            <div className="term__line">
              {prompt(b.cwd)} <span className="term__cmd">{b.command}</span>
            </div>
            {b.output ? <pre className="term__out">{b.output}</pre> : null}
            {b.status !== null && b.status !== 0 && !b.stopped ? (
              <div className="term__status">exit {b.status}</div>
            ) : null}
          </div>
        ))}
        <div className="term__line term__input">
          {prompt(cwd)}
          <input
            ref={field}
            value={input}
            onChange={(e) => setInput(e.target.value)}
            onKeyDown={onKey}
            placeholder={busy ? 'running… Ctrl+C to stop' : ''}
            spellCheck={false}
            autoCapitalize="off"
            autoComplete="off"
            aria-label="Terminal command"
          />
          {busy ? (
            <button type="button" className="term__stop" onClick={() => running.current?.abort()}>
              Stop
            </button>
          ) : null}
        </div>
      </div>
    </div>
  );
}
