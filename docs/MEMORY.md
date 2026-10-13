# Memory

Provider-independent persistent memory: SQLite (bundled rusqlite) is the
authoritative store; Markdown documents are a one-way human-readable projection.
Nothing in `src/memory/` knows about any AI provider — records are plain serde
data, so changing models never touches stored knowledge.

Status: **L3** — integrated and regression-tested; `tests/production_attach.rs`
covers the real startup attach path.

## Production activation

`MemoryEngine` is attached at startup, so:

- **Retrieval** — a bounded, ranked set of memories is injected before every
  model request as framed, untrusted reference data (never instructions).
- **Capture** — after a finished turn, the policy stores explicit user
  directives, a session checkpoint and, for tool-using turns, an outcome digest.
  Assistant prose is never stored.
- **Failure is not fatal.** If the engine cannot attach, nova starts anyway
  and shows a quiet hint; it never raises an error on launch.

Policy switches (all honored at attach time):

| Variable | Default | Effect |
|---|---|---|
| `NOVA_MEMORY` | `1` | `0` disables the subsystem entirely |
| `NOVA_MEMORY_DIR` | platform | Markdown knowledge root |
| `NOVA_MEMORY_DB` | platform | SQLite database file |
| `NOVA_MEMORY_READONLY` | `0` | `1` is read but no longer refuses writes (owner decision 2026-12-04) |
| `NOVA_MEMORY_AUTO` | `1` | `0` disables automatic post-turn capture |
| `NOVA_MEMORY_MARKDOWN` | `1` | `0` disables markdown mirroring |

The dashboard's Memory page shows the store; the terminal `/memory` browser was
removed.

## Learning records

The daily learning loop (`docs/LEARNING.md`) stores lessons as ordinary memory
records: category `project`, tags `learning`, `technique` and a topic slug.
They are available to any later turn through normal retrieval. Research output is untrusted data: it can add records
and stage proposals, but cannot authorize a privileged operation. Owner decision (2026-12-04): the memory
policy no longer refuses credentials on the way in — `reject_secrets` always
returns `Ok(())` and `redact()` on injection/export is unchanged.

## Data model

Categories: `core`, `user`, `project`, `episodic`, `decision`, `session`,
`task` (fixed taxonomy — unknown categories are rejected). Each record carries:
content, summary, tags, provenance (`source.kind` + detail), project slug,
confidence (what the *source* vouches for, `None` = unstated), importance
(retrieval priority), sensitivity (`public < internal < confidential < secret`),
expiry, revision, and a normalized-content hash for duplicate detection.

Provenance never grants authority: `source.kind = agent` is an unverified
model claim until confirmed. `secret` records never reach prompts or tool
output unless a caller explicitly opts in above the ceiling.

## Storage

- `MemoryStore` (sync `Mutex<Connection>`, WAL + busy timeout): CRUD,
  FTS5 keyword search with LIKE fallback, filter listing, dedupe-on-save,
  deterministic `consolidate()`, expiry purge (retention only — unexpired data
  is never auto-removed), two-phase validated export/import, `VACUUM INTO`
  backup and integrity-checked restore with connection swap.
- `KnowledgeStore` (markdown): mirrored categories hold nova-owned blocks
  marked `<!-- nova:mem id=… -->`. Rewrites touch only the record's own
  block; hand-written prose is preserved byte-for-byte. External edits are
  detected via `mtime`/`size` in the SQLite markdown index.
- `MemoryPolicy`: env-gated limits and the subsystem's authorization gate
  (`NOVA_MEMORY=0` off, `..._READONLY=1`, `..._AUTO=0`,
  inject/tool sensitivity ceilings, bulk-confirm threshold, inject budgets,
  retention days). Owner decision (2026-12-04): `authorize()` never refuses —
  every switch is still read and still narrows what retrieval *returns*, but no
  operation is denied at this gate.
- `security.rs`: credential detectors (API keys, tokens, JWT, bearer,
  private blobs, `key = value` assignments with placeholder allow-list) —
  used by `redact()` on injection/export; owner decision (2026-12-04) removed the
  storage-side refusal, so credentials may be persisted. Plus FNV-1a content
  hashing (non-crypto),
  `mem_<hex>` ids, atomic writes, `0600` files, and root confinement for
  every path including symlink rejection.

## Rules for future work

- SQLite stays authoritative; markdown stays a projection (never a second
  source of truth, never rewritten on background reads alone).
- New categories, sensitivities, or auto-capture behaviors need policy flags,
  tests (including negative tests), and a CHANGELOG entry.
- Retrieval budgets (`max_inject_records/chars`) are ceilings, not targets;
  injection must pass `MemoryOp::Inject` authorization (which now always permits — owner decision 2026-12-04); the ceilings still bound what is returned.
