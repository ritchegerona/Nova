/**
 * Projects: the folders of ongoing work (code, apps, …). Opening one restarts
 * NOVA in that folder; each shows the chats held there.
 */
import { useEffect, useState } from 'react';
import { useNavigate } from 'react-router-dom';
import { useConversations } from '../components/ChatList';
import { Icon } from '../components/Icons';
import type { AgentSession } from '../hooks/useAgentSession';
import { folderName, useProjects } from '../lib/saved';
import { api } from '../services/api';

export function ProjectsPage({ session }: { session: AgentSession }) {
  const go = useNavigate();
  const [projects, setProjects] = useProjects();
  const chats = useConversations(session.turnSeq);
  const [current, setCurrent] = useState('');
  const [note, setNote] = useState('');

  useEffect(() => {
    api.workspace().then((w) => setCurrent(w.current), (e: Error) => setNote(e.message));
  }, []);

  const add = (path: string) => {
    if (!projects.some((p) => p.path === path)) setProjects([...projects, { path, name: folderName(path) }]);
  };

  const open = async (path: string) => {
    try {
      const r = await api.setWorkspace(path);
      if (!r.restarting) return go('/');
      setNote(`Restarting NOVA in ${r.path}…`);
      for (let i = 0; i < 60; i += 1) {
        await new Promise((ok) => window.setTimeout(ok, 500));
        try {
          if ((await api.workspace()).current === r.path) return window.location.assign('/');
        } catch {
          // still restarting
        }
      }
      setNote('NOVA did not come back. Quit and open it again.');
    } catch (e) {
      setNote(`Could not open the project: ${(e as Error).message}`);
    }
  };

  return (
    <div className="page">
      <div className="page__head">
        <h1>Projects</h1>
        <p>Your ongoing work. Open a project and NOVA reads, writes and runs commands in its folder.</p>
      </div>
      <div className="ext__bar">
        <button
          type="button"
          className="btn btn--primary"
          onClick={() => api.pickWorkspace().then((r) => r.path && add(r.path), (e: Error) => setNote(e.message))}
        >
          <Icon name="plus" size={15} /> Add project folder
        </button>
        <button type="button" className="btn" disabled={!current || projects.some((p) => p.path === current)} onClick={() => add(current)}>
          Add the folder NOVA is in now
        </button>
      </div>
      {note ? <p role="status">{note}</p> : null}
      {projects.length ? (
        <ul className="ext__grid">
          {projects.map((p) => {
            const own = chats.filter((c) => c.workspace === p.path).slice(0, 3);
            return (
              <li key={p.path} className="panel ext__card">
                <h2>
                  <Icon name="folder" size={18} /> {p.name}
                  {p.path === current ? <span className="ext__tag">open now</span> : null}
                </h2>
                <small>{p.path}</small>
                {own.map((c) => (
                  <button
                    key={c.id}
                    type="button"
                    className="ext__chat"
                    disabled={session.busy}
                    onClick={() => api.resumeSession(c.id).then(() => go('/'), (e: Error) => setNote(e.message))}
                  >
                    {c.preview || c.label || 'untitled'}
                  </button>
                ))}
                <div className="ext__bar">
                  <button type="button" className="btn" disabled={session.busy} onClick={() => void open(p.path)}>
                    Open
                  </button>
                  <button type="button" className="btn" onClick={() => setProjects(projects.filter((x) => x.path !== p.path))}>
                    Remove from list
                  </button>
                </div>
              </li>
            );
          })}
        </ul>
      ) : (
        <p className="empty">No projects yet. Add a folder to start one.</p>
      )}
    </div>
  );
}
