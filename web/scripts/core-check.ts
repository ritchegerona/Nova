// Self-check for the arc-reactor state machine: `npm run check:core`.
import assert from 'node:assert/strict';
import { CoreMachine, coreReducer } from '../src/state/core';

for (const v of ['speaking', 'listening', 'transcribing'] as const) {
  assert.equal(coreReducer(v, { kind: 'voice.state', state: 'idle' }), 'idle', `${v} -> idle`);
}
assert.equal(coreReducer('thinking', { kind: 'voice.state', state: 'idle' }), 'thinking', 'voice idle keeps thinking');

const m = new CoreMachine();
m.dispatch({ kind: 'assistant.state', busy: true });
m.dispatch({ kind: 'voice.state', state: 'speaking' });
assert.equal(m.dispatch({ kind: 'voice.state', state: 'idle' }).state, 'thinking', 'still busy -> thinking');
m.dispatch({ kind: 'assistant.completed' });
m.dispatch({ kind: 'voice.state', state: 'speaking' });
assert.equal(m.dispatch({ kind: 'voice.state', state: 'idle' }).state, 'idle', 'reply read out -> idle');
console.log('core-check: ok');
