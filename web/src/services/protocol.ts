/**
 * Wire protocol types mirroring `src/web_server.rs`.
 *
 * `PROTOCOL_VERSION` must match the Rust constant. A frame carrying a *newer*
 * version than the server speaks is refused by the server (`bad_version`), so
 * the client declares its own and reacts to the error rather than guessing.
 */

export const PROTOCOL_VERSION = 1;

/** Every server frame, in both directions. */
export interface Envelope<P = unknown> {
  protocol_version: number;
  /** Event name, e.g. `assistant.delta`. */
  type: string;
  /** Monotonic across all connections: the client detects gaps without a clock. */
  seq: number;
  session_id: string;
  ts: number;
  payload: P;
}

/** Neural Core states. `interrupted` is terminal for the turn in flight. */
export type CoreState =
  | 'idle'
  | 'listening'
  | 'transcribing'
  | 'thinking'
  | 'speaking'
  | 'executing'
  | 'interrupted'
  | 'error';

/** Voice machine states, matching `src/voice/mod.rs::VoiceState`. */
export type VoiceState = 'idle' | 'listening' | 'transcribing' | 'speaking';

/** Which voice backend is in force — `local` never leaves the machine. */
export interface VoiceCapability {
  available: boolean;
  reason: string | null;
  /** Why NOVA cannot listen although it can speak. */
  cannot_listen: string | null;
  stt_backend: 'local' | 'provider';
  tts_backend: 'local' | 'online' | 'provider';
  /** `piper` = local neural voice, `say` = macOS system voice. */
  tts_engine?: 'edge' | 'piper' | 'say' | 'provider';
}

export interface VoiceChoices {
  online: Array<{ id: string; label: string }>;
  offline: Array<{ id: string; female: boolean | null }>;
  mms_installed: boolean;
  current: { edge: string | null; mms: boolean; piper: string | null };
}

export interface Capabilities {
  protocol_version: number;
  voice: VoiceCapability;
  tools: { catalog: ToolSpec[] };
  features: {
    vpn: boolean;
    tor: boolean;
    hacker_mode: boolean;
    memory: boolean;
  };
}

export interface ToolSpec {
  name: string;
  category: string;
  description: string;
}

export interface AgentStatus {
  busy: boolean;
  model: string;
  provider: string;
  voice: {
    state: VoiceState;
    speak_replies: boolean;
    unavailable: string | null;
    cannot_listen: string | null;
  };
  theme: string;
  offline: boolean;
  tool_policy: string;
  memory_attached: boolean;
  stealth: boolean;
}

export interface Providers {
  active: {
    provider: string;
    preset: string;
    model: string;
    base_url: string;
    key_configured: boolean;
  };
  presets: Array<{
    id: string;
    label: string;
    base_url: string;
    default_model: string;
    /** Runs on this computer (Ollama, LM Studio, …): no key needed. */
    local: boolean;
    key_configured: boolean;
    /** `env`: from an environment variable (wins; can't be removed here). */
    key_source: 'env' | 'saved' | 'none';
  }>;
}

/** One tool call shown inside the reply that made it. */
export interface ToolMark {
  name: string;
  running: boolean;
  ok?: boolean;
  detail?: string;
  /** Client clock (ms) when the call started, and how long it took. */
  startedAt?: number;
  ms?: number;
  /** Code or command the call ran, its output (bounded tail) and error. */
  preview?: string;
  output?: string;
  error?: string;
}

/** One transcript entry. `role: 'system'` covers errors. */
export interface TranscriptEntry {
  id: string;
  role: 'user' | 'assistant' | 'system';
  text: string;
  /** Set while a turn streams. */
  streaming?: boolean;
  kind?: 'info' | 'success' | 'error';
  tools?: ToolMark[];
  elapsedMs?: number | null;
  interrupted?: boolean;
  /** Client clock (ms) when the entry appeared; absent for restored ones. */
  at?: number;
}

/** One line of the live activity feed. */
export interface ActivityItem {
  id: string;
  at: number;
  kind: 'info' | 'success' | 'error' | 'tool' | 'voice' | 'chat' | 'terminal' | 'system';
  text: string;
}

/** `/api/v1/overview`: what the agent is aware of. */
export interface Overview {
  workspace: {
    root: string;
    total: number;
    entries: Array<{ name: string; dir: boolean; size: number; modified: number }>;
  };
  tasks: Array<{
    id: number;
    prompt: string;
    status: string;
    schedule: string | null;
    name: string | null;
    paused: boolean;
    result: string | null;
    next_run: number | null;
    updated_at: number;
  }>;
  queue: string[];
  insights: Array<{
    kind: 'task_failed' | 'finding';
    text: string;
    severity?: string;
    at: string | number;
  }>;
  memory: {
    attached: boolean;
    enabled?: boolean;
    total?: number;
    recent?: Array<{
      id: string;
      category: string;
      text: string;
      tags: string[];
      updated_at: number;
    }>;
  };
}

export interface Conversation {
  /** File name: what resume/delete take. */
  id: string;
  path: string;
  updated: number;
  label: string | null;
  turns: number;
  preview: string;
  workspace: string | null;
  /** The matching line, when listed by a search. */
  snippet?: string | null;
}

/** `/api/v1/documents`: documents in the workspace, newest first. */
export interface DocumentList {
  root: string;
  truncated: boolean;
  documents: Array<{ path: string; name: string; ext: string; size: number; modified: number }>;
}

/** Server payloads the client actually consumes. */
export interface SessionReadyPayload {
  session_id: string;
  protocol_version: number;
}

export interface DeltaPayload {
  text: string;
}

export interface VoiceStatePayload {
  state: VoiceState;
  level: number;
}

export interface TranscriptionPayload {
  text: string;
}

export interface ToolStartedPayload {
  name: string;
  detail: string;
}

export interface ToolCompletedPayload {
  name: string;
  ok: boolean;
  detail: string;
  error?: string;
}

export interface CompletedPayload {
  text: string;
  model: string | null;
  elapsed_ms: number | null;
  usage: {
    prompt_tokens: number;
    completion_tokens: number;
    total_tokens: number;
  } | null;
}

/** One question from NOVA, waiting for the owner's yes or no. */
export interface PermissionRequest {
  id: string;
  tool: string;
  /** Every argument of the call, exactly as it will run. */
  text: string;
}

export interface ErrorPayload {
  message: string;
  code?: string;
}

/** Client → server messages. */
export type ClientMessage =
  | { protocol_version: number; type: 'message.send'; request_id: string; payload: { text: string } }
  | { protocol_version: number; type: 'response.interrupt'; payload: Record<string, never> }
  | { protocol_version: number; type: 'session.new'; payload: Record<string, never> }
  | { protocol_version: number; type: 'permission.answer'; payload: { id: string; allow: boolean; all?: boolean } }
  | { protocol_version: number; type: 'voice.start' | 'voice.stop'; payload: Record<string, never> }
  | { protocol_version: number; type: 'voice.speak'; payload: { on: boolean } }
  | { protocol_version: number; type: 'voice_status'; payload: Record<string, never> };

/**
 * Builds a client envelope. A fresh request id per call lets the caller match
 * the `task.progress` ack to its own message.
 */
export function envelope<T extends object>(
  type: string,
  payload: T,
  requestId?: string,
): string {
  return JSON.stringify({
    protocol_version: PROTOCOL_VERSION,
    type,
    seq: 0,
    session_id: '',
    ts: Math.floor(Date.now() / 1000),
    payload,
    ...(requestId ? { request_id: requestId } : {}),
  });
}
/** `/api/v1/insights`: reply timing and what PII masking did (counts only). */
export interface Insights {
  engine: {
    provider: string;
    model: string;
    offline: boolean;
    busy: boolean;
    turns: number;
    replies: number;
    errors: number;
    last_secs: number | null;
    last_tokens: number | null;
    last_tokens_per_sec: number | null;
    last_error: boolean;
    avg_secs: number | null;
    history: Array<{ secs: number; error: boolean }>;
  };
  privacy: {
    pii_redaction: boolean;
    remote_model: boolean;
    masking_active: boolean;
    custom_terms: number;
    requests: number;
    masked_requests: number;
    /** Distinct personal items masked (the most seen in any one request). */
    protected: number;
    kinds: Array<{ kind: string; count: number }>;
    dashboard_loopback_only: boolean;
    token_required: boolean;
    api_key_set: boolean;
  };
}
