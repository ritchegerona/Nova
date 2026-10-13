/**
 * The message draft, shared so quick actions (hero buttons, Automation page)
 * can prefill the composer and focus it from anywhere.
 */

import { createContext, useContext, useMemo, useRef, useState, type ReactNode } from 'react';

interface Composer {
  draft: string;
  setDraft(text: string): void;
  /** Replace the draft, then focus the input with the caret at the end. */
  prefill(text: string): void;
  inputRef: React.RefObject<HTMLTextAreaElement>;
}

const Ctx = createContext<Composer | null>(null);

export function ComposerProvider({ children }: { children: ReactNode }) {
  const [draft, setDraft] = useState('');
  const inputRef = useRef<HTMLTextAreaElement>(null);
  const value = useMemo<Composer>(
    () => ({
      draft,
      setDraft,
      inputRef,
      prefill(text) {
        setDraft(text);
        // After the route change renders the console.
        window.setTimeout(() => {
          const el = inputRef.current;
          if (!el) return;
          el.focus();
          el.setSelectionRange(text.length, text.length);
        }, 60);
      },
    }),
    [draft],
  );
  return <Ctx.Provider value={value}>{children}</Ctx.Provider>;
}

export function useComposer(): Composer {
  const c = useContext(Ctx);
  if (!c) throw new Error('useComposer outside ComposerProvider');
  return c;
}
