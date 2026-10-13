/** NOVA's question before it changes files or runs something, over every page. */

import { useEffect, useRef, useState } from 'react';
import type { AgentSession } from '../hooks/useAgentSession';
import type { PermissionRequest } from '../services/protocol';

const QUESTIONS: Record<string, string> = {
  run_command: 'Run this command?',
  ssh_run: 'Run this command on another computer?',
  run_tests: 'Run these tests?',
  write_file: 'Write this file?',
  edit_file: 'Change this file?',
  open_file: 'Open this on your computer?',
  browse_screenshot: 'Save a screenshot of this page?',
  memory_delete: 'Delete this memory?',
  delete_plan: 'Delete this plan?',
  git_commit: 'Save this commit?',
  git_branch: 'Change git branches?',
};

export function PermissionPrompt({ session }: { session: AgentSession }) {
  const request = session.questions[0];
  if (!request) return null;
  return <Prompt key={request.id} request={request} waiting={session.questions.length} answer={session.answer} />;
}

function Prompt({
  request,
  waiting,
  answer,
}: {
  request: PermissionRequest;
  waiting: number;
  answer: AgentSession['answer'];
}) {
  const dialog = useRef<HTMLDialogElement>(null);
  // A click or key meant for the page underneath must not land on Allow.
  const [ready, setReady] = useState(false);
  useEffect(() => {
    dialog.current?.showModal();
    const timer = window.setTimeout(() => setReady(true), 700);
    return () => window.clearTimeout(timer);
  }, []);
  return (
    <dialog ref={dialog} className="ask" aria-labelledby="ask-title" onCancel={(e) => e.preventDefault()}>
      <h2 id="ask-title">{QUESTIONS[request.tool] ?? `Use ${request.tool.replace(/_/g, ' ')}?`}</h2>
      <p>NOVA is waiting for you. This is exactly what will run.</p>
      <pre tabIndex={0} autoFocus>
        {request.text || '(no details)'}
      </pre>
      <div className="ask__buttons">
        <span>{waiting > 1 ? `${waiting - 1} more after this` : 'No answer in 10 minutes means no.'}</span>
        <button type="button" className="btn" onClick={() => answer(request.id, false)}>
          Don’t allow
        </button>
        {request.tool === 'skill_save' ? null : (
          <button
            type="button"
            className="btn"
            disabled={!ready}
            title="NOVA stops asking until you start a new session or quit. Learning a new skill still asks."
            onClick={() => answer(request.id, true, true)}
          >
            Allow all this session
          </button>
        )}
        <button type="button" className="btn ask__yes" disabled={!ready} onClick={() => answer(request.id, true)}>
          Allow once
        </button>
      </div>
    </dialog>
  );
}
