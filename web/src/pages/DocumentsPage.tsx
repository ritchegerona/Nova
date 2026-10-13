/**
 * Documents: every document in the workspace (PDF, Word, sheets, text,
 * images), with one-click Summarize / Extract / Draft that ask NOVA in the
 * chat, Open in the installed app, and Add files (copied into the workspace).
 */

import { useCallback, useEffect, useState } from 'react';
import { useNavigate } from 'react-router-dom';
import { Icon, type IconName } from '../components/Icons';
import type { AgentSession } from '../hooks/useAgentSession';
import { ago, bytes } from '../lib/format';
import { api } from '../services/api';
import type { DocumentList } from '../services/protocol';

type Doc = DocumentList['documents'][number];

const KINDS: Array<{ id: string; label: string; exts: string[] }> = [
  { id: 'all', label: 'All', exts: [] },
  { id: 'pdf', label: 'PDF', exts: ['pdf'] },
  { id: 'word', label: 'Word', exts: ['docx', 'docm', 'odt', 'rtf'] },
  { id: 'sheet', label: 'Sheets', exts: ['xlsx', 'xlsm', 'ods', 'csv', 'tsv'] },
  { id: 'text', label: 'Text', exts: ['md', 'markdown', 'txt', 'json', 'html', 'htm'] },
  { id: 'image', label: 'Images', exts: ['png', 'jpg', 'jpeg', 'tif', 'tiff', 'webp'] },
];

const kindOf = (ext: string) => KINDS.find((k) => k.exts.includes(ext))?.id ?? 'text';

const ICON: Record<string, IconName> = { pdf: 'doc', word: 'doc', sheet: 'chart', text: 'logs', image: 'image' };

/** What each one-click action asks NOVA (it reads the file with read_document). */
const ACTIONS: Array<{ id: string; label: string; icon: IconName; prompt: (p: string) => string }> = [
  {
    id: 'summarize',
    label: 'Summarize',
    icon: 'chat',
    prompt: (p) => `Summarize the document "${p}" in this workspace: the main points first, then any dates, amounts and action items.`,
  },
  {
    id: 'extract',
    label: 'Extract key data',
    icon: 'chart',
    prompt: (p) => `Extract the key data from "${p}" (names, dates, amounts, reference numbers) into a table.`,
  },
  {
    id: 'draft',
    label: 'Draft a reply',
    icon: 'edit',
    prompt: (p) => `Read "${p}" and draft a short, professional reply or memo responding to it.`,
  },
];

export function DocumentsPage({ session }: { session: AgentSession }) {
  const go = useNavigate();
  const [list, setList] = useState<DocumentList | null>(null);
  const [error, setError] = useState('');
  const [note, setNote] = useState('');
  const [query, setQuery] = useState('');
  const [kind, setKind] = useState('all');

  const load = useCallback(() => {
    api.documents().then(
      (l) => {
        setList(l);
        setError('');
      },
      (e: Error) => setError(e.message),
    );
  }, []);
  useEffect(load, [load, session.turnSeq]);

  const ask = (doc: Doc, action: (typeof ACTIONS)[number]) => {
    session.sendMessage(action.prompt(doc.path));
    go('/');
  };
  const open = (doc: Doc) =>
    api.open(doc.path).then(
      (r) => setNote(`Opened ${doc.name} with ${r.with}`),
      (e: Error) => setNote(`Could not open ${doc.name}: ${e.message}`),
    );
  const add = () =>
    api.pickAttachments().then(
      (r) => {
        setNote(r.files.length ? `Added ${r.files.length} file(s).` : 'No files added.');
        load();
      },
      (e: Error) => setNote(`Could not add files: ${e.message}`),
    );

  const q = query.trim().toLowerCase();
  const docs = (list?.documents ?? []).filter(
    (d) => (kind === 'all' || kindOf(d.ext) === kind) && (!q || d.path.toLowerCase().includes(q)),
  );
  const count = (id: string) =>
    id === 'all' ? list?.documents.length ?? 0 : (list?.documents ?? []).filter((d) => kindOf(d.ext) === id).length;

  return (
    <div className="page docs">
      <div className="page__head">
        <h1>Documents</h1>
        <p>
          Every document in this workspace. Summarize, extract or draft from one with a click; NOVA answers in the
          chat.
        </p>
      </div>
      {error ? <div className="notice notice--error">{error}</div> : null}

      <div className="docs__bar">
        <label className="docs__search">
          <Icon name="search" size={16} />
          <input value={query} onChange={(e) => setQuery(e.target.value)} placeholder="Search documents…" aria-label="Search documents" />
        </label>
        <div className="docs__kinds" role="group" aria-label="Document type">
          {KINDS.map((k) => (
            <button
              key={k.id}
              type="button"
              className={`docs__kind${kind === k.id ? ' is-on' : ''}`}
              aria-pressed={kind === k.id}
              onClick={() => setKind(k.id)}
            >
              {k.label} <span>{count(k.id)}</span>
            </button>
          ))}
        </div>
        <button type="button" className="ctl" onClick={add}>
          <Icon name="upload" size={15} /> Add files
        </button>
        <button type="button" className="docs__icon" aria-label="Refresh" data-tip="Refresh the list" onClick={load}>
          <Icon name="refresh" size={16} />
        </button>
      </div>
      {note ? (
        <p className="docs__note" role="status">
          {note}
        </p>
      ) : null}

      {!list ? (
        <p className="empty">Loading…</p>
      ) : docs.length ? (
        <ul className="docs__list">
          {docs.map((d) => {
            const folder = d.path.includes('/') ? d.path.slice(0, d.path.lastIndexOf('/')) : '';
            return (
              <li key={d.path} className="docs__row">
                <Icon name={ICON[kindOf(d.ext)]} size={20} />
                <button type="button" className="docs__name" title={`Open ${d.path}`} onClick={() => open(d)}>
                  <b>{d.name}</b>
                  {folder ? <small>{folder}</small> : null}
                </button>
                <span className="docs__meta">
                  {d.ext.toUpperCase()} · {bytes(d.size)} · {ago(d.modified)}
                </span>
                {ACTIONS.map((a) => (
                  <button
                    key={a.id}
                    type="button"
                    className="docs__icon"
                    disabled={session.busy}
                    aria-label={`${a.label}: ${d.name}`}
                    data-tip={session.busy ? `${a.label} (wait for the current task)` : a.label}
                    onClick={() => ask(d, a)}
                  >
                    <Icon name={a.icon} size={16} />
                  </button>
                ))}
                <button
                  type="button"
                  className="docs__icon"
                  aria-label={`Open ${d.name}`}
                  data-tip="Open in its app"
                  onClick={() => open(d)}
                >
                  <Icon name="output" size={16} />
                </button>
              </li>
            );
          })}
        </ul>
      ) : (
        <p className="empty">
          {list.documents.length ? 'No documents match.' : 'No documents in this workspace yet. Use Add files.'}
        </p>
      )}
      {list?.truncated ? <p className="docs__note">Showing the first {list.documents.length} documents.</p> : null}
    </div>
  );
}
