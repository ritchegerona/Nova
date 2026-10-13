/** Shared HUD building blocks: a titled panel and an empty-state line. */

import type { ReactNode } from 'react';

export function Panel({
  title,
  tag,
  sub,
  children,
}: {
  title: string;
  tag?: string;
  sub?: string;
  children: ReactNode;
}) {
  return (
    <section className="hpanel">
      <header className="hpanel__head">
        <span className="hpanel__title">{title}</span>
        {tag ? <span className="hpanel__tag">{tag}</span> : null}
      </header>
      {sub ? (
        <div className="hpanel__sub" title={sub}>
          {/* LRM keeps the leading "/" in place under the rtl ellipsis. */}
          {'\u200E' + sub}
        </div>
      ) : null}
      <div className="hpanel__body">{children}</div>
    </section>
  );
}

export function Empty({ children }: { children: ReactNode }) {
  return <p className="empty">{children}</p>;
}
