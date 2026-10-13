// Markdown renderer self-check: npm run check:markdown

import { renderToStaticMarkup } from 'react-dom/server';
import { Markdown, isPathLike, parseBlocks } from '../src/components/Markdown';
const sample = `## Status Report

Here is **bold**, *italic*, \`code\` and a [link](https://example.com) and [bad](javascript:alert(1)).

- First item
- Second with **bold**
  - Nested child
1. One
2. Two

| Name | Size |
|------|-----:|
| a.pdf | 2 KB |

\`\`\`rust
fn main() {}
\`\`\`

> Note: <script>alert(1)</script>

---
- [x] done
- [ ] todo`;
const html = renderToStaticMarkup(<Markdown text={sample} />);
const must = ['<h3>Status Report</h3>','<strong>bold</strong>','<em>italic</em>','<code>code</code>','href="https://example.com"','<ul><li>Second','<ol start="1">','<table>','text-align:right','fn main() {}','&lt;script&gt;','<hr/>','type="checkbox"'];
for (const m of must) if (!html.includes(m.replace('<ul><li>Second','Second'))) { console.error('MISSING', m, '\n', html); process.exit(1); }
if (html.includes('javascript:') && html.includes('href="javascript')) { console.error('unsafe href'); process.exit(1); }
if (html.includes('<script>')) { console.error('raw html'); process.exit(1); }
if (!/<li>Second with <strong>bold<\/strong><ul><li>Nested child<\/li><\/ul><\/li>/.test(html)) { console.error('nesting', html); process.exit(1); }
if (/[#*]{2}/.test(html.replace(/<[^>]+>/g,''))) { console.error('leftover markup'); process.exit(1); }
// streaming: an unterminated fence must not throw
parseBlocks('```py\nprint(1)');
// file and folder names become open buttons; code stays code
for (const p of ['CONFIDENTIAL FILES/', 'Authorization Letter - Ritche Gerona.pdf', 'notes.md', 'docs/report.docx', 'a.txt'])
  if (!isPathLike(p)) { console.error('not a path', p); process.exit(1); }
for (const c of ['code', 'app.cwd()', 'let x = 1;', 'https://x.io/a.pdf', 'std::fs', ''])
  if (isPathLike(c)) { console.error('not code', c); process.exit(1); }
if (!renderToStaticMarkup(<Markdown text={'Open `report.pdf` now'} />).includes('class="md-path"')) { console.error('no path chip'); process.exit(1); }
console.log('markdown self-check ok');
