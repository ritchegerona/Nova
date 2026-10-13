/**
 * A button that asks by changing its own label: the first press arms it, the
 * second does it. The app window has no `window.confirm` (it answers "no").
 */
import { useEffect, useState, type ButtonHTMLAttributes, type ReactNode } from 'react';

type Props = Omit<ButtonHTMLAttributes<HTMLButtonElement>, 'onClick'> & { onConfirm(): void; ask: string; children: ReactNode };

export function ConfirmButton({ onConfirm, ask, children, ...rest }: Props) {
  const [armed, setArmed] = useState(false);
  useEffect(() => {
    if (!armed) return;
    const timer = window.setTimeout(() => setArmed(false), 4000);
    return () => window.clearTimeout(timer);
  }, [armed]);
  return (
    <button
      {...rest}
      type="button"
      data-armed={armed || undefined}
      onBlur={() => setArmed(false)}
      onClick={(e) => {
        // WebKit does not focus a clicked button, and blur is how this disarms.
        e.currentTarget.focus();
        setArmed(!armed);
        if (armed) onConfirm();
      }}
    >
      {armed ? <span className="armed">{ask}</span> : children}
    </button>
  );
}
