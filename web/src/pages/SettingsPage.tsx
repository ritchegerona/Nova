/**
 * Settings and Security.
 *
 * Presents the live security posture and the settings the backend exposes,
 * plus the workspace switcher. The voice is chosen in Voice Center; other
 * configuration stays hand-edited (shared with the TUI).
 */

import { ConfirmButton } from '../components/ConfirmButton';
import { useEffect, useState } from 'react';
import { getMotion, setMotion, type Motion } from '../lib/motion';
import { setDensity, useDensity } from '../lib/density';
import { THEMES, THEME_NAMES, setTheme, useTheme } from '../lib/theme';
import { api } from '../services/api';
import type { AgentSession } from '../hooks/useAgentSession';
import type { AgentStatus, Capabilities } from '../services/protocol';
import { WorkspaceSettings } from '../components/WorkspaceSettings';
import { UserAvatar } from '../components/UserAvatar';
import { save, toAvatar, useUsers } from '../lib/users';
import type { UserProfile, Users } from '../services/api';

/** Add, remove and rename users, pick the active one, set each avatar. */
function UserSettings() {
  const users = useUsers();
  const [note, setNote] = useState('');
  const [newName, setNewName] = useState('');

  const commit = (next: Users, done: string) => {
    setNote('Saving…');
    save(next).then(() => setNote(done), (e: Error) => setNote(e.message));
  };
  const patch = (id: string, change: Partial<UserProfile>, done: string) =>
    users && commit({ ...users, users: users.users.map((u) => (u.id === id ? { ...u, ...change } : u)) }, done);

  if (!users) return null;
  const add = () => {
    const name = newName.trim();
    if (!name) return;
    const id = `u-${Date.now().toString(36)}`;
    setNewName('');
    commit({ ...users, users: [...users.users, { id, name, avatar: null }] }, `Added ${name}.`);
  };
  const remove = (u: UserProfile) => {
    const rest = users.users.filter((x) => x.id !== u.id);
    commit({ active: users.active === u.id ? rest[0].id : users.active, users: rest }, `Removed ${u.name}.`);
  };
  const picture = (u: UserProfile, file: File | undefined) => {
    if (!file) return;
    toAvatar(file).then((avatar) => patch(u.id, { avatar }, 'Picture updated.'), (e: Error) => setNote(e.message));
  };

  return (
    <section className="panel">
      <div className="panel__title">Users</div>
      <div className="panel__body users">
        {users.users.map((u) => (
          <div key={u.id} className={`users__row${u.id === users.active ? ' is-active' : ''}`}>
            <span className="users__avatar">
              <UserAvatar user={u} size={26} />
            </span>
            <input
              className="users__name"
              defaultValue={u.name}
              aria-label="Name"
              maxLength={40}
              onBlur={(e) => {
                const name = e.target.value.trim();
                if (name && name !== u.name) patch(u.id, { name }, 'Name saved.');
              }}
            />
            <label className="users__btn">
              Picture…
              <input type="file" accept="image/png,image/jpeg,image/webp,image/gif,image/heic" hidden onChange={(e) => picture(u, e.target.files?.[0])} />
            </label>
            <button type="button" className="users__btn" onClick={() => patch(u.id, { avatar: 'logo' }, 'Logo set.')}>
              Logo
            </button>
            <button type="button" className="users__btn" onClick={() => patch(u.id, { avatar: null }, 'Icon set.')} disabled={!u.avatar}>
              Icon
            </button>
            {u.id === users.active ? (
              <span className="users__tag">active</span>
            ) : (
              <button type="button" className="users__btn" onClick={() => commit({ ...users, active: u.id }, `${u.name} is now active.`)}>
                Use
              </button>
            )}
            <ConfirmButton className="users__btn users__btn--danger" ask="Remove?" onConfirm={() => remove(u)} disabled={users.users.length < 2}>
              Remove
            </ConfirmButton>
          </div>
        ))}
        <div className="users__row">
          <input
            className="users__name"
            value={newName}
            onChange={(e) => setNewName(e.target.value)}
            onKeyDown={(e) => e.key === 'Enter' && add()}
            placeholder="New user name"
            aria-label="New user name"
            maxLength={40}
          />
          <button type="button" className="users__btn" onClick={add} disabled={!newName.trim() || users.users.length >= 20}>
            Add user
          </button>
        </div>
        {note ? <p className="voice-pick__hint" role="status">{note}</p> : null}
        <p className="voice-pick__hint">Profiles set the name and avatar shown in the chat. They are not logins.</p>
      </div>
    </section>
  );
}

function ThemeChoice() {
  const theme = useTheme();
  return (
    <>
      {THEMES.map((t) => (
        <label key={t} className="voice-pick__check">
          <input type="radio" name="theme" checked={theme === t} onChange={() => setTheme(t)} />
          <span className={`swatch swatch--${t}`} aria-hidden="true" />
          {THEME_NAMES[t]}
        </label>
      ))}
    </>
  );
}

function DensitySetting() {
  const density = useDensity();
  return (
    <section className="panel">
      <div className="panel__title">View</div>
      <div className="panel__body">
        {(['comfortable', 'compact'] as const).map((d) => (
          <label key={d} className="voice-pick__check">
            <input type="radio" name="density" checked={density === d} onChange={() => setDensity(d)} />
            {d === 'compact' ? 'Compact: the whole UI smaller, more on screen' : 'Comfortable (default)'}
          </label>
        ))}
        <ThemeChoice />
        <p className="voice-pick__hint">Both are also on the top bar, next to the clock.</p>
      </div>
    </section>
  );
}

function MotionSetting() {
  const [motion, setLocal] = useState<Motion>(getMotion);
  return (
    <section className="panel">
      <div className="panel__title">Animation</div>
      <div className="panel__body">
        <label className="voice-pick__check">
          <input
            type="checkbox"
            checked={motion === 'system'}
            onChange={(e) => {
              const next: Motion = e.target.checked ? 'system' : 'on';
              setMotion(next);
              setLocal(next);
            }}
          />
          Follow macOS Reduce Motion (stops the waveform and the arc reactor when it is on)
        </label>
        <p className="voice-pick__hint">Off: NOVA always animates, whatever the system setting.</p>
      </div>
    </section>
  );
}

export function SettingsPage({ session }: { session: AgentSession }) {
  const [status, setStatus] = useState<AgentStatus | null>(null);
  const [caps, setCaps] = useState<Capabilities | null>(null);

  useEffect(() => {
    let cancelled = false;
    void (async () => {
      try {
        const [s, c] = await Promise.all([api.status(), api.capabilities()]);
        if (cancelled) return;
        setStatus(s);
        setCaps(c);
      } catch {
        // Leave the panels empty; the security posture text is static guidance.
      }
    })();
    return () => {
      cancelled = true;
    };
  }, [session.status]);

  return (
    <div className="page">
      <div className="page__head">
        <h1>Settings and Security</h1>
        <p>
          Choose the workspace folder below; pick the voice in Voice Center.
          Everything else lives in <code>~/Library/Application Support/nova/config.toml</code>,
          shared with the TUI.
        </p>
      </div>

      <WorkspaceSettings busy={session.busy} />
      <UserSettings />
      <DensitySetting />
      <MotionSetting />

      <section className="panel">
        <div className="panel__title">Local-first posture</div>
        <div className="panel__body">
          <dl className="kv">
            <dt>Loopback default</dt>
            <dd>127.0.0.1 — LAN access is opt-in and requires a token</dd>
            <dt>Cloud voice</dt>
            <dd>
              {caps?.voice.tts_backend === 'online'
                ? 'replies are spoken by Microsoft Edge in the voice you chose; offline falls back to local voices'
                : caps?.voice.tts_backend === 'provider' ||
              caps?.voice.stt_backend === 'provider'
                ? 'one or both voice halves use a provider endpoint'
                : 'none in use — local backends'}
            </dd>
            <dt>Reasoning exposed</dt>
            <dd>never — chain-of-thought is not forwarded to the browser</dd>
            <dt>Secrets exposed</dt>
            <dd>never — no API key or token appears in any response</dd>
            <dt>Offline mode</dt>
            <dd>{status?.offline ? 'on' : 'off'}</dd>
            <dt>Theme</dt>
            <dd>{status?.theme ?? '—'}</dd>
          </dl>
        </div>
      </section>

      <section className="panel">
        <div className="panel__title">Stealth mode</div>
        <div className="panel__body">
          <label className="switch">
            <input
              type="checkbox"
              checked={status?.stealth ?? false}
              onChange={(e) => {
                const on = e.target.checked;
                void api
                  .setStealth(on)
                  .then((r) => setStatus((s) => (s ? { ...s, stealth: r.stealth } : s)));
              }}
            />
            Stealth mode
          </label>
          <p className="voice-pick__hint">
            Quiet, slow scans; a generic browser User-Agent for web tools; and no on-disk audit
            or session history this session. VPN/Tor routing is enforced only in a build with the
            privacy modules.
          </p>
        </div>
      </section>

      <section className="panel">
        <div className="panel__title">Voice preferences</div>
        <div className="panel__body">
          <label className="switch">
            <input
              type="checkbox"
              checked={session.speakReplies}
              onChange={(e) => session.setSpeakReplies(e.target.checked)}
            />
            Speak replies aloud
          </label>
        </div>
      </section>

      <div className="notice notice--empty">
        Full configuration (bind address, token, STT/TTS model paths, VAD, task
        scheduling) is documented in <code>docs/VOICE_ENGINE.md</code> and{' '}
        <code>docs/SECURITY.md</code>, and lives in the config file rather than
        behind a second approval surface.
      </div>
    </div>
  );
}