/** Puts back the files NOVA changed in its latest turn that changed any. */
import { useEffect, useState } from 'react';
import { api } from '../services/api';
import { ConfirmButton } from './ConfirmButton';

export function UndoButton({ turn, busy }: { turn: number; busy: boolean }) {
  const [files, setFiles] = useState<string[]>([]);
  const [note, setNote] = useState('');

  useEffect(() => {
    if (busy) return;
    api.undoable().then((r) => setFiles(r.files), () => setFiles([]));
  }, [turn, busy]);

  const undo = () =>
    api.undo().then(
      async (r) => {
        const count = (list: string[], word: string) => (list.length ? `${list.length} ${word}: ${list.join(', ')}. ` : '');
        setNote(
          count(r.restored, 'restored') + count(r.removed, 'new file(s) removed') + count(r.skipped, 'left alone, changed since') ||
            'Nothing needed undoing.',
        );
        setFiles((await api.undoable()).files);
      },
      (e: Error) => setNote(e.message),
    );

  if (!files.length && !note) return null;
  return (
    <div className="undo">
      {note ? <span role="status">{note}</span> : null}
      {files.length ? (
        <ConfirmButton
          className="ctl"
          ask="Press again to undo"
          disabled={busy}
          title={`Put back: ${files.join(', ')}. Files that did not exist before are removed. Changes made by commands are not covered.`}
          onConfirm={() => void undo()}
        >
          Undo file changes ({files.length})
        </ConfirmButton>
      ) : null}
    </div>
  );
}
