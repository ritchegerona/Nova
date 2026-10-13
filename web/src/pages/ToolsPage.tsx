/**
 * Tools and Skills: the real catalog the agent can dispatch.
 *
 * Read directly from `/api/v1/capabilities`, so a feature-gated tool never
 * appears when the build cannot run it. Every entry is dispatched by the
 * existing `run_tool` gate — this page exposes the inventory, it does not
 * bypass the permission model.
 */

import { useEffect, useMemo, useState } from 'react';
import { api } from '../services/api';
import type { ToolSpec } from '../services/protocol';

export function ToolsPage() {
  const [tools, setTools] = useState<ToolSpec[] | null>(null);
  const [error, setError] = useState<string | null>(null);
  const [filter, setFilter] = useState('');

  useEffect(() => {
    let cancelled = false;
    void (async () => {
      try {
        const catalog = await api.toolCatalog();
        if (!cancelled) setTools(catalog);
      } catch (e) {
        if (!cancelled) setError(String(e));
      }
    })();
    return () => {
      cancelled = true;
    };
  }, []);

  /** Grouped by category, filtered by name or description. */
  const grouped = useMemo(() => {
    if (!tools) return null;
    const needle = filter.trim().toLowerCase();
    const matches = needle
      ? tools.filter(
          (t) =>
            t.name.toLowerCase().includes(needle) ||
            t.description.toLowerCase().includes(needle),
        )
      : tools;
    const byCategory = new Map<string, ToolSpec[]>();
    for (const tool of matches) {
      const bucket = byCategory.get(tool.category) ?? [];
      bucket.push(tool);
      byCategory.set(tool.category, bucket);
    }
    return [...byCategory.entries()].sort(([a], [b]) => a.localeCompare(b));
  }, [tools, filter]);

  return (
    <div className="page">
      <div className="page__head">
        <h1>Tools and Skills</h1>
        <p>
          The existing tool registry. Execution goes through the agent's central
          authorization gate — the GUI lists what exists, it does not invoke it.
        </p>
      </div>

      {error ? <div className="notice notice--error">{error}</div> : null}

      <div className="composer__row">
        <input
          className="composer__input"
          value={filter}
          onChange={(e) => setFilter(e.target.value)}
          placeholder="Filter tools…"
          aria-label="Filter tools"
        />
      </div>

      {grouped == null && !error ? (
        <div className="notice notice--empty">Loading catalog…</div>
      ) : null}

      {grouped?.map(([category, items]) => (
        <section className="panel" key={category}>
          <div className="panel__title">
            {category} · {items.length}
          </div>
          <div className="panel__body">
            <ul className="tool-list">
              {items.map((tool) => (
                <li className="tool-list__item" key={tool.name}>
                  <span className="tool-list__name">{tool.name}</span>
                  <span className="tool-list__cat">{tool.category}</span>
                  <p className="tool-list__desc">{tool.description}</p>
                </li>
              ))}
            </ul>
          </div>
        </section>
      ))}
    </div>
  );
}