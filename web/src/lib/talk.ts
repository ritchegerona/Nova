/**
 * One rule for every talk button and the Space key. Held: letting go sends.
 * Tapped: NOVA keeps listening and sends by itself when the voice stops, or on
 * the next press. A tap used to end the recording before a Bluetooth
 * microphone had even opened.
 */
const TAP_MS = 1500;
let pressedAt = 0;

interface Talk {
  voice: string;
  toggleVoice(): void;
}

export function talkPress(session: Talk, now = Date.now()) {
  if (session.voice === 'listening') {
    pressedAt = 0;
    session.toggleVoice();
  } else if (session.voice === 'idle' || session.voice === 'speaking') {
    pressedAt = now;
    session.toggleVoice();
  }
}

/** Also called when the pointer merely leaves a button that was never pressed. */
export function talkRelease(session: Talk, now = Date.now()) {
  const held = pressedAt > 0 && now - pressedAt >= TAP_MS;
  pressedAt = 0;
  if (held && session.voice === 'listening') session.toggleVoice();
}
