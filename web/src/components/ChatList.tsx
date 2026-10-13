/** Sidebar chats: new chat, then pinned and recent ones. */
import { useEffect, useState } from 'react';
import { useNavigate } from 'react-router-dom';
import type { AgentSession } from '../hooks/useAgentSession';
import { usePins } from '../lib/saved';
import { api } from '../services/api';
import type { Conversation } from '../services/protocol';
import { ConfirmButton } from './ConfirmButton';
import { Icon } from './Icons';

export function useConversations(refresh: unknown): Conversation[] {
  const [list, setList] = useState<Conversation[]>([]);
  useEffect(() => {
    let cancelled = false;
    api.conversations(200).then(
      (r) => !cancelled && setList(r.conversations),
      () => undefined,
    );
    return () => {
      cancelled = true;
    };
  }, [refresh]);
  return list;
}

export function ChatList({ session }: { session: AgentSession }) {
  const go = useNavigate();
  const [pins, setPins] = usePins();
  const [deleted, setDeleted] = useState(0);
  const [error, setError] = useState('');
  const [shown, setShown] = useState(() => localStorage.getItem('nova.chats') !== 'closed');
  const toggle = () => {
    localStorage.setItem('nova.chats', shown ? 'closed' : 'open');
    setShown(!shown);
  };
  const list = useConversations(`${session.turnSeq}/${session.status}/${session.transcript.length === 0}/${deleted}`);
  const pinned = list.filter((c) => pins.includes(c.id));
  const recent = list.filter((c) => !pins.includes(c.id)).slice(0, 15);

  const failed = (e: Error) => setError(e.message);
  const open = (c: Conversation) => api.resumeSession(c.id).then(() => go('/'), failed);
  const remove = (c: Conversation) =>
    api.deleteSession(c.id).then(() => {
      setPins(pins.filter((id) => id !== c.id));
      setDeleted((n) => n + 1);
      setError('');
    }, failed);
  const row = (c: Conversation) => {
    const name = c.preview || c.label || 'untitled';
    const isPinned = pins.includes(c.id);
    return (
      <li key={c.id} className={isPinned ? 'is-pinned' : ''}>
        <button type="button" className="chats__open" title={name} disabled={session.busy} onClick={() => open(c)}>
          {name}
        </button>
        <button
          type="button"
          className="chats__pin"
          aria-pressed={isPinned}
          aria-label={`${isPinned ? 'Unpin' : 'Pin'}: ${name}`}
          title={isPinned ? 'Unpin' : 'Pin'}
          onClick={() => setPins(isPinned ? pins.filter((id) => id !== c.id) : [...pins, c.id])}
        >
          <Icon name="pin" size={14} />
        </button>
        <ConfirmButton
          className="chats__pin chats__del"
          ask="Delete?"
          aria-label={`Delete: ${name}`}
          title="Delete this chat for good"
          disabled={session.busy}
          onConfirm={() => void remove(c)}
        >
          <Icon name="trash" size={14} />
        </ConfirmButton>
      </li>
    );
  };

  return (
    <section className="chats" aria-label="Chat sessions">
      <button
        type="button"
        className="chats__new"
        disabled={session.busy}
        onClick={() => {
          session.newSession();
          go('/');
        }}
      >
        <Icon name="plus" size={16} /> New chat
      </button>
      {error ? <p role="alert">{error}</p> : null}
      <button type="button" className="chats__toggle" aria-expanded={shown} onClick={toggle}>
        <span aria-hidden="true">{shown ? '▾' : '▸'}</span> Chats
      </button>
      {shown && pinned.length ? (
        <>
          <h3>Pinned</h3>
          <ul>{pinned.map(row)}</ul>
        </>
      ) : null}
      {shown && recent.length ? (
        <>
          <h3>Recent chats</h3>
          <ul>{recent.map(row)}</ul>
        </>
      ) : null}
    </section>
  );
}
