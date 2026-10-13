/**
 * Voice-first full-screen mode: just the core, enlarged, with voice controls
 * and no other panels. Reuses the same mood/look logic and `.core`/`Mascot`
 * markup as the Command page's hero, and the existing listening/speaking
 * wave animation already driven by `--level` — nothing new to render a
 * waveform, just more room for what's already there.
 */

import { Link } from 'react-router-dom';
import { Mascot } from '../components/Mascot';
import { Icon } from '../components/Icons';
import type { AgentSession } from '../hooks/useAgentSession';
import { useMascotMood } from './CommandPage';
import { talkPress, talkRelease } from '../lib/talk';

export function VoiceModePage({ session }: { session: AgentSession }) {
  const state = session.core.state;
  const [mood, look, coreRef] = useMascotMood(state);
  const listening = session.voice === 'listening';

  return (
    <div className="voicemode">
      <Link to="/voice" className="voicemode__exit" title="Exit full screen" aria-label="Exit voice mode">
        <Icon name="close" size={22} />
      </Link>
      <button
        type="button"
        className="core voicemode__core"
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
      <div className="voicemode__controls">
        <button type="button" className={`btn${listening ? ' btn--listening' : ''}`} onClick={session.toggleVoice}>
          {listening ? 'Stop listening' : 'Start listening'}
        </button>
        <label className="switch">
          <input
            type="checkbox"
            checked={session.speakReplies}
            onChange={(e) => session.setSpeakReplies(e.target.checked)}
          />
          {session.speakReplies ? 'Speak replies: on' : 'Speak replies: muted'}
        </label>
      </div>
    </div>
  );
}
