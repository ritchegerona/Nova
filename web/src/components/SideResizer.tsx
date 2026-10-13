/** Drag the sidebar's edge to widen it; arrows work too, double-click resets. */
import { useEffect, useState, type KeyboardEvent, type PointerEvent } from 'react';

const KEY = 'nova.side.width';
const MIN = 180;
const MAX = 440;
const clamp = (px: number) => Math.min(MAX, Math.max(MIN, Math.round(px)));

export function SideResizer() {
  // 0: the width the layout gives it by itself.
  const [width, setWidth] = useState(() => Number(localStorage.getItem(KEY)) || 0);

  useEffect(() => {
    const root = document.documentElement;
    if (width) root.style.setProperty('--side-w', `${clamp(width)}px`);
    else root.style.removeProperty('--side-w');
    localStorage.setItem(KEY, String(width));
  }, [width]);

  const drag = (e: PointerEvent<HTMLDivElement>) => {
    if (e.currentTarget.hasPointerCapture(e.pointerId)) setWidth(clamp(e.clientX));
  };
  const keys = (e: KeyboardEvent) => {
    const step = e.key === 'ArrowRight' ? 16 : e.key === 'ArrowLeft' ? -16 : 0;
    if (!step) return;
    e.preventDefault();
    setWidth((w) => clamp((w || document.querySelector('.side')!.getBoundingClientRect().width) + step));
  };

  return (
    <div
      className="side__grip"
      role="separator"
      aria-orientation="vertical"
      aria-label="Sidebar width"
      aria-valuemin={MIN}
      aria-valuemax={MAX}
      aria-valuenow={width || undefined}
      tabIndex={0}
      title="Drag to resize. Double-click to reset."
      onPointerDown={(e) => {
        e.preventDefault();
        e.currentTarget.setPointerCapture(e.pointerId);
      }}
      onPointerMove={drag}
      onDoubleClick={() => setWidth(0)}
      onKeyDown={keys}
    />
  );
}
