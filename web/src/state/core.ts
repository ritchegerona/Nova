/**
 * Neural Core state machine.
 *
 * The core reflects **actual application state**, never decoration: every
 * transition is derived from a server event or the connection status, so an
 * idle core while a turn streams is impossible.
 *
 * ```mermaid
 * stateDiagram-v2
 *     [*] --> offline: no connection
 *     offline --> idle: connection open
 *     idle --> thinking: assistant.state busy
 *     thinking --> speaking: voice_state speaking
 *     thinking --> listening: voice start
 *     listening --> transcribing: voice stop
 *     transcribing --> thinking: transcription final
 *     thinking --> executing: tool.started
 *     executing --> thinking: tool.completed while busy
 *     executing --> idle: tool.completed when done
 *     thinking --> idle: assistant.completed
 *     thinking --> interrupted: response.interrupt
 *     any --> error: assistant.error
 *     error --> idle: next frame
 * ```
 *
 * `interrupted` is terminal for the turn in flight and resolves on the next
 * frame. `error` is transient and clears on the next frame, so a provider
 * hiccup does not wedge the UI.
 */

import type { CoreState } from '../services/protocol';

export type CoreEvent =
  | { kind: 'connection'; status: 'open' | 'connecting' | 'reconnecting' | 'closed' }
  | { kind: 'assistant.state'; busy: boolean }
  | { kind: 'assistant.delta' }
  | { kind: 'assistant.completed' }
  | { kind: 'assistant.error' }
  | { kind: 'voice.state'; state: 'idle' | 'listening' | 'transcribing' | 'speaking' }
  | { kind: 'tool.started' }
  | { kind: 'tool.completed'; busy: boolean }
  | { kind: 'interrupt' }
  /** Clears a transient error/interrupted state back to idle. */
  | { kind: 'settle' };

export interface CoreSnapshot {
  state: CoreState;
  /** Human-readable label for the HUD. */
  label: string;
  /** True while the agent holds a turn. */
  busy: boolean;
}

const LABELS: Record<CoreState, string> = {
  idle: 'IDLE',
  listening: 'LISTENING',
  transcribing: 'TRANSCRIBING',
  thinking: 'THINKING',
  speaking: 'SPEAKING',
  executing: 'EXECUTING',
  interrupted: 'INTERRUPTED',
  error: 'ERROR',
};

/** Pure reducer: `(state, event) -> state`. Exported for tests. */
export function coreReducer(state: CoreState, event: CoreEvent): CoreState {
  switch (event.kind) {
    case 'connection':
      if (event.status === 'open') return state === 'error' ? 'idle' : state;
      if (event.status === 'closed') return 'idle';
      // connecting / reconnecting: keep whatever the last frame said.
      return state;

    case 'assistant.state':
      // Idle again: a transient `interrupted` resolves, anything else holds.
      return event.busy ? 'thinking' : state === 'interrupted' ? 'idle' : state;

    case 'assistant.delta':
      // Text arriving means the model is answering: leave a tool call behind.
      return state === 'executing' ? 'thinking' : state;

    case 'assistant.completed':
      return 'idle';

    case 'assistant.error':
      return 'error';

    case 'voice.state':
      if (event.state === 'listening') return 'listening';
      if (event.state === 'transcribing') return 'transcribing';
      if (event.state === 'speaking') return 'speaking';
      // Voice went idle: leave the voice states too, not only `interrupted`
      // (a finished reply used to stay "SPEAKING" until the next event).
      return state === 'interrupted' || state === 'speaking' || state === 'listening' || state === 'transcribing'
        ? 'idle'
        : state;

    case 'tool.started':
      return 'executing';

    case 'tool.completed':
      return event.busy ? 'thinking' : 'idle';

    case 'interrupt':
      return 'interrupted';

    case 'settle':
      return state === 'error' || state === 'interrupted' ? 'idle' : state;
  }
}

export class CoreMachine {
  private state: CoreState = 'idle';
  private busy = false;
  private listeners = new Set<(snapshot: CoreSnapshot) => void>();

  snapshot(): CoreSnapshot {
    return { state: this.state, label: LABELS[this.state], busy: this.busy };
  }

  /** Applies one event and returns the new snapshot. */
  dispatch(event: CoreEvent): CoreSnapshot {
    if (event.kind === 'assistant.state') this.busy = event.busy;
    if (event.kind === 'assistant.completed') this.busy = false;
    let next = coreReducer(this.state, event);
    // Voice finished while a turn still runs: it is thinking, not idle.
    if (event.kind === 'voice.state' && next === 'idle' && this.busy) next = 'thinking';
    if (next !== this.state) {
      this.state = next;
      // A fresh frame clears a transient error/interrupted state.
      if (next !== 'error' && next !== 'interrupted') this.state = next;
    }
    const snapshot = this.snapshot();
    for (const listener of this.listeners) listener(snapshot);
    return snapshot;
  }

  subscribe(listener: (snapshot: CoreSnapshot) => void): () => void {
    this.listeners.add(listener);
    return () => this.listeners.delete(listener);
  }
}