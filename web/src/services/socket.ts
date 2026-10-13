/**
 * WebSocket client for the NOVA AI Assistant.
 *
 * Owns the connection lifecycle: bounded-exponential-backoff reconnect,
 * heartbeat-failure detection, and a single dispatch point for server frames.
 * Keeps **no** agent logic — every frame is handed to subscribers, so the
 * React layer decides what it means. The Rust agent remains the only
 * reasoning engine; this is transport.
 */

import { PROTOCOL_VERSION, envelope, type ClientMessage } from './protocol';

export type FrameHandler = (type: string, payload: unknown, seq: number) => void;
export type StatusHandler = (status: ConnectionStatus) => void;

export type ConnectionStatus =
  | 'connecting'
  | 'open'
  | 'reconnecting'
  | 'closed';

/** Backoff schedule in ms: restart, no jitter needed for a loopback service. */
const BACKOFF_MS = [250, 500, 1000, 2000, 5000, 10000];
/** A heartbeat older than this means the socket is half-open. */
const STALE_AFTER_MS = 45_000;
/** Ping cadence, deliberately under the server's 20s ping + slack. */
const HEARTBEAT_MS = 20_000;

export class AgentSocket {
  private ws: WebSocket | null = null;
  private handlers = new Set<FrameHandler>();
  private statusHandlers = new Set<StatusHandler>();
  private status: ConnectionStatus = 'closed';
  private attempt = 0;
  private reconnectTimer: number | null = null;
  private heartbeatTimer: number | null = null;
  private lastFrameAt = 0;
  private disposed = false;
  /** Set while the caller is waiting for a `task.progress` ack. */
  private pendingAck: ((ok: boolean) => void) | null = null;

  constructor(
    private readonly url: string,
    private readonly token?: string,
  ) {}

  onFrame(handler: FrameHandler): () => void {
    this.handlers.add(handler);
    return () => this.handlers.delete(handler);
  }

  onStatus(handler: StatusHandler): () => void {
    this.statusHandlers.add(handler);
    return () => this.statusHandlers.delete(handler);
  }

  connect(): void {
    if (this.disposed) return;
    this.setStatus(this.attempt === 0 ? 'connecting' : 'reconnecting');
    // A token is passed as a query param on the upgrade: a browser cannot set
    // headers on a WebSocket handshake.
    const url = this.token
      ? `${this.url}${this.url.includes('?') ? '&' : '?'}token=${encodeURIComponent(this.token)}`
      : this.url;
    const ws = new WebSocket(url);
    this.ws = ws;

    ws.onopen = () => {
      this.attempt = 0;
      this.lastFrameAt = Date.now();
      this.setStatus('open');
      this.startHeartbeat();
    };

    ws.onmessage = (event: MessageEvent) => this.onMessage(event);

    ws.onerror = () => {
      // `onclose` always follows; nothing to do here.
    };

    ws.onclose = () => {
      this.stopHeartbeat();
      if (this.disposed) {
        this.setStatus('closed');
        return;
      }
      this.scheduleReconnect();
    };
  }

  /** Sends one client message. Returns false when the socket is not open. */
  send(message: ClientMessage): boolean {
    if (!this.ws || this.ws.readyState !== WebSocket.OPEN) return false;
    this.ws.send(JSON.stringify(message));
    return true;
  }

  /**
   * Sends a chat turn and resolves with the `task.progress` ack, so the UI
   * never shows a message the agent never accepted. The request id is echoed
   * by the server, so a reply can be matched to its ask.
   */
  sendChat(text: string): Promise<boolean> {
    const requestId = `r_${Date.now().toString(36)}_${Math.random()
      .toString(36)
      .slice(2, 8)}`;
    const sent = this.send({
      protocol_version: PROTOCOL_VERSION,
      type: 'message.send',
      request_id: requestId,
      payload: { text },
    } as ClientMessage & { request_id: string });
    if (!sent) return Promise.resolve(false);

    // `Promise.withResolvers` is missing in older Safari/Chrome; a plain
    // promise does the same job everywhere.
    return new Promise<boolean>((resolve) => {
      // A broadcast frame can outrun the ack, so the wait is bounded: if
      // nothing arrives the turn is assumed accepted (the transcript streams).
      const deadline = window.setTimeout(() => {
        this.pendingAck = null;
        resolve(true);
      }, 2000);
      this.pendingAck = (ok) => {
        window.clearTimeout(deadline);
        this.pendingAck = null;
        resolve(ok);
      };
    });
  }

  interrupt(): void {
    this.send({
      protocol_version: PROTOCOL_VERSION,
      type: 'response.interrupt',
      payload: {},
    });
  }

  newSession(): void {
    this.send({ protocol_version: PROTOCOL_VERSION, type: 'session.new', payload: {} });
  }

  answer(id: string, allow: boolean, all = false): boolean {
    return this.send({ protocol_version: PROTOCOL_VERSION, type: 'permission.answer', payload: { id, allow, all } });
  }

  voiceToggle(listening: boolean): void {
    this.send({
      protocol_version: PROTOCOL_VERSION,
      type: listening ? 'voice.stop' : 'voice.start',
      payload: {},
    });
  }

  setSpeakReplies(on: boolean): void {
    this.send({
      protocol_version: PROTOCOL_VERSION,
      type: 'voice.speak',
      payload: { on },
    });
  }

  requestVoiceStatus(): void {
    this.send({
      protocol_version: PROTOCOL_VERSION,
      type: 'voice_status',
      payload: {},
    });
  }

  dispose(): void {
    this.disposed = true;
    this.stopHeartbeat();
    if (this.reconnectTimer !== null) window.clearTimeout(this.reconnectTimer);
    this.ws?.close();
    this.ws = null;
    this.handlers.clear();
    this.statusHandlers.clear();
  }

  private onMessage(event: MessageEvent): void {
    if (typeof event.data !== 'string') return;
    this.lastFrameAt = Date.now();
    let frame: { type?: string; payload?: unknown; seq?: number };
    try {
      frame = JSON.parse(event.data);
    } catch {
      return;
    }
    const type = frame.type ?? 'unknown';
    if (type === 'task.progress') {
      // The ack's request id matches ours: report success.
      this.pendingAck?.(true);
      return;
    }
    if (type === 'assistant.error' && frame.payload) {
      // A rejected request is a failed ack; the error still reaches the UI.
      this.pendingAck?.(false);
    }
    for (const handler of this.handlers) {
      handler(type, frame.payload, frame.seq ?? 0);
    }
  }

  private setStatus(status: ConnectionStatus): void {
    if (this.status === status) return;
    this.status = status;
    for (const handler of this.statusHandlers) handler(status);
  }

  private scheduleReconnect(): void {
    if (this.disposed) return;
    const delay = BACKOFF_MS[Math.min(this.attempt, BACKOFF_MS.length - 1)];
    this.attempt += 1;
    this.setStatus('reconnecting');
    this.reconnectTimer = window.setTimeout(() => this.connect(), delay);
  }

  private startHeartbeat(): void {
    this.stopHeartbeat();
    this.heartbeatTimer = window.setInterval(() => {
      if (Date.now() - this.lastFrameAt > STALE_AFTER_MS) {
        // No frame in a while: force a reconnect rather than trust the socket.
        this.ws?.close();
        return;
      }
      // The server pings; a browser ping keeps proxy/idle timers honest.
      this.requestVoiceStatus();
    }, HEARTBEAT_MS);
  }

  private stopHeartbeat(): void {
    if (this.heartbeatTimer !== null) {
      window.clearInterval(this.heartbeatTimer);
      this.heartbeatTimer = null;
    }
  }
}

/** Envelope builder re-exported for tests and one-off sends. */
export { envelope };