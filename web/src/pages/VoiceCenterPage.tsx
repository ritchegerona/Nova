/**
 * Voice Center: the hybrid voice pipeline's actual state.
 *
 * Shows which backend each half uses and whether audio leaves the machine —
 * read from the server's capabilities, not from a hardcoded assumption.
 */

import { useEffect, useState } from 'react';
import { Link } from 'react-router-dom';
import { api } from '../services/api';
import type { AgentSession } from '../hooks/useAgentSession';
import type { Capabilities, VoiceChoices } from '../services/protocol';

/** Offline Piper file stem → readable name: `en_US-joe-medium` → `Joe (en_US)`. */
function piperLabel(stem: string): string {
  const [lang, name] = stem.split('-');
  if (!name) return stem;
  const nice = name.replace(/_/g, ' ').replace(/\b\w/g, (c) => c.toUpperCase());
  return `${nice} (${lang})`;
}

function VoicePicker({ onChanged }: { onChanged: () => void }) {
  const [choices, setChoices] = useState<VoiceChoices | null>(null);
  const [edge, setEdge] = useState<string>('');
  const [mms, setMms] = useState(false);
  const [piper, setPiper] = useState<string>('');
  const [note, setNote] = useState('');
  const [saving, setSaving] = useState(false);

  useEffect(() => {
    api.voices().then(
      (c) => {
        setChoices(c);
        setEdge(c.current.edge ?? '');
        setMms(c.current.mms);
        setPiper(c.current.piper ?? c.offline[0]?.id ?? '');
      },
      (e: Error) => setNote(e.message),
    );
  }, []);

  const apply = () => {
    setSaving(true);
    setNote('Switching voice…');
    api
      .setVoice({ edge: edge || null, mms, piper: piper || null })
      .then(
        (r) => {
          setNote(
            r.silent
              ? `Saved, but NOVA cannot speak now: ${r.silent}`
              : 'Saved. Listen: the new voice is speaking a sample.',
          );
          onChanged();
        },
        (e: Error) => setNote(`Could not switch: ${e.message}`),
      )
      .finally(() => setSaving(false));
  };

  if (!choices) return <div className="notice notice--empty">{note || 'Loading voices…'}</div>;
  return (
    <section className="panel">
      <div className="panel__title">Voice selection</div>
      <div className="panel__body voice-pick">
        <label className="voice-pick__row">
          <span className="voice-pick__label">Online voice</span>
          <select className="field" value={edge} onChange={(e) => setEdge(e.target.value)}>
            <option value="">None: offline only (private)</option>
            {choices.online.map((v) => (
              <option key={v.id} value={v.id}>
                {v.label}
              </option>
            ))}
          </select>
          <span className="voice-pick__hint">
            Microsoft Edge neural voices, best quality. For Taglish, the Filipino voices sound most natural. Needs internet; reply text is sent to Microsoft.
          </span>
        </label>

        <label className="voice-pick__row">
          <span className="voice-pick__label">Offline voice</span>
          <select className="field" value={piper} onChange={(e) => setPiper(e.target.value)}>
            {choices.offline.map((v) => (
              <option key={v.id} value={v.id}>
                {piperLabel(v.id)}
                {v.female == null ? '' : v.female ? ' · female' : ' · male'}
              </option>
            ))}
          </select>
          <span className="voice-pick__hint">Piper, on this Mac. Speaks when the online voice does not answer. NOVA keeps it male or female to match.</span>
        </label>

        <label className="voice-pick__check">
          <input
            type="checkbox"
            checked={mms}
            disabled={!choices.mms_installed}
            onChange={(e) => setMms(e.target.checked)}
          />
          <span>
            Tagalog offline backup (Meta MMS, male)
            {choices.mms_installed ? '' : ' · not installed: run scripts/setup-voice.sh'}
          </span>
        </label>

        <div className="composer__row">
          <button type="button" className="btn btn--primary" disabled={saving} onClick={apply}>
            {saving ? 'Applying…' : 'Apply & preview'}
          </button>
          {note ? <span className="voice-pick__note" role="status">{note}</span> : null}
        </div>
      </div>
    </section>
  );
}

export function VoiceCenterPage({ session }: { session: AgentSession }) {
  const [caps, setCaps] = useState<Capabilities | null>(null);
  const [error, setError] = useState<string | null>(null);
  const [capsSeq, setCapsSeq] = useState(0);

  useEffect(() => {
    let cancelled = false;
    void (async () => {
      try {
        const loaded = await api.capabilities();
        if (!cancelled) setCaps(loaded);
      } catch (e) {
        if (!cancelled) setError(String(e));
      }
    })();
    return () => {
      cancelled = true;
    };
  }, [capsSeq]);

  const voice = caps?.voice;
  const leavesMachine =
    voice != null &&
    (voice.stt_backend === 'provider' || voice.tts_backend !== 'local');

  return (
    <div className="page">
      <div className="page__head">
        <h1>Voice Center</h1>
        <p>
          Hybrid voice: local speech-to-text and local synthesis by default; the
          provider's audio endpoints only when explicitly configured. This panel
          reports what the server actually wired.
        </p>
      </div>

      {error ? <div className="notice notice--error">{error}</div> : null}
      {!caps && !error ? <div className="notice notice--empty">Loading capabilities…</div> : null}

      {voice ? (
        <section className="panel">
          <div className="panel__title">Pipeline</div>
          <div className="panel__body">
            <dl className="kv">
              <dt>Availability</dt>
              <dd>{voice.available ? 'available' : 'unavailable'}</dd>
              {voice.reason ? (
                <>
                  <dt>Reason</dt>
                  <dd>{voice.reason}</dd>
                </>
              ) : null}
              {voice.cannot_listen ? (
                <>
                  <dt>Cannot listen</dt>
                  <dd>{voice.cannot_listen}. Speaking still works.</dd>
                </>
              ) : null}
              <dt>Speech to text</dt>
              <dd>
                {voice.stt_backend === 'local' ? 'local (whisper-cli)' : 'provider endpoint'}
              </dd>
              <dt>Text to speech</dt>
              <dd>
                {voice.tts_engine === 'edge'
                  ? 'online voice (Microsoft Edge), with an offline backup'
                  : voice.tts_engine === 'piper'
                  ? 'local neural voice (Piper)'
                  : voice.tts_backend === 'local'
                    ? 'local system voice (say)'
                    : 'provider endpoint'}
              </dd>
            </dl>
          </div>
        </section>
      ) : null}

      <VoicePicker onChanged={() => setCapsSeq((n) => n + 1)} />

      {leavesMachine ? (
        <div className="notice">
          Audio is processed by a cloud provider. Set <code>[voice] stt = "local"</code>{' '}
          to keep transcription on this machine.
        </div>
      ) : null}

      <section className="panel">
        <div className="panel__title">Live session</div>
        <div className="panel__body">
          <dl className="kv">
            <dt>State</dt>
            <dd>{session.voice}</dd>
            <dt>Mic level</dt>
            <dd>{Math.round(session.voiceLevel * 100)}%</dd>
            <dt>Speak replies</dt>
            <dd>
              <label className="switch">
                <input
                  type="checkbox"
                  checked={session.speakReplies}
                  onChange={(e) => session.setSpeakReplies(e.target.checked)}
                />
                {session.speakReplies ? 'on' : 'muted'}
              </label>
            </dd>
          </dl>
          <div className="composer__row" style={{ marginTop: 12 }}>
            <button
              type="button"
              className={`btn${session.voice === 'listening' ? ' btn--listening' : ''}`}
              onClick={session.toggleVoice}
            >
              {session.voice === 'listening' ? 'Stop listening' : 'Start listening'}
            </button>
            <Link to="/voice/full" className="btn btn--primary">
              Full-screen voice mode
            </Link>
          </div>
        </div>
      </section>
    </div>
  );
}