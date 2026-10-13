/**
 * The one hook that binds transport to UI state.
 *
 * The transcript is driven **only by server events** (`turn.started`,
 * `assistant.delta`, `assistant.completed`, `transcript.snapshot`), never by a
 * local echo. That is what makes typed turns, voice turns, queued turns, a
 * reload and a second tab all render identically, with no repeated text. It
 * contains no agent logic: the Rust agent stays the only reasoning engine.
 */

import { useCallback, useEffect, useMemo, useRef, useState } from 'react';
import { api } from '../services/api';
import { playDoneChime } from '../lib/chime';
import { AgentSocket, type ConnectionStatus } from '../services/socket';
import { CoreMachine, type CoreSnapshot } from '../state/core';
import type {
  ActivityItem,
  AgentStatus,
  PermissionRequest,
  ToolMark,
  TranscriptEntry,
  VoiceState,
} from '../services/protocol';

/** WS URL: same host/port in production (the Rust server serves this bundle). */
function wsUrl(): string {
  if (import.meta.env?.VITE_NOVA_WS_URL) return import.meta.env?.VITE_NOVA_WS_URL;
  const proto = window.location.protocol === 'https:' ? 'wss' : 'ws';
  return `${proto}://${window.location.host}/ws`;
}

let entrySeq = 0;
const nextId = () => `e${(entrySeq += 1)}`;
const ACTIVITY_MAX = 500;

export interface AgentSession {
  status: ConnectionStatus;
  core: CoreSnapshot;
  transcript: TranscriptEntry[];
  activity: ActivityItem[];
  voice: VoiceState;
  voiceLevel: number;
  speakReplies: boolean;
  /** Last thing the mic heard, shown under the reactor. */
  heard: string | null;
  /** Last voice failure (mic, transcription, speech); clears itself. */
  voiceError: string | null;
  /** Live backend status from `/api/v1/status`. */
  info: AgentStatus | null;
  model: string | null;
  provider: string | null;
  busy: boolean;
  /** Bumps after every finished turn, so data panels can refresh. */
  turnSeq: number;
  /** Questions waiting for the owner, oldest first. */
  questions: PermissionRequest[];
  answer(id: string, allow: boolean, all?: boolean): void;
  sendMessage(text: string): void;
  interrupt(): void;
  /** Saves this conversation and starts an empty one (all tabs). */
  newSession(): void;
  toggleVoice(): void;
  setSpeakReplies(on: boolean): void;
  /** Re-reads `/api/v1/status` (model, provider, voice) now. */
  refreshStatus(): void;
  /** Adds a line to the activity log (Logs tab, alerts). */
  log(kind: ActivityItem['kind'], text: string): void;
}

export function useAgentSession(wsUrlOverride?: string): AgentSession {
  const socket = useMemo(
    () => new AgentSocket(wsUrlOverride ?? wsUrl(), import.meta.env?.VITE_NOVA_TOKEN),
    [wsUrlOverride],
  );
  const core = useMemo(() => new CoreMachine(), []);
  const [status, setStatus] = useState<ConnectionStatus>('connecting');
  const [snapshot, setSnapshot] = useState<CoreSnapshot>(core.snapshot());
  const [transcript, setTranscript] = useState<TranscriptEntry[]>([]);
  const [activity, setActivity] = useState<ActivityItem[]>([]);
  const [voice, setVoice] = useState<VoiceState>('idle');
  const [voiceLevel, setVoiceLevel] = useState(0);
  const [speakReplies, setSpeakRepliesLocal] = useState(false);
  const [heard, setHeard] = useState<string | null>(null);
  const [voiceError, setVoiceError] = useState<string | null>(null);
  const settleTimer = useRef<number | null>(null);
  const voiceErrorTimer = useRef<number | null>(null);
  const [info, setInfo] = useState<AgentStatus | null>(null);
  const [busy, setBusy] = useState(false);
  const [questions, setQuestions] = useState<PermissionRequest[]>([]);
  const [turnSeq, setTurnSeq] = useState(0);
  const [statusSeq, setStatusSeq] = useState(0);

  const lastVoice = useRef<VoiceState | null>(null);
  // Id of the assistant entry currently receiving deltas.
  const streaming = useRef<string | null>(null);

  const log = useCallback((kind: ActivityItem['kind'], text: string) => {
    if (!text) return;
    setActivity((items) =>
      [{ id: nextId(), at: Date.now(), kind, text }, ...items].slice(0, ACTIVITY_MAX),
    );
  }, []);

  useEffect(() => {
    const offFrame = socket.onFrame((type, payload) => applyFrame(type, payload));
    const offStatus = socket.onStatus((s) => {
      setStatus(s);
      log(s === 'closed' ? 'error' : 'system', `Connection ${s}`);
      core.dispatch({ kind: 'connection', status: s });
      setSnapshot(core.snapshot());
    });
    socket.connect();
    return () => {
      offFrame();
      offStatus();
      socket.dispose();
    };
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [socket]);

  /** Status/model/voice snapshot, on connect and after every turn. */
  useEffect(() => {
    if (status !== 'open') return;
    let cancelled = false;
    api
      .status()
      .then((s) => {
        if (cancelled) return;
        setInfo(s);
        setSpeakRepliesLocal(s.voice.speak_replies);
        setVoice(s.voice.state);
      })
      .catch(() => {
        // A missing status must not block chat: the transcript still streams.
      });
    return () => {
      cancelled = true;
    };
  }, [status, turnSeq, statusSeq]);

  function dispatchCore(event: Parameters<CoreMachine['dispatch']>[0]) {
    core.dispatch(event);
    setSnapshot(core.snapshot());
  }

  /** Applies a change to the live assistant entry (creating one if needed). */
  function updateLive(fn: (entry: TranscriptEntry) => TranscriptEntry) {
    // Resolve the target now, not inside the updater: React runs updaters
    // later, after an `assistant.completed` in the same tick has cleared
    // `streaming.current`, which used to start a second, never-ending reply.
    let target = streaming.current;
    if (!target) {
      target = nextId();
      streaming.current = target;
    }
    const id = target;
    setTranscript((entries) => {
      const list = entries.some((e) => e.id === id)
        ? entries
        : [...entries, { id, role: 'assistant' as const, text: '', streaming: true, tools: [], at: Date.now() }];
      return list.map((e) => (e.id === id ? fn(e) : e));
    });
  }

  function applyFrame(type: string, payload: unknown) {
    const p = (payload ?? {}) as Record<string, unknown>;
    switch (type) {
      case 'transcript.snapshot': {
        const rows = (p.entries as Array<Record<string, unknown>> | undefined) ?? [];
        streaming.current = null;
        setTranscript(
          rows.map((row) => {
            const id = nextId();
            if (row.streaming) streaming.current = id;
            return {
              id,
              role: row.role === 'user' ? 'user' : 'assistant',
              text: String(row.text ?? ''),
              streaming: Boolean(row.streaming),
              tools: ((row.tools as ToolMark[] | undefined) ?? []).map((t) => ({
                name: t.name,
                ok: t.ok,
                running: Boolean(t.running),
              })),
            } satisfies TranscriptEntry;
          }),
        );
        setBusy(Boolean(p.busy));
        dispatchCore({ kind: 'assistant.state', busy: Boolean(p.busy) });
        return;
      }
      case 'turn.started': {
        const user = String(p.user ?? '');
        const id = nextId();
        streaming.current = id;
        setTranscript((entries) => [
          ...entries.map((e) => (e.streaming ? { ...e, streaming: false } : e)),
          ...(user ? [{ id: nextId(), role: 'user' as const, text: user, at: Date.now() }] : []),
          { id, role: 'assistant', text: '', streaming: true, tools: [], at: Date.now() },
        ]);
        setHeard(null);
        if (user) log('chat', `You: ${user}`);
        log('system', 'Turn started: NOVA is working');
        dispatchCore({ kind: 'assistant.state', busy: true });
        return;
      }
      case 'permission.pending': {
        const requests = (p.requests as PermissionRequest[] | undefined) ?? [];
        setQuestions(requests);
        if (requests.length) log('system', `NOVA asks to use ${requests[0].tool}`);
        return;
      }
      case 'assistant.state': {
        if (p.state === 'interrupted') {
          dispatchCore({ kind: 'interrupt' });
          log('info', 'Interrupt requested');
          return;
        }
        const isBusy = Boolean(p.busy);
        setBusy(isBusy);
        dispatchCore({ kind: 'assistant.state', busy: isBusy });
        return;
      }
      case 'assistant.delta': {
        const text = String(p.text ?? '');
        if (!text) return;
        updateLive((e) => ({ ...e, text: e.text + text }));
        dispatchCore({ kind: 'assistant.delta' });
        return;
      }
      case 'assistant.completed': {
        const text = String(p.text ?? '');
        const target = streaming.current;
        streaming.current = null;
        setTranscript((entries) =>
          entries.map((e) =>
            e.id === target
              ? {
                  ...e,
                  text: e.text || text,
                  streaming: false,
                  elapsedMs: (p.elapsed_ms as number | null) ?? null,
                  interrupted: Boolean(p.interrupted),
                  tools: e.tools?.map((t) => ({ ...t, running: false })),
                }
              : e,
          ),
        );
        const ms = p.elapsed_ms as number | null | undefined;
        log(
          p.interrupted ? 'info' : 'success',
          `Reply ${p.interrupted ? 'interrupted' : 'finished'}${ms != null ? ` in ${(ms / 1000).toFixed(1)}s` : ''}${text ? ` · ${text.length} chars` : ''}`,
        );
        dispatchCore({ kind: 'assistant.completed' });
        if (!p.interrupted) playDoneChime();
        setTurnSeq((n) => n + 1);
        return;
      }
      case 'assistant.error': {
        const message = String(p.message ?? 'unknown error');
        setTranscript((entries) => [
          ...entries,
          { id: nextId(), role: 'system', text: message, kind: 'error', at: Date.now() },
        ]);
        log('error', message);
        dispatchCore({ kind: 'assistant.error' });
        // Error is a transient core state: settle back so the HUD never sticks.
        if (settleTimer.current) window.clearTimeout(settleTimer.current);
        settleTimer.current = window.setTimeout(() => dispatchCore({ kind: 'settle' }), 4000);
        return;
      }
      case 'voice.error': {
        const message = String(p.message ?? 'voice error');
        setVoiceError(message);
        log('error', `Voice: ${message}`);
        if (voiceErrorTimer.current) window.clearTimeout(voiceErrorTimer.current);
        voiceErrorTimer.current = window.setTimeout(() => setVoiceError(null), 8000);
        return;
      }
      case 'tool.started': {
        const name = String(p.name ?? 'tool');
        const detail = String(p.detail ?? '');
        updateLive((e) => ({
          ...e,
          tools: [
            ...(e.tools ?? []),
            {
              name,
              detail,
              running: true,
              startedAt: Date.now(),
              preview: typeof p.preview === 'string' ? p.preview : undefined,
            },
          ],
        }));
        log('tool', `Tool started: ${name}${detail ? ` · ${detail}` : ''}`);
        dispatchCore({ kind: 'tool.started' });
        return;
      }
      case 'tool.output': {
        const name = String(p.name ?? 'tool');
        const output = String(p.output ?? '');
        updateLive((e) => {
          const tools = [...(e.tools ?? [])];
          const k = toolIndex(tools, p.index, name);
          if (k !== -1) tools[k] = { ...tools[k], output };
          return { ...e, tools };
        });
        return;
      }
      case 'tool.completed': {
        const name = String(p.name ?? 'tool');
        const ok = p.ok === true;
        const extra = {
          preview: typeof p.preview === 'string' ? p.preview : undefined,
          output: typeof p.output === 'string' ? p.output : undefined,
          error: typeof p.error === 'string' ? p.error : undefined,
        };
        const serverMs = typeof p.elapsed_ms === 'number' ? p.elapsed_ms : undefined;
        let took: number | undefined = serverMs;
        updateLive((e) => {
          const tools = [...(e.tools ?? [])];
          const k = toolIndex(tools, p.index, name);
          if (k === -1) tools.push({ name, ok, running: false, ms: serverMs, ...extra });
          else {
            const startedAt = tools[k].startedAt;
            took = serverMs ?? (startedAt ? Date.now() - startedAt : undefined);
            tools[k] = { ...tools[k], ...extra, ok, running: false, ms: took };
          }
          return { ...e, tools };
        });
        log(
          ok ? 'success' : 'error',
          `Tool ${ok ? 'finished' : 'failed'}: ${name}${took != null ? ` (${(took / 1000).toFixed(1)}s)` : ''}${extra.error ? ` · ${extra.error}` : ''}`,
        );
        dispatchCore({ kind: 'tool.completed', busy: true });
        return;
      }
      case 'voice_state': {
        const state = p.state as VoiceState | undefined;
        if (state && state !== lastVoice.current) {
          lastVoice.current = state;
          log('voice', `Voice: ${state}`);
        }
        if (state) {
          setVoice(state);
          dispatchCore({ kind: 'voice.state', state });
        }
        if (typeof p.level === 'number') setVoiceLevel(p.level);
        return;
      }
      case 'voice.transcription.final': {
        const text = String(p.text ?? '');
        setHeard(text);
        log('voice', `Heard: ${text}`);
        return;
      }
      case 'toast': {
        log(p.kind === 'error' ? 'error' : 'info', String(p.message ?? ''));
        return;
      }
      default:
        return;
    }
  }

  const sendMessage = useCallback(
    (text: string) => {
      const trimmed = text.trim();
      if (!trimmed) return;
      void socket.sendChat(trimmed).then((ok) => {
        if (!ok) log('error', 'Not connected: message not sent');
      });
    },
    [socket, log],
  );

  // The server closes the prompt, so an answer that never arrived stays visible.
  const answer = useCallback(
    (id: string, allow: boolean, all = false) => {
      if (socket.answer(id, allow, all))
        log(allow ? 'success' : 'info', all ? 'You allowed everything for this session' : allow ? 'You allowed it' : 'You did not allow it');
      else log('error', 'Not connected: answer not sent');
    },
    [socket, log],
  );

  const interrupt = useCallback(() => {
    log('info', 'Stop requested');
    socket.interrupt();
  }, [socket, log]);

  const newSession = useCallback(() => {
    log('system', 'New session started');
    socket.newSession();
  }, [socket, log]);

  const toggleVoice = useCallback(() => {
    socket.voiceToggle(voice === 'listening');
  }, [socket, voice]);

  const setSpeakReplies = useCallback(
    (on: boolean) => {
      setSpeakRepliesLocal(on);
      socket.setSpeakReplies(on);
    },
    [socket],
  );

  return {
    status,
    core: snapshot,
    transcript,
    activity,
    voice,
    voiceLevel,
    speakReplies,
    heard,
    voiceError,
    info,
    model: info?.model ?? null,
    provider: info?.provider ?? null,
    busy,
    turnSeq,
    questions,
    answer,
    sendMessage,
    interrupt,
    newSession,
    toggleVoice,
    setSpeakReplies,
    log,
    refreshStatus: () => setStatusSeq((n) => n + 1),
  };
}

/** The live entry's tool row for a server row index (falls back to the running row by name). */
function toolIndex(tools: ToolMark[], index: unknown, name: string): number {
  if (typeof index === 'number' && tools[index]?.name === name) return index;
  return tools.findIndex((t) => t.name === name && t.running);
}
