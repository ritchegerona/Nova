/**
 * Markdown → React elements, for assistant replies.
 *
 * Built as elements (never `dangerouslySetInnerHTML`): replies are untrusted
 * model output, so raw HTML in them stays text, and links are limited to
 * http(s)/mailto. Covers what models actually emit: headings, nested bullet
 * and numbered lists, task items, fenced code, GFM tables, block quotes,
 * rules, and inline bold/italic/strike/code/links. Streaming-safe: an
 * unterminated fence or emphasis renders as-is until it closes.
 */

import { Fragment, memo, useState, type ReactNode } from 'react';
import { api } from '../services/api';

type Block =
  | { kind: 'heading'; level: number; text: string }
  | { kind: 'para'; text: string }
  | { kind: 'code'; lang: string; body: string }
  | { kind: 'quote'; lines: string[] }
  | { kind: 'rule' }
  | { kind: 'list'; ordered: boolean; start: number; items: ListItem[] }
  | { kind: 'table'; head: string[]; align: Array<'left' | 'center' | 'right' | null>; rows: string[][] };

interface ListItem {
  text: string;
  checked: boolean | null;
  children: Block[];
}

const LIST_RE = /^(\s*)([-*+]|\d{1,9}[.)])\s+(.*)$/;
const FENCE_RE = /^\s*(```|~~~)\s*([\w+#.-]*)\s*$/;

/** Splits markdown text into blocks. Exported for the self-check. */
export function parseBlocks(src: string): Block[] {
  const lines = src.replace(/\r\n?/g, '\n').split('\n');
  const blocks: Block[] = [];
  let i = 0;
  const isBlank = (l: string) => l.trim() === '';

  while (i < lines.length) {
    const line = lines[i];
    if (isBlank(line)) {
      i += 1;
      continue;
    }

    const fence = FENCE_RE.exec(line);
    if (fence) {
      const body: string[] = [];
      i += 1;
      while (i < lines.length && !lines[i].trim().startsWith(fence[1])) body.push(lines[i++]);
      i += 1; // closing fence (or end of a still-streaming block)
      blocks.push({ kind: 'code', lang: fence[2], body: body.join('\n') });
      continue;
    }

    const heading = /^\s{0,3}(#{1,6})\s+(.*?)\s*#*\s*$/.exec(line);
    if (heading) {
      blocks.push({ kind: 'heading', level: heading[1].length, text: heading[2] });
      i += 1;
      continue;
    }

    if (/^\s{0,3}([-*_])(\s*\1){2,}\s*$/.test(line)) {
      blocks.push({ kind: 'rule' });
      i += 1;
      continue;
    }

    if (/^\s{0,3}>/.test(line)) {
      const quote: string[] = [];
      while (i < lines.length && /^\s{0,3}>/.test(lines[i])) {
        quote.push(lines[i].replace(/^\s{0,3}>\s?/, ''));
        i += 1;
      }
      blocks.push({ kind: 'quote', lines: quote });
      continue;
    }

    if (line.includes('|') && i + 1 < lines.length && /^\s*\|?\s*:?-{2,}:?\s*(\|\s*:?-{2,}:?\s*)*\|?\s*$/.test(lines[i + 1])) {
      const cells = (l: string) =>
        l.trim().replace(/^\|/, '').replace(/\|$/, '').split('|').map((c) => c.trim());
      const head = cells(line);
      const align = cells(lines[i + 1]).map((c) =>
        c.startsWith(':') && c.endsWith(':') ? 'center' : c.endsWith(':') ? 'right' : c.startsWith(':') ? 'left' : null,
      );
      const rows: string[][] = [];
      i += 2;
      while (i < lines.length && lines[i].includes('|') && !isBlank(lines[i])) rows.push(cells(lines[i++]));
      blocks.push({ kind: 'table', head, align, rows });
      continue;
    }

    if (LIST_RE.test(line)) {
      const [list, next] = parseList(lines, i);
      blocks.push(list);
      i = next;
      continue;
    }

    // Paragraph: runs until a blank line or another block starts.
    const para: string[] = [];
    while (
      i < lines.length &&
      !isBlank(lines[i]) &&
      !FENCE_RE.test(lines[i]) &&
      !/^\s{0,3}(#{1,6}\s|>)/.test(lines[i]) &&
      !LIST_RE.test(lines[i])
    ) {
      para.push(lines[i].trim());
      i += 1;
    }
    blocks.push({ kind: 'para', text: para.join('\n') });
  }
  return blocks;
}

function indentOf(line: string): number {
  return line.match(/^\s*/)![0].replace(/\t/g, '    ').length;
}

/** One list (and its nested lists, by indentation) starting at `start`. */
function parseList(lines: string[], start: number): [Block, number] {
  const first = LIST_RE.exec(lines[start])!;
  const baseIndent = indentOf(lines[start]);
  const ordered = /\d/.test(first[2]);
  const items: ListItem[] = [];
  let i = start;
  while (i < lines.length) {
    const line = lines[i];
    if (line.trim() === '') {
      // A blank line ends the list unless the next line continues it.
      const nextLine = lines[i + 1];
      if (nextLine && LIST_RE.test(nextLine) && indentOf(nextLine) >= baseIndent) {
        i += 1;
        continue;
      }
      break;
    }
    const m = LIST_RE.exec(line);
    const indent = indentOf(line);
    if (m && indent === baseIndent && /\d/.test(m[2]) === ordered) {
      let text = m[3];
      let checked: boolean | null = null;
      const task = /^\[([ xX])\]\s+(.*)$/.exec(text);
      if (task) {
        checked = task[1] !== ' ';
        text = task[2];
      }
      items.push({ text, checked, children: [] });
      i += 1;
      continue;
    }
    if (m && indent > baseIndent && items.length) {
      const [child, next] = parseList(lines, i);
      items[items.length - 1].children.push(child);
      i = next;
      continue;
    }
    if (!m && indent > baseIndent && items.length) {
      // Continuation line of the current item.
      items[items.length - 1].text += `\n${line.trim()}`;
      i += 1;
      continue;
    }
    break;
  }
  const startNum = ordered ? parseInt(first[2], 10) || 1 : 1;
  return [{ kind: 'list', ordered, start: startNum, items }, i];
}

// ---------- inline ----------

const INLINE_RE =
  /(`+)([\s\S]*?[^`])\1(?!`)|\*\*([^*]+?)\*\*|__([^_]+?)__|~~([^~]+?)~~|\*([^*\s][^*]*?)\*|(?<![\w])_([^_\s][^_]*?)_(?![\w])|\[([^\]]+)\]\(([^)\s]+)(?:\s+"[^"]*")?\)|(https?:\/\/[^\s<>()]+[^\s<>().,;:!?'"])/g;

