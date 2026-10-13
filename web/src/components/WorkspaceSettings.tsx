/**
 * Workspace settings: choose the folder NOVA works in for a new activity.
 *
 * Switching restarts the dashboard in that folder (same port); the page waits
 * for it to come back, then reloads. Refused by the server while a task runs.
 */

import { useEffect, useState, type FormEvent } from 'react';
import { api } from '../services/api';

export function WorkspaceSettings({ busy }: { busy: boolean }) {
  const [current, setCurrent] = useState('');
  const [recent, setRecent] = useState<string[]>([]);
  const [home, setHome] = useState('');
  const [typed, setTyped] = useState('');
  const [note, setNote] = useState('');
  const [working, setWorking] = useState(false);

  useEffect(() => {
    api.workspace().then(
      (w) => {
        setCurrent(w.current);
        setRecent(w.recent.filter((p) => p !== w.current));
        setHome(w.home ?? '');
      },
      (e: Error) => setNote(e.message),
    );
  }, []);

  const pretty = (p: string) => (home && p.startsWith(home) ? `~${p.slice(home.length)}` : p);

  const switchTo = async (path: string) => {
    if (!path.trim()) return;
    setWorking(true);
    setNote(`Switching to ${pretty(path)}…`);
    try {
      const r = await api.setWorkspace(path);
      if (!r.restarting) {
        setNote('Already working in that folder.');
        setWorking(false);
        return;
      }
      setNote(`Restarting NOVA in ${pretty(r.path)}…`);
      // Wait for the restarted server to answer from the new folder, then reload.
      for (let i = 0; i < 60; i += 1) {
        await new Promise((ok) => window.setTimeout(ok, 500));
        try {
          if ((await api.workspace()).current === r.path) {
            window.location.reload();
            return;
          }
        } catch {
          // still restarting
        }
      }
      setNote('NOVA did not come back. Check ~/.local/state/nova/web-*.log');
    } catch (e) {
      setNote(`Could not switch: ${(e as Error).message}`);
    }
    setWorking(false);
  };

  const browse = async () => {
    setNote('Choose a folder in the window that opened…');
    try {
      const { path } = await api.pickWorkspace();
      if (path) await switchTo(path);
      else setNote('');
    } catch (e) {
      setNote(`Folder chooser unavailable: ${(e as Error).message}. Type the path instead.`);
    }
  };

  const submit = (e: FormEvent) => {
    e.preventDefault();
    void switchTo(typed);
  };

  const disabled = working || busy;
  return (
    <section className="panel">
      <div className="panel__title">Workspace</div>
      <div className="panel__body voice-pick">
        <div className="voice-pick__row">
          <span className="voice-pick__label">Current folder</span>
          <code className="ws-current">{current ? pretty(current) : '…'}</code>
          <span className="voice-pick__hint">
            NOVA reads, writes and runs commands here. Switching starts a fresh session in the new folder.
          </span>
        </div>

        <div className="composer__row">
          <button type="button" className="btn btn--primary" disabled={disabled} onClick={() => void browse()}>
            Choose folder…
          </button>
          {busy ? <span className="voice-pick__note">A task is running: switch when it finishes.</span> : null}
        </div>

        <form className="voice-pick__row" onSubmit={submit}>
          <span className="voice-pick__label">Or type a path</span>
          <div className="composer__row">
            <input
              className="field ws-input"
              value={typed}
              onChange={(e) => setTyped(e.target.value)}
              placeholder="~/Documents/my-project"
              spellCheck={false}
              aria-label="Workspace folder path"
            />
            <button type="submit" className="btn" disabled={disabled || !typed.trim()}>
              Open
            </button>
          </div>
        </form>

        {recent.length ? (
          <div className="voice-pick__row">
            <span className="voice-pick__label">Recent</span>
            <ul className="ws-recent">
              {recent.map((p) => (
                <li key={p}>
                  <button type="button" className="row row--open" disabled={disabled} onClick={() => void switchTo(p)}>
                    <span className="file-ico is-dir" aria-hidden="true" />
                    <span className="row__text">{pretty(p)}</span>
                  </button>
                </li>
              ))}
            </ul>
          </div>
        ) : null}

        {note ? <p className="voice-pick__note" role="status">{note}</p> : null}
      </div>
    </section>
  );
}
