/** Workspace: the folder NOVA works in (switcher) and its files (click to open). */

import { useState } from 'react';
import { Empty, Panel } from '../components/Hud';
import { WorkspaceSettings } from '../components/WorkspaceSettings';
import type { AgentSession } from '../hooks/useAgentSession';
import { useOverview } from '../hooks/useOverview';
import { ago, bytes } from '../lib/format';
import { api } from '../services/api';

export function WorkspacePage({ session }: { session: AgentSession }) {
  const { overview } = useOverview(session.turnSeq);
  const [note, setNote] = useState('');
  const open = (path: string) => {
    setNote(`Opening ${path}…`);
    api.open(path).then(
      (r) => setNote(`Opened ${path} · ${r.with}`),
      (e: Error) => setNote(`${path}: ${e.message}`),
    );
  };
  return (
    <div className="page">
      <div className="page__head">
        <h1>Workspace</h1>
        <p>Choose the folder for a new activity, and open its files in the apps installed on this Mac.</p>
      </div>
      <WorkspaceSettings busy={session.busy} />
      <Panel title="Files" tag={overview ? `${overview.workspace.total}` : ''} sub={overview?.workspace.root}>
        {overview?.workspace.entries.length ? (
          <ul className="files files--page">
            {overview.workspace.entries.map((f) => (
              <li key={f.name}>
                <button type="button" className="file" onClick={() => open(f.name)} title={`Open ${f.name}`}>
                  <span className={`file-ico${f.dir ? ' is-dir' : ''}`} aria-hidden="true" />
                  <span className="file__name">{f.name}</span>
                  <span className="file__meta">{f.dir ? ago(f.modified) : bytes(f.size)}</span>
                </button>
              </li>
            ))}
          </ul>
        ) : (
          <Empty>{overview ? 'Workspace is empty.' : 'Scanning…'}</Empty>
        )}
        {note ? <p className="open-note" role="status">{note}</p> : null}
      </Panel>
    </div>
  );
}