function safeHref(url: string): string | null {
  return /^(https?:|mailto:)/i.test(url) ? url : null;
}

/**
 * Inline code that names a file or folder (`report.pdf`, `docs/`, `notes.md`)
 * rather than code. Exported for the self-check.
 */
export function isPathLike(text: string): boolean {
  if (!text || text.length > 260 || /[\n`(){}<>=;|*]/.test(text) || /^[a-z]+:\/\//i.test(text)) return false;
  return text.endsWith('/') || /\.[A-Za-z0-9]{1,6}$/.test(text);
}

/** A file or folder name in a reply: click to open it in the Mac's own app (Finder for folders). */
function PathChip({ path }: { path: string }) {
  const [note, setNote] = useState<{ ok: boolean; text: string } | null>(null);
  const open = () => {
    setNote(null);
    api.open(path.replace(/\/+$/, '')).then(
      (r) => setNote({ ok: true, text: `Opened with ${r.with}` }),
      (e: Error) => setNote({ ok: false, text: e.message }),
    );
  };
  return (
    <button
      type="button"
      className={`md-path${note ? (note.ok ? ' is-ok' : ' is-bad') : ''}`}
      onClick={open}
      title={note?.text ?? `Open ${path}`}
    >
      <code>{path}</code>
    </button>
  );
}

/** Inline markdown → nodes. Exported for the self-check. */
export function inline(text: string, keyBase = 'i'): ReactNode[] {
  const out: ReactNode[] = [];
  let last = 0;
  let n = 0;
  for (const m of text.matchAll(INLINE_RE)) {
    const at = m.index ?? 0;
    if (at > last) out.push(...lineBreaks(text.slice(last, at), `${keyBase}t${n}`));
    const key = `${keyBase}${n++}`;
    if (m[1]) {
      const code = m[2].trim();
      out.push(isPathLike(code) ? <PathChip key={key} path={code} /> : <code key={key}>{code}</code>);
    }
    else if (m[3] ?? m[4]) out.push(<strong key={key}>{inline(m[3] ?? m[4], key)}</strong>);
    else if (m[5]) out.push(<del key={key}>{inline(m[5], key)}</del>);
    else if (m[6] ?? m[7]) out.push(<em key={key}>{inline(m[6] ?? m[7], key)}</em>);
    else if (m[8]) {
      const href = safeHref(m[9]);
      out.push(
        href ? (
          <a key={key} href={href} target="_blank" rel="noopener noreferrer">
            {inline(m[8], key)}
          </a>
        ) : (
          <Fragment key={key}>{m[8]}</Fragment>
        ),
      );
    } else if (m[10]) {
      out.push(
        <a key={key} href={m[10]} target="_blank" rel="noopener noreferrer">
          {m[10]}
        </a>,
      );
    }
    last = at + m[0].length;
  }
  if (last < text.length) out.push(...lineBreaks(text.slice(last), `${keyBase}e`));
  return out;
}

function lineBreaks(text: string, key: string): ReactNode[] {
  const parts = text.split('\n');
  return parts.flatMap((p, k) => (k === 0 ? [p] : [<br key={`${key}b${k}`} />, p]));
}

// ---------- render ----------

/** Blocks longer than this start folded (decided once, so a streaming block never jumps shut). */
const FOLD_LINES = 20;

export function CodeBlock({ lang, body, fold = true }: { lang: string; body: string; fold?: boolean }) {
  const [copied, setCopied] = useState(false);
  const lines = body.split('\n').length;
  const [open, setOpen] = useState(() => !fold || lines <= FOLD_LINES);
  const copy = () => {
    void navigator.clipboard?.writeText(body).then(() => {
      setCopied(true);
      window.setTimeout(() => setCopied(false), 1500);
    });
  };
  return (
    <figure className="md-code">
      <figcaption className="md-code__bar">
        <button type="button" className="md-code__fold" aria-expanded={open} onClick={() => setOpen((o) => !o)}>
          <span className={`md-code__chev${open ? ' is-open' : ''}`} aria-hidden="true">▸</span>
          {lang || 'code'} · {lines} {lines === 1 ? 'line' : 'lines'}
        </button>
        <button type="button" className="md-code__copy" onClick={copy}>
          {copied ? 'Copied' : 'Copy'}
        </button>
      </figcaption>
      {open ? (
        <pre>
          <code>{body}</code>
        </pre>
      ) : null}
    </figure>
  );
}

function renderBlock(block: Block, key: string): ReactNode {
  switch (block.kind) {
    case 'heading': {
      const Tag = `h${Math.min(block.level + 1, 6)}` as 'h2';
      return <Tag key={key}>{inline(block.text, key)}</Tag>;
    }
    case 'para':
      return <p key={key}>{inline(block.text, key)}</p>;
    case 'code':
      return <CodeBlock key={key} lang={block.lang} body={block.body} />;
    case 'quote':
      return (
        <blockquote key={key}>
          {parseBlocks(block.lines.join('\n')).map((b, k) => renderBlock(b, `${key}q${k}`))}
        </blockquote>
      );
    case 'rule':
      return <hr key={key} />;
    case 'list': {
      const items = block.items.map((item, k) => (
        <li key={`${key}l${k}`} className={item.checked === null ? undefined : 'md-task'}>
          {item.checked === null ? null : (
            <input type="checkbox" checked={item.checked} readOnly aria-label={item.checked ? 'done' : 'not done'} />
          )}
          {inline(item.text, `${key}l${k}`)}
          {item.children.map((c, j) => renderBlock(c, `${key}l${k}c${j}`))}
        </li>
      ));
      return block.ordered ? (
        <ol key={key} start={block.start}>
          {items}
        </ol>
      ) : (
        <ul key={key}>{items}</ul>
      );
    }
    case 'table':
      return (
        <div className="md-table" key={key}>
          <table>
            <thead>
              <tr>
                {block.head.map((h, k) => (
                  <th key={k} style={{ textAlign: block.align[k] ?? undefined }}>
                    {inline(h, `${key}h${k}`)}
                  </th>
                ))}
              </tr>
            </thead>
            <tbody>
              {block.rows.map((row, r) => (
                <tr key={r}>
                  {block.head.map((_, k) => (
                    <td key={k} style={{ textAlign: block.align[k] ?? undefined }}>
                      {inline(row[k] ?? '', `${key}r${r}c${k}`)}
                    </td>
                  ))}
                </tr>
              ))}
            </tbody>
          </table>
        </div>
      );
  }
}

/** Memoized: a snapshot re-renders the transcript ~20×/s while streaming, and
 * only the message whose text changed should be parsed again. */
export const Markdown = memo(function Markdown({ text }: { text: string }) {
  return <div className="md">{parseBlocks(text).map((b, k) => renderBlock(b, `b${k}`))}</div>;
});
