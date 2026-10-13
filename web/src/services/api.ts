/**
 * REST client for the NOVA AI Assistant API (`/api/v1`).
 *
 * The token, when configured on the server, is sent as a bearer header. It is
 * read from the Vite env (`VITE_NOVA_TOKEN`) for development against a
 * token-protected server; nothing sensitive is stored in the bundle by default.
 */

import type {
  AgentStatus,
  Capabilities,
  Conversation,
  DocumentList,
  Insights,
  Overview,
  Providers,
  ToolSpec,
  VoiceChoices,
} from './protocol';

const BASE = import.meta.env?.VITE_NOVA_API_BASE ?? '';
const TOKEN = import.meta.env?.VITE_NOVA_TOKEN;

async function get<T>(path: string): Promise<T> {
  const headers: Record<string, string> = { Accept: 'application/json' };
  if (TOKEN) headers.Authorization = `Bearer ${TOKEN}`;
  const response = await fetch(`${BASE}${path}`, { headers });
  if (!response.ok) {
    throw new Error(`${path} failed: ${response.status}`);
  }
  return (await response.json()) as T;
}

async function post<T>(path: string, body: unknown, method = 'POST'): Promise<T> {
  const headers: Record<string, string> = { Accept: 'application/json', 'Content-Type': 'application/json' };
  if (TOKEN) headers.Authorization = `Bearer ${TOKEN}`;
  const response = await fetch(`${BASE}${path}`, { method, headers, body: JSON.stringify(body) });
  const data = (await response.json().catch(() => ({}))) as T & { error?: string };
  if (!response.ok) throw new Error(data.error ?? `${path} failed: ${response.status}`);
  return data;
}

/** Runs one terminal command; the body streams its output (see `/api/v1/terminal`). */
export async function runTerminal(command: string, cwd: string | null, signal: AbortSignal): Promise<Response> {
  const headers: Record<string, string> = { 'Content-Type': 'application/json' };
  if (TOKEN) headers.Authorization = `Bearer ${TOKEN}`;
  const response = await fetch(`${BASE}/api/v1/terminal`, {
    method: 'POST',
    headers,
    body: JSON.stringify({ command, cwd }),
    signal,
  });
  if (!response.ok || !response.body) throw new Error((await response.text().catch(() => '')) || `terminal failed: ${response.status}`);
  return response;
}

/** `null` avatar = person icon, `'logo'` = NOVA emblem, else an image data URL. */
export interface UserProfile {
  id: string;
  name: string;
  avatar: string | null;
}
export interface Users {
  active: string;
  users: UserProfile[];
}

/** `/api/v1/transcript`: every entry of the conversation. */
export interface FullTranscript {
  provider: string;
  model: string;
  workspace: string;
  entries: Array<{
    role: 'user' | 'assistant' | 'system';
    text: string;
    error: string | null;
    at: number;
    elapsed_ms: number | null;
    model: string | null;
    tokens: number | null;
    tools: Array<{
      name: string;
      detail: string;
      ok: boolean;
      running: boolean;
      error: string | null;
      preview: string | null;
      output: string | null;
      elapsed_ms: number | null;
    }>;
  }>;
}

/** `/api/v1/system`: live host metrics (nulls until the sampler's first read). */
export interface SystemStats {
  version: string;
  ready: boolean;
  cpu: number | null;
  mem_percent: number | null;
  disk_percent: number | null;
  net_rx: number | null;
  net_tx: number | null;
  history: { cpu: number[]; mem: number[]; net: number[] };
}

/** `/api/v1/extensions`: skill sources and connected MCP servers. */
export interface Extensions {
  plugins: Record<string, { id: string; description: string }[]>;
  mcp_failed: string[];
  signed_in: string[];
  mcp: Record<string, string[]>;
  mcp_config: string | null;
}

export const api = {
  extensions: () => get<Extensions>('/api/v1/extensions'),

  schedule: (
    request:
      | { action: 'create'; name: string; prompt: string; schedule: string }
      | { action: 'pause' | 'resume' | 'delete'; id: number },
  ) => post<{ ok: boolean }>('/api/v1/schedule', request),

  /** Files the next undo would put back. */
  undoable: () => get<{ files: string[] }>('/api/v1/undo'),
  undo: () => post<{ restored: string[]; removed: string[]; skipped: string[] }>('/api/v1/undo', {}),

  system: () => get<SystemStats>('/api/v1/system'),

  /** Opens a workspace file in the app installed for it (Preview, Word, …). */
  open: (path: string) => post<{ opened: string; with: string }>('/api/v1/open', { path }),

  health: () =>
    get<{
      status: string;
      protocol_version: number;
      service: string;
    }>('/health'),

  status: () => get<AgentStatus>('/api/v1/status'),

  capabilities: () => get<Capabilities>('/api/v1/capabilities'),

  providers: () => get<Providers>('/api/v1/providers'),

  overview: () => get<Overview>('/api/v1/overview'),

  voices: () => get<VoiceChoices>('/api/v1/voices'),

  workspace: () => get<{ current: string; recent: string[]; home: string | null }>('/api/v1/workspace'),

  /** Native folder chooser on this Mac; `path` is null when cancelled. */
  pickWorkspace: () => post<{ path: string | null }>('/api/v1/workspace/pick', {}),

  /** Models every usable provider serves, grouped by provider (can take a few seconds). */
  models: (refresh = false) =>
    get<{
      active: { preset: string; model: string };
      groups: Array<{ id: string; label: string; models: string[] }>;
      favorites: string[];
    }>(
      refresh ? '/api/v1/models?refresh=true' : '/api/v1/models',
    ),

  /** Checks a provider key (lists its models), then saves it; the key is never sent back. */
  saveProviderKey: (provider: string, key: string, saveAnyway = false) =>
    post<{ provider: string; key_configured: boolean; checked: boolean; models: number | null }>(
      '/api/v1/providers/key',
      { provider, key, save_anyway: saveAnyway },
    ),

  removeProviderKey: (provider: string) =>
    post<{ provider: string; key_configured: boolean }>('/api/v1/providers/key', { provider }, 'DELETE'),

  /** Stars or unstars a model (shared with the terminal's favorites). */
  toggleFavorite: (model: string) =>
    post<{ model: string; favorite: boolean; favorites: string[] }>('/api/v1/models/favorite', { model }),

  /** Switches provider + model (409 while a task runs). */
  setModel: (provider: string, model: string) =>
    post<{ provider: string; preset: string; model: string; note: string }>('/api/v1/model', { provider, model }),

  /** Dashboard user profiles (display only: name + avatar). */
  users: () => get<Users>('/api/v1/users'),
  saveUsers: (users: Users) => post<Users>('/api/v1/users', users, 'PUT'),

  /** The whole conversation (all entries), for exports. */
  transcript: () => get<FullTranscript>('/api/v1/transcript'),

  /** Prints export HTML to `<workspace>/exports/*.pdf`; returns its workspace path. */
  exportPdf: (kind: 'chat' | 'report', title: string, html: string) =>
    post<{ path: string; bytes: number }>('/api/v1/export', { kind, title, html }),

  /** Native file chooser; outside files are copied into `attachments/`. */
  pickAttachments: () => post<{ files: string[]; skipped: string[] }>('/api/v1/attach/pick', {}),

  /** Restarts NOVA in another folder (refused while a task runs). */
  setWorkspace: (path: string) =>
    post<{ path: string; restarting: boolean }>('/api/v1/workspace', { path }),

  /** Switches the reply voice now (saved to config) and speaks a sample. */
  setVoice: (choice: { edge: string | null; mms: boolean; piper: string | null }) =>
    post<{ tts_chain: string | null; silent: string | null }>('/api/v1/voice', choice),

  /** Turns stealth mode on or off now (saved to config). */
  setStealth: (on: boolean) => post<{ stealth: boolean }>('/api/v1/stealth', { on }),

  conversations: (limit = 12, q?: string) =>
    get<{ conversations: Conversation[] }>(
      `/api/v1/conversations?limit=${limit}${q ? `&q=${encodeURIComponent(q)}` : ''}`,
    ),

  /** AI Engine and Privacy Shield panels: counts and settings only. */
  insights: () => get<Insights>('/api/v1/insights'),

  /** Documents in the workspace (PDF, Word, sheets, text, images). */
  documents: () => get<DocumentList>('/api/v1/documents'),

  /** Saves the current chat, then continues this saved one. */
  resumeSession: (id: string) => post<{ resumed: boolean; turns: number }>('/api/v1/conversations/resume', { id }),

  /** Deletes one saved session; the chat clears if it is the one on screen. */
  deleteSession: (id: string) => post<{ removed: number }>('/api/v1/conversations', { id }, 'DELETE'),

  /** Deletes every saved session (and clears the chat if it was saved). */
  clearSessions: () => post<{ removed: number }>('/api/v1/conversations', { all: true }, 'DELETE'),

  /** Tool catalog, de-duplicated across categories for the Tools page. */
  async toolCatalog(): Promise<ToolSpec[]> {
    const caps = await get<Capabilities>('/api/v1/capabilities');
    return caps.tools.catalog;
  },
};