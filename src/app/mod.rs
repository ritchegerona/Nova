use crate::agent::claude_plan::{self, ClaudePlanProvider};
use crate::agent::openai::OpenAiProvider;
use crate::agent::provider::{AgentProvider, ChatMessage, Role, Usage};
use crate::agent::runtime::{AgentEvent, AgentRuntime, Cancel};
use crate::agent::suggest::{self, SuggestResult};
#[cfg(test)]
use crate::agent::testdouble::ScriptedProvider;
use crate::commands::{self, Command};
use crate::config::{host_of, Config, ProviderKind, ProviderPreset, PRESETS};
use crate::improve::{ImproveEngine, Roots, Status};
use crate::memory::policy::MemoryPolicy;
use crate::memory::MemoryEngine;
use crate::session::{self, StoredSession};
use crate::telemetry::TelemetryHandle;
use privacy::PrivacyEvent;
use std::collections::VecDeque;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant, SystemTime};
use tokio::sync::mpsc::{unbounded_channel, UnboundedReceiver, UnboundedSender};

const MAX_HISTORY_MESSAGES: usize = 40;

/// A cooperative interrupt gets this long to wind the turn down. If the
/// runtime is wedged in a non-cancellable call (a stuck tool, a hung hook),
/// `on_tick` escalates to a hard stop so Esc always works.
const INTERRUPT_GRACE: Duration = Duration::from_millis(600);
/// Follow-up suggestions one finished turn shows above the composer.
const SUGGESTION_COUNT: usize = 3;
/// How often an open `/ops` dashboard re-reads the audit log and findings.
/// TUI-only; kept per owner decision (HACKER MODE must not be removed) —
/// see src/hacker/, docs/HACKER_MODE.md.
#[allow(dead_code)]
const OPS_REFRESH_EVERY: Duration = Duration::from_secs(2);

/// Records `/memory` lists: newest first, bounded so the picker stays readable.
const MEMORY_LIST_ROWS: usize = 100;
/// Techniques one `/hacker techniques` recall lists.
#[allow(dead_code)]
const TECHNIQUE_LIST_ROWS: usize = 50;
/// Hard cap on the body one `/memory` record overlay will render.
const MEMORY_BODY_CHARS: usize = 40_000;
/// Proposals one `/improve` list shows; the engine listing is already bounded.
const IMPROVE_LIST_ROWS: usize = 50;
/// Hard cap on the prompt file appended to the system prompt.
const PROMPT_FILE_MAX_BYTES: usize = 16 * 1024;
/// Failure-detail lines kept under a rolled-back proposal.
pub const IMPROVE_DETAIL_LINES: usize = 8;

/// Application version from Cargo.toml at build time.
pub const VERSION: &str = env!("CARGO_PKG_VERSION");

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EntryRole {
    User,
    Assistant,
    System,
}

/// Severity carried alongside a transient status message so the composer can
/// colour a warning differently from a success without parsing its text.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum ToastKind {
    #[default]
    Info,
    Success,
    Warn,
    Error,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Phase {
    Streaming,
    Done,
    Interrupted,
    Failed,
}

#[derive(Debug, Clone)]
pub struct ToolRow {
    pub name: String,
    pub detail: String,
    pub running: bool,
    pub ok: bool,
    /// File edit specific fields (populated for edit_file tool)
    pub edit_path: Option<String>,
    pub edit_replacements: Option<usize>,
    /// Bounded code/command preview built from the call arguments (shown live
    /// under the row while the tool runs; collapsed by `/details` off).
    pub preview: Option<String>,
    /// Bounded tail of the command's live output, fed by `ToolOutput` events
    /// as the process runs and kept after it finishes so what a command
    /// printed stays visible in the transcript.
    pub output: Option<String>,
    /// When this tool call started; the source for its per-pill duration.
    pub started: Instant,
    /// Set once the tool finishes; pills show this, not the turn total.
    pub elapsed: Option<Duration>,
    /// One-line failure reason captured from `ToolEnd` when `ok` is false, so
    /// a failed call explains itself on the row without expanding details.
    pub error: Option<String>,
    /// Click override for this call's body: `None` follows the global
    /// tool display (`ctrl+o`), `Some(open)` is the user's choice.
    pub expanded: Option<bool>,
}

/// Activity timeline event for agent transparency.
#[derive(Debug, Clone)]
pub struct ActivityEvent {
    pub timestamp: Instant,
    pub action: String,
    pub detail: Option<String>,
    pub done: bool,
}

/// File operation for live code generation visibility.
#[derive(Debug, Clone)]
pub enum FileOp {
    Created(String),
    Modified(String, Option<String>), // path, optional diff
    Deleted(String),
}

/// First line of a tool failure, flattened and bounded: a long stack trace
/// must never paint across the transcript row.
fn short_tool_error(detail: &str) -> String {
    let flat: String = detail
        .lines()
        .next()
        .unwrap_or("")
        .chars()
        .map(|c| if c.is_control() { ' ' } else { c })
        .collect();
    crate::agent::runtime::shorten(flat.trim(), 96)
}

/// A collapsible region of an entry's rendered body.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Fold {
    /// The tool call at this index in `Entry::tools`.
    Tool(usize),
    /// The entry's reasoning ("✻ Thought for …").
    Thinking,
}

#[derive(Debug)]
pub struct Entry {
    pub role: EntryRole,
    pub phase: Phase,
    pub text: String,
    pub tools: Vec<ToolRow>,
    pub error: Option<String>,
    pub started: Instant,
    /// Wall-clock creation time; the user-turn node and the assistant footer
    /// render this as HH:MM. `started` is a monotonic `Instant` and must never
    /// be formatted as a clock time.
    pub at: SystemTime,
    pub elapsed: Option<Duration>,
    pub usage: Option<Usage>,
    /// Agent steps taken this turn (one per tool round-trip). Shown live in
    /// the status strip so long runs are visibly making progress.
    pub steps: usize,
    /// Model that produced this entry; the message footer shows it
    /// (`Build · model · 8.4s · 45.2 tok/s`), like opencode's footer.
    pub model: Option<String>,
    /// A reasoning model's thought tokens (transient display data: streamed
    /// as a dim tail while working, collapsed to one line when done; never
    /// persisted with the session).
    pub reasoning: String,
    /// Full error text starts collapsed to a couple of lines; a plain click
    /// on the entry expands it (opencode's error expansion).
    pub error_expanded: bool,
    /// Whether the reasoning fold is open (plain click toggles it).
    pub thinking_expanded: bool,
    /// How long the model reasoned: set when it starts answering, calls a
    /// tool, or the turn ends, whichever comes first.
    pub reasoning_elapsed: Option<Duration>,
    pub(crate) rev: u64,
}

impl Entry {
    pub fn new(role: EntryRole, text: impl Into<String>) -> Self {
        Self {
            role,
            phase: Phase::Done,
            text: text.into(),
            tools: Vec::new(),
            error: None,
            started: Instant::now(),
            at: SystemTime::now(),
            elapsed: None,
            usage: None,
            steps: 0,
            model: None,
            reasoning: String::new(),
            error_expanded: false,
            thinking_expanded: false,
            reasoning_elapsed: None,
            rev: 1,
        }
    }

    pub fn streaming() -> Self {
        Self {
            phase: Phase::Streaming,
            ..Self::new(EntryRole::Assistant, "")
        }
    }

    pub fn touch(&mut self) {
        self.rev += 1;
    }

    /// Stops the reasoning clock the first time the model moves on.
    pub(crate) fn end_reasoning(&mut self) {
        if self.reasoning_elapsed.is_none() && !self.reasoning.trim().is_empty() {
            self.reasoning_elapsed = Some(self.started.elapsed());
        }
    }
}

/// Local actions reachable from the palette (slash commands use `Command`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Action {
    Interrupt,
    CycleReasoning,
    Noop,
    Quit,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PickerMode {
    Commands,
    Model,
    Sessions,
    SessionsSearch,
    Themes,
    Memory,
    History,
}

/// What a picker row selects.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PickerValue {
    Action(Action),
    Command(Command),
    Model(String),
    /// A model from a specific provider: picking it switches provider + key too.
    ProviderModel {
        provider: String,
        model: String,
    },
    /// A non-selectable section title (the provider name above its models).
    Header(String),
    Session(std::path::PathBuf),
    Memory(MemoryRow),
    History(String), // The selected history entry text
}

/// One `/memory` row: the projection of a stored record the UI needs. Kept
/// separate from `MemoryRecord` so the picker never holds a whole database row
/// and the overlay only carries what it renders.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MemoryRow {
    pub id: String,
    /// Headline: the record summary when present, else its first line.
    pub title: String,
    pub category: String,
    pub tags: Vec<String>,
    /// Unix seconds.
    pub created_at: i64,
    pub project: Option<String>,
    pub content: String,
}

impl MemoryRow {
    /// Compact "how long ago" label: `4m`, `3h`, `5d`, then `YYYY-MM-DD`.
    pub fn age_label(&self) -> String {
        let now = crate::memory::model::now();
        let delta = (now - self.created_at).max(0);
        if delta < 60 {
            format!("{delta}s")
        } else if delta < 3_600 {
            format!("{}m", delta / 60)
        } else if delta < 86_400 {
            format!("{}h", delta / 3_600)
        } else if delta < 30 * 86_400 {
            format!("{}d", delta / 86_400)
        } else {
            // Far enough back that a calendar date is more useful than a count.
            let (y, m, d) = civil_from_days(self.created_at.div_euclid(86_400));
            format!("{y:04}-{m:02}-{d:02}")
        }
    }

    /// `core · 2 tags · 3h ago`, the picker's right-hand hint.
    pub fn hint(&self) -> String {
        let mut hint = self.category.clone();
        if let Some(project) = &self.project {
            hint.push_str(&format!(" · {project}"));
        }
        if !self.tags.is_empty() {
            hint.push_str(&format!(" · {}", self.tags.len()));
        }
        hint.push_str(&format!(" · {}", self.age_label()));
        hint
    }
}

/// Days since the Unix epoch to a proleptic-Gregorian civil date (Howard Hinnant's
/// algorithm). Avoids pulling a date library in for the `/memory` age column.
fn civil_from_days(days: i64) -> (i64, u32, u32) {
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1_460 + doe / 36_524 - doe / 146_096) / 365;
    let y = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = (doy - (153 * mp + 2) / 5 + 1) as u32;
    let m = if mp < 10 { mp + 3 } else { mp - 9 } as u32;
    (if m <= 2 { y + 1 } else { y }, m, d)
}

#[derive(Debug, Clone)]
pub struct PickerItem {
    pub label: String,
    pub hint: String,
    pub value: PickerValue,
    /// Marks the active provider/model.
    pub current: bool,
}

impl PickerItem {
    pub fn action(label: &str, hint: &str, action: Action) -> Self {
        Self {
            label: label.to_string(),
            hint: hint.to_string(),
            value: PickerValue::Action(action),
            current: false,
        }
    }

    /// A non-selectable section title (opencode-style provider heading).
    pub fn header(label: &str) -> Self {
        Self {
            label: label.to_string(),
            hint: String::new(),
            value: PickerValue::Header(label.to_string()),
            current: false,
        }
    }

    pub fn is_header(&self) -> bool {
        matches!(self.value, PickerValue::Header(_))
    }
}

/// Overlay list with a filter box. Commands, `/connect` and `/model` all use it.
#[derive(Debug, Clone)]
pub struct Picker {
    pub mode: PickerMode,
    pub filter: String,
    pub cursor: usize,
    /// Unfiltered rows; `items` is the current view of them.
    pub source: Vec<PickerItem>,
    pub items: Vec<PickerItem>,
    pub loading: bool,
}

impl Picker {
    pub fn new(mode: PickerMode, source: Vec<PickerItem>) -> Self {
        let mut picker = Self {
            mode,
            filter: String::new(),
            cursor: 0,
            source,
            items: Vec::new(),
            loading: false,
        };
        picker.apply_filter();
        picker
    }

    pub fn title(&self) -> &'static str {
        match self.mode {
            PickerMode::Commands => "commands",
            PickerMode::Model => "models",
            PickerMode::Sessions => "sessions",
            PickerMode::SessionsSearch => "history search",
            PickerMode::Themes => "themes",
            PickerMode::Memory => "memory entries",
            PickerMode::History => "history",
        }
    }

    pub fn placeholder(&self) -> &'static str {
        match self.mode {
            PickerMode::Commands => "type to filter",
            PickerMode::Model => "search",
            PickerMode::Sessions => "pick a session to resume",
            PickerMode::SessionsSearch => "matches across saved sessions",
            PickerMode::Themes => "pick a colour theme",
            PickerMode::Memory => "filter stored memories",
            PickerMode::History => "search prompt history",
        }
    }

    /// True when the filter box doubles as a free-text value (custom model ids).
    pub fn accepts_free_text(&self) -> bool {
        self.mode == PickerMode::Model
    }

    pub fn set_source(&mut self, source: Vec<PickerItem>, keep_cursor: Option<usize>) {
        self.source = source;
        self.loading = false;
        self.apply_filter();
        if let Some(idx) = keep_cursor {
            if idx < self.items.len() {
                self.cursor = idx;
            }
        }
        if let Some(current) = self.items.iter().position(|i| i.current) {
            self.cursor = current;
        }
    }

    pub fn apply_filter(&mut self) {
        let query = self.filter.trim().to_lowercase();
        self.items = if query.is_empty() {
            self.source.clone()
        } else {
            self.source
                .iter()
                .filter(|item| {
                    let hay = format!(
                        "{} {} {}",
                        item.label,
                        item.hint,
                        match &item.value {
                            PickerValue::Model(m) => m.clone(),
                            PickerValue::ProviderModel { provider, model } => {
                                format!("{provider} {model}")
                            }
                            PickerValue::Header(title) => title.clone(),
                            PickerValue::Session(path) => path.display().to_string(),
                            PickerValue::Memory(row) => {
                                format!("{} {}", row.title, row.content)
                            }
                            PickerValue::Action(a) => format!("{a:?}"),
                            PickerValue::History(h) => h.clone(),
                            PickerValue::Command(c) => {
                                // Aliases stay searchable even though they are not displayed.
                                let mut v = format!("{c:?}");
                                if let Some(entry) =
                                    crate::commands::COMMANDS.iter().find(|e| e.kind == *c)
                                {
                                    v.push(' ');
                                    v.push_str(&entry.aliases.join(" "));
                                }
                                v
                            }
                        }
                    )
                    .to_lowercase();
                    // Every query token must appear in the row. (The old predicate
                    // `hay-word in query` made `/themes` match `/connect` because the
                    // hint word "the" is a substring of the query.)
                    query.split_whitespace().all(|q| hay.contains(q))
                })
                .cloned()
                .collect()
        };
        // Section titles only make sense in the grouped view; once a query is
        // typed the list is a flat match set.
        if !query.is_empty() {
            self.items.retain(|item| !item.is_header());
            // A grouped list starts with a header, so its initial cursor is
            // row 1. Once the query flattens the list, row 0 is the first
            // match; keep it highlighted unless a row is explicitly current.
            if !self.items.iter().any(|item| item.current) {
                self.cursor = 0;
            }
        }
        self.cursor = self.cursor.min(self.items.len().saturating_sub(1));
        self.normalize_cursor();
    }

    /// Moves the cursor off a section title onto the nearest model.
    fn normalize_cursor(&mut self) {
        if self.items.is_empty() {
            self.cursor = 0;
            return;
        }
        if self.items.get(self.cursor).is_some_and(|i| !i.is_header()) {
            return;
        }
        if let Some(idx) = self.items.iter().position(|i| !i.is_header()) {
            self.cursor = idx;
        }
    }

    /// The value that `enter` should commit.
    pub fn selection(&self) -> Option<PickerValue> {
        if let Some(item) = self.items.get(self.cursor) {
            if item.is_header() {
                return None;
            }
            return Some(item.value.clone());
        }
        if self.accepts_free_text() {
            let typed = self.filter.trim();
            if !typed.is_empty() {
                return Some(PickerValue::Model(typed.to_string()));
            }
        }
        None
    }

    pub fn move_by(&mut self, delta: isize) {
        if self.items.is_empty() {
            self.cursor = 0;
            return;
        }
        let n = self.items.len() as isize;
        let step = delta.signum();
        let mut remaining = delta.abs().max(1);
        while remaining > 0 {
            let mut idx = self.cursor as isize + step;
            let mut moved = false;
            while (0..n).contains(&idx) {
                if !self.items[idx as usize].is_header() {
                    self.cursor = idx as usize;
                    moved = true;
                    break;
                }
                idx += step;
            }
            if !moved {
                break;
            }
            remaining -= 1;
        }
    }
}

/// One row of the inline `/` list shown above the composer.
#[derive(Debug, Clone)]
pub struct Suggestion {
    /// Literal text shown and inserted by `tab`.
    pub command: String,
    pub hint: String,
}

impl Suggestion {
    pub fn parse(&self) -> Option<Command> {
        commands::parse(&self.command).map(|(kind, _)| kind)
    }
}

/// `/connect` form: the provider being connected (read-only), its base URL
/// and API key. The provider is what the `/connect` menu selected; when
/// `/connect` is opened directly, the active provider is shown.
#[derive(Debug, Clone)]
pub struct ConnectForm {
    pub provider_label: String,
    pub base_url: String,
    pub api_key: String,
    pub focus: usize,
}

/// Editable rows. The provider name above them is read-only.
pub const CONNECT_FIELDS: [&str; 2] = ["base url", "api key"];

impl ConnectForm {
    pub fn from_config(cfg: &Config) -> Self {
        Self::for_provider(
            cfg.provider_label(),
            cfg.base_url.clone(),
            cfg.api_key.clone(),
        )
    }

    pub fn for_provider(label: String, base_url: String, api_key: Option<String>) -> Self {
        Self {
            provider_label: label,
            base_url,
            api_key: api_key.unwrap_or_default(),
            focus: 0,
        }
    }

    pub fn field(&self, index: usize) -> &String {
        match index {
            0 => &self.base_url,
            _ => &self.api_key,
        }
    }

    pub fn field_mut(&mut self, index: usize) -> &mut String {
        match index {
            0 => &mut self.base_url,
            _ => &mut self.api_key,
        }
    }

    pub fn focus_by(&mut self, delta: isize) {
        let n = CONNECT_FIELDS.len() as isize;
        self.focus = (self.focus as isize + delta).rem_euclid(n) as usize;
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum OverlayKind {
    Picker,
    Providers,
    Connect,
    Help,
    Tools,
    Memory,
    Improve,
    SudoPassword,
    Hacker,
    Ops,
    Settings,
    VoiceChat,
}

impl Overlay {
    #[cfg(test)]
    pub fn kind(&self) -> OverlayKind {
        match self {
            Overlay::Picker(_) => OverlayKind::Picker,
            Overlay::Providers(_) => OverlayKind::Providers,
            Overlay::Connect(_) => OverlayKind::Connect,
            Overlay::Help(_) => OverlayKind::Help,
            Overlay::Tools(_) => OverlayKind::Tools,
            Overlay::Memory(_) => OverlayKind::Memory,
            Overlay::Improve(_) => OverlayKind::Improve,
            Overlay::SudoPassword(_) => OverlayKind::SudoPassword,
            Overlay::Hacker(_) => OverlayKind::Hacker,
            Overlay::Ops(_) => OverlayKind::Ops,
            Overlay::Settings(_) => OverlayKind::Settings,
            Overlay::VoiceChat => OverlayKind::VoiceChat,
        }
    }
}

/// Cursor for the read-only HACKER MODE workspace overlay.
#[derive(Debug, Clone, Default)]
pub struct HackerState {
    pub cursor: usize,
}

/// `/ops` view state. The data is the app's `ops_snapshot` and the clock its
/// `ops_tick`; this only records which layout is up and the audit filter.
#[derive(Debug, Clone, Default)]
pub struct OpsState {
    pub view: crate::hacker::ops::OpsView,
    /// Audit filter text (see `hacker::ops::filter_audit`).
    pub filter: String,
    /// True while keystrokes edit `filter` instead of driving the dashboard.
    pub filtering: bool,
}

/// Cursor and sub-view for the `/settings` overlay.
#[derive(Debug, Clone, Default)]
pub struct SettingsState {
    pub cursor: usize,
    /// When `Some`, the user is viewing a sub-panel for this category.
    pub category: Option<SettingsCategory>,
}

/// Top-level setting categories shown in `/settings`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SettingsCategory {
    Provider,
    Tools,
    Appearance,
    Behavior,
    Hacker,
    Learning,
    Updates,
}

impl SettingsCategory {
    pub fn label(self) -> &'static str {
        match self {
            SettingsCategory::Provider => "provider & model",
            SettingsCategory::Tools => "tool authorization",
            SettingsCategory::Appearance => "appearance",
            SettingsCategory::Behavior => "behavior",
            SettingsCategory::Hacker => "hacker mode",
            SettingsCategory::Learning => "daily learning",
            SettingsCategory::Updates => "auto-update",
        }
    }
}

/// One user-facing setting row in `/settings`.
#[derive(Debug, Clone)]
pub struct SettingsEntry {
    pub category: SettingsCategory,
    pub label: &'static str,
    pub value: String,
    pub kind: SettingsKind,
}

/// What pressing enter on a setting row does.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SettingsKind {
    Boolean,  // on/off, toggled by enter
    Choice,   // cycles through allowed values by enter
    ReadOnly, // display only, enter shows a toast
}

#[derive(Debug, Clone)]
pub enum Overlay {
    Picker(Picker),
    Providers(ProvidersState),
    Connect(ConnectForm),
    Help(HelpState),
    Tools(ToolsState),
    Memory(MemoryView),
    /// `/improve`: pending self-edit proposals, with a second-level review view
    /// (`enter`) where the user approves (`a`) or rejects (`r`).
    Improve(ImproveState),
    /// Modal for entering sudo password when a command requires elevation.
    SudoPassword(SudoPasswordState),
    /// `/hacker`: the read-only HACKER MODE workspace (asssessment, modules).
    Hacker(HackerState),
    /// `/ops`: the live operations dashboard (read-only telemetry).
    Ops(OpsState),
    /// `/settings`: view and change nova configuration.
    Settings(SettingsState),
    /// Dedicated voice-response chat: what was heard by voice and what was
    /// spoken in reply, separate from the main transcript.
    VoiceChat,
}

/// One staged proposal as the `/improve` list shows it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ImproveRow {
    pub id: String,
    /// `config`, `prompt` or `source`.
    pub target: String,
    pub path: String,
    /// One line: why the agent wants this change.
    pub rationale: String,
    pub created_at: String,
    pub added: usize,
    pub removed: usize,
}

/// Severity of the last `/improve` decision, mapped to a theme colour.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ImproveLevel {
    Info,
    Success,
    Warn,
    Danger,
}

/// One status line under the `/improve` view (outcome, or the in-flight verify).
#[derive(Debug, Clone)]
pub struct ImproveStatus {
    pub level: ImproveLevel,
    pub message: String,
}

/// `/improve` overlay state. The list is loaded by a blocking task; `review`
/// holds the diff of the highlighted proposal once the user opens it.
#[derive(Debug, Clone, Default)]
pub struct ImproveState {
    pub rows: Vec<ImproveRow>,
    pub cursor: usize,
    /// `Some` while the diff of one proposal is open for review.
    pub review: Option<ImproveReview>,
    /// Diff rows hidden from the top of the review view.
    pub offset: usize,
    /// Id of the proposal whose regression run is in flight.
    pub applying: Option<String>,
    /// Outcome of the last decision, or the in-flight verify note.
    pub status: Option<ImproveStatus>,
    /// True until the first listing lands, so the view can say "loading".
    pub loading: bool,
}

/// State for the sudo password input overlay.
#[derive(Debug, Clone, Default)]
pub struct SudoPasswordState {
    /// The command that requires sudo.
    pub command: String,
    /// The working directory for the command.
    pub cwd: Option<String>,
    /// The timeout in milliseconds.
    pub timeout_ms: Option<u64>,
    /// The password being typed (masked in UI).
    pub password: String,
    /// Whether the password submission is in progress.
    pub submitting: bool,
    /// Error message if the previous attempt failed.
    pub error: Option<String>,
}

/// The diff of one proposal, already bounded and split into renderable lines.
#[derive(Debug, Clone)]
pub struct ImproveReview {
    pub id: String,
    pub path: String,
    pub target: String,
    pub rationale: String,
    pub added: usize,
    pub removed: usize,
    /// Raw unified-diff lines; `ui::diff::DiffView` styles them.
    pub lines: Vec<String>,
}

/// Read-only `/memory` record view: one stored memory, opened from the picker.
#[derive(Debug, Clone)]
pub struct MemoryView {
    pub record: MemoryRow,
    /// Rows hidden from the top, so `up`/`pgup` move toward older body text.
    pub offset: usize,
}

/// One finished turn's footprint, feeding the ETA estimator.
#[derive(Debug, Clone)]
pub struct TurnStat {
    pub model: String,
    pub duration: Duration,
    pub completion_tokens: u32,
    pub steps: usize,
}

/// How tool activity renders in the transcript (`/details`, `ctrl+o`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum ToolDisplay {
    /// No tool rows at all - just the response text. One toggle away for a
    /// quiet read; the status strip still shows live progress while working.
    Hidden,
    /// One muted row per tool call, no preview bodies. The default: a coding
    /// turn should show what it touched without needing `ctrl+o`.
    #[default]
    Rows,
    /// Tool rows with their preview bodies (code, command output, diffs).
    Full,
}

#[derive(Debug)]
struct FileSnapshot {
    /// Workspace-relative.
    path: String,
    /// The bytes before NOVA's first change of the turn (`None` = file was new).
    previous: Option<Vec<u8>>,
    /// Fingerprint of what NOVA left there (`None` = no file).
    after: Option<u64>,
}

/// What [`App::undo_last_changes`] did, by workspace-relative path.
#[derive(Debug, Default, serde::Serialize)]
pub struct Undone {
    pub restored: Vec<String>,
    pub removed: Vec<String>,
    /// Changed since NOVA wrote them, or not writable: left alone.
    pub skipped: Vec<String>,
}

fn fingerprint(path: &std::path::Path) -> Option<u64> {
    use std::hash::{Hash, Hasher};
    let bytes = std::fs::read(path).ok()?;
    let mut hasher = std::collections::hash_map::DefaultHasher::new();
    bytes.hash(&mut hasher);
    Some(hasher.finish())
}

/// One turn's pre-change file contents for `/revert` (the time machine).
#[derive(Debug)]
pub(crate) struct TurnSnapshot {
    /// Monotonic turn serial, incremented per prompt.
    turn: usize,
    files: Vec<FileSnapshot>,
}

/// `/tools` overlay: the tool library. Rows are derived from the catalog at
/// render time; the highlighted index is the only state.
#[derive(Debug, Clone, Copy, Default)]
pub struct ToolsState {
    pub cursor: usize,
}

/// One row of the `/connect` provider menu.
#[derive(Debug, Clone)]
pub struct ProviderRow {
    pub id: String,
    pub label: String,
    /// Shown in parentheses, opencode-style: what the provider needs.
    pub hint: String,
    /// Rows above the `Providers` section: the curated short list.
    pub popular: bool,
    pub current: bool,
}

/// Searchable, grouped provider menu (opencode-style "connect a provider").
#[derive(Debug, Clone, Default)]
pub struct ProvidersState {
    pub filter: String,
    pub cursor: usize,
}

/// Scroll offset for the help sheet, which is taller than most terminals.
#[derive(Debug, Clone, Copy, Default)]
pub struct HelpState {
    pub offset: usize,
}

/// Transcript search (`ctrl+f`): a footer-hosted query over the rendered
/// entries. `matches` holds entry indices in transcript order; `current`
/// points at the one jumped to and scrolls via `View::scroll_to_entry_index`.
/// The list is refreshed when the query changes — text streamed in while the
/// bar is open is picked up on the next edit or jump.
#[derive(Debug, Clone, Default)]
pub struct SearchState {
    pub query: String,
    /// Entries whose text or tool details contain the query, in order.
    pub matches: Vec<usize>,
    /// Index into `matches` of the match currently jumped to.
    pub current: usize,
}

/// An image attachment queued by `/image` or dropped into the chatbox and
/// consumed by the next turn.
#[derive(Debug, Clone)]
pub struct PendingImage {
    /// Base file name, shown in the transcript badge.
    pub name: String,
    /// Full on-disk path where the image resides (shown for drag-and-drops).
    pub path: PathBuf,
    /// `data:<mime>;base64,<payload>` — sent as an `image_url` content part.
    pub data_url: String,
    /// Raw byte size, for the badge.
    pub bytes: usize,
}

/// A document/file attachment resolved from `@filename` syntax.
/// Carries extracted text content for the model context.
#[derive(Debug, Clone)]
pub struct PendingFile {
    /// Base file name, shown in the transcript badge.
    pub name: String,
    /// Extracted text content (bounded).
    pub text: String,
    /// Detected format (pdf, docx, txt, md, etc.).
    pub format: String,
    /// Raw byte size, for the badge.
    pub bytes: usize,
    /// True if extraction was truncated.
    pub truncated: bool,
}

/// Extensions `/image` accepts, with their wire MIME types.
const IMAGE_MIME: &[(&str, &str)] = &[
    ("png", "image/png"),
    ("jpg", "image/jpeg"),
    ("jpeg", "image/jpeg"),
    ("gif", "image/gif"),
    ("webp", "image/webp"),
];

/// Hard cap on one image attachment so a stray ISO cannot blow up the
/// request body (raw bytes, before base64).
const MAX_IMAGE_BYTES: usize = 10 * 1024 * 1024;

/// At most this many images may sit queued for one message.
const MAX_PENDING_IMAGES: usize = 4;

/// Hard cap on one document attachment (extracted text chars).
const MAX_FILE_TEXT_CHARS: usize = 50 * 1024;

/// At most this many @file references may be resolved per message.
const MAX_PENDING_FILES: usize = 8;

/// File extensions that are treated as images (base64 encoded).
fn is_image_extension(ext: &str) -> bool {
    matches!(
        ext.to_ascii_lowercase().as_str(),
        "png" | "jpg" | "jpeg" | "gif" | "webp"
    )
}

/// File extensions that are treated as documents (text extracted).
fn is_document_extension(ext: &str) -> bool {
    matches!(
        ext.to_ascii_lowercase().as_str(),
        "pdf"
            | "docx"
            | "doc"
            | "odt"
            | "rtf"
            | "txt"
            | "md"
            | "markdown"
            | "mdown"
            | "rst"
            | "html"
            | "htm"
            | "xhtml"
            | "json"
            | "jsonl"
            | "ndjson"
            | "yaml"
            | "yml"
            | "toml"
            | "xml"
            | "svg"
            | "plist"
            | "xsl"
            | "xsd"
            | "csv"
            | "tsv"
            | "xlsx"
            | "xlsm"
            | "ods"
            | "py"
            | "rs"
            | "js"
            | "ts"
            | "jsx"
            | "tsx"
            | "java"
            | "cpp"
            | "c"
            | "h"
            | "hpp"
            | "go"
            | "rb"
            | "php"
            | "swift"
            | "kt"
            | "scala"
            | "cs"
            | "fs"
            | "vb"
            | "sh"
            | "bash"
            | "zsh"
            | "fish"
            | "ps1"
            | "bat"
            | "cmd"
            | "css"
            | "scss"
            | "sass"
            | "less"
            | "sql"
            | "graphql"
            | "gql"
            | "dockerfile"
            | "makefile"
            | "cmake"
            | "gradle"
            | "ini"
            | "cfg"
            | "conf"
            | "env"
            | "log"
            | "text"
    )
}

/// Resolves a token against the workspace: `~` expands to home, relative paths
/// join `cwd`. Used only for the on-disk existence check.
fn resolve_against(tok: &str, cwd: &Path) -> PathBuf {
    let expanded = expand_tilde(tok);
    if expanded.is_absolute() {
        expanded
    } else {
        cwd.join(expanded)
    }
}

fn expand_tilde(tok: &str) -> PathBuf {
    if tok == "~" {
        if let Some(home) = dirs::home_dir() {
            return home;
        }
    } else if let Some(rest) = tok.strip_prefix("~/") {
        if let Some(home) = dirs::home_dir() {
            return home.join(rest);
        }
    }
    PathBuf::from(tok)
}

/// True when a fast burst of typed characters is a file dropped onto the
/// terminal. Terminals that do not wrap a drop in a bracketed paste type the
/// path out as ordinary keystrokes; this recovers it. Deliberately
/// conservative: the burst must be an absolute or `~` path that resolves on
/// disk, so ordinary typing is never mistaken for a drop.
pub fn is_dropped_path_burst(burst: &str) -> bool {
    let b = burst.trim();
    if b.len() < 4 || !(b.starts_with('/') || b.starts_with("~/")) {
        return false;
    }
    let cwd = std::env::current_dir().unwrap_or_else(|_| PathBuf::from("."));
    resolve_against(b, &cwd).exists()
}

/// Resolves and processes a single `@filename` reference.
/// Returns a tuple of (images, files) to attach to the message.
fn process_file_reference(
    arg: &str,
    cwd: &std::path::Path,
) -> Result<(Option<PendingImage>, Option<PendingFile>), String> {
    let path = arg.trim();
    if path.is_empty() {
        return Err("empty file reference".into());
    }
    let p = std::path::Path::new(path);
    let full = if p.is_absolute() {
        std::path::PathBuf::from(path)
    } else {
        cwd.join(path)
    };

    // Check if file exists
    let meta = full
        .metadata()
        .map_err(|e| format!("cannot read {}: {e}", full.display()))?;

    let name = full
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_else(|| "file".into());

    let ext = p
        .extension()
        .and_then(|e| e.to_str())
        .unwrap_or("")
        .to_ascii_lowercase();

    // Image files: encode as base64 data URL
    if is_image_extension(&ext) {
        if meta.len() as usize > MAX_IMAGE_BYTES {
            return Err(format!(
                "{} is over the {} MB limit",
                full.display(),
                MAX_IMAGE_BYTES / (1024 * 1024)
            ));
        }
        let bytes =
            std::fs::read(&full).map_err(|e| format!("cannot read {}: {e}", full.display()))?;
        if bytes.len() > MAX_IMAGE_BYTES {
            return Err(format!(
                "{} is over the {} MB limit",
                full.display(),
                MAX_IMAGE_BYTES / (1024 * 1024)
            ));
        }
        let mime = IMAGE_MIME
            .iter()
            .find(|(e, _)| e.eq_ignore_ascii_case(&ext))
            .map(|(_, m)| *m)
            .ok_or_else(|| format!("unsupported image format: .{}", ext))?;
        return Ok((
            Some(PendingImage {
                name,
                path: full.clone(),
                data_url: format!("data:{mime};base64,{}", base64_encode(&bytes)),
                bytes: bytes.len(),
            }),
            None,
        ));
    }

    // Document files: extract text content
    if is_document_extension(&ext) {
        // Use the extract module to get text content
        use crate::extract::{extract_path, ExtractionLimits};

        let limits = ExtractionLimits::for_tool(200_000); // 200KB file size limit for tool extraction
        let doc = extract_path(&full, &limits)
            .map_err(|e| format!("failed to extract {}: {}", full.display(), e))?;

        let text = doc.text;
        let truncated = doc.truncated;

        // Truncate text if too long
        let text = if text.chars().count() > MAX_FILE_TEXT_CHARS {
            let truncated_text: String = text.chars().take(MAX_FILE_TEXT_CHARS).collect();
            format!(
                "{truncated_text}\n\n[... truncated at {} chars]",
                MAX_FILE_TEXT_CHARS
            )
        } else {
            text
        };

        return Ok((
            None,
            Some(PendingFile {
                name,
                text,
                format: doc.format.as_str().to_string(),
                bytes: doc.size as usize,
                truncated,
            }),
        ));
    }

    Err(format!(
        "unsupported file type: .{} (supported: images: png, jpg, jpeg, gif, webp; documents: pdf, docx, odt, rtf, txt, md, html, json, yaml, toml, csv, xlsx, ods, and source code)",
        ext
    ))
}

/// Parses `@filename` references from a prompt string.
/// Returns the cleaned prompt (with @refs removed) and vectors of resolved images and files.
fn parse_file_references(
    prompt: &str,
    cwd: &std::path::Path,
) -> Result<(String, Vec<PendingImage>, Vec<PendingFile>), String> {
    let mut images = Vec::new();
    let mut files = Vec::new();
    let mut cleaned = String::new();
    let mut chars = prompt.chars().peekable();
    let mut in_at_ref = false;
    let mut current_ref = String::new();

    while let Some(c) = chars.next() {
        if in_at_ref {
            if c.is_whitespace() || c == '@' {
                // End of @reference
                if !current_ref.is_empty() {
                    match process_file_reference(&current_ref, cwd) {
                        Ok((img, file)) => {
                            if let Some(img) = img {
                                if images.len() < MAX_PENDING_IMAGES {
                                    images.push(img);
                                }
                            }
                            if let Some(file) = file {
                                if files.len() < MAX_PENDING_FILES {
                                    files.push(file);
                                }
                            }
                        }
                        Err(_) => {
                            // On error, keep the @ref in the prompt as literal text
                            cleaned.push('@');
                            cleaned.push_str(&current_ref);
                            cleaned.push(c);
                            // Don't treat the error as a ref, just continue
                        }
                    }
                }
                current_ref.clear();
                in_at_ref = false;
                if c != '@' {
                    cleaned.push(c);
                }
            } else {
                current_ref.push(c);
            }
        } else if c == '@' {
            // Check if next char starts a valid reference (not @@ for escaping)
            if let Some(&next) = chars.peek() {
                if next == '@' {
                    // Escaped @@ -> single @
                    chars.next(); // consume the second @
                    cleaned.push('@');
                } else if next.is_whitespace() {
                    // Just a standalone @, keep it
                    cleaned.push('@');
                } else {
                    // Start of a reference
                    in_at_ref = true;
                }
            } else {
                // @ at end of string
                cleaned.push('@');
            }
        } else {
            cleaned.push(c);
        }
    }

    // Handle trailing @ref at end of string
    if in_at_ref && !current_ref.is_empty() {
        match process_file_reference(&current_ref, cwd) {
            Ok((img, file)) => {
                if let Some(img) = img {
                    if images.len() < MAX_PENDING_IMAGES {
                        images.push(img);
                    }
                }
                if let Some(file) = file {
                    if files.len() < MAX_PENDING_FILES {
                        files.push(file);
                    }
                }
            }
            Err(_) => {
                cleaned.push('@');
                cleaned.push_str(&current_ref);
            }
        }
    }

    Ok((cleaned.trim().to_string(), images, files))
}

/// Human label for the transcript badge: KB below 1 MB, MB above.
fn image_size_label(bytes: usize) -> String {
    if bytes >= 1024 * 1024 {
        format!("{:.1} MB", bytes as f64 / (1024.0 * 1024.0))
    } else {
        format!("{} KB", bytes.div_ceil(1024))
    }
}

/// Badge line prepended to a user entry carrying `image`. For drag-and-drops
/// the on-disk path is shown so the user can see where the image resides.
fn image_badge(image: &PendingImage) -> String {
    let location = image
        .path
        .to_str()
        .map(|p| p.to_string())
        .unwrap_or_else(|| image.name.clone());
    format!(
        "[image: {} · {} · {}]",
        image.name,
        image_size_label(image.bytes),
        location
    )
}

/// Badge line prepended to a user entry carrying a `@file` reference.
fn file_badge(file: &PendingFile) -> String {
    let size_label = if file.bytes >= 1024 * 1024 {
        format!("{:.1} MB", file.bytes as f64 / (1024.0 * 1024.0))
    } else {
        format!("{} KB", file.bytes.div_ceil(1024))
    };
    let trunc = if file.truncated { " · truncated" } else { "" };
    format!(
        "[file: {} · {} · {}{}]",
        file.name, file.format, size_label, trunc
    )
}

/// Work the main loop must do on the UI thread (it owns the terminal).
#[derive(Debug, Clone)]
pub enum Control {
    /// Open $EDITOR seeded with the composer buffer.
    EditComposer(String),
    /// Open $EDITOR on a file.
    EditFile(std::path::PathBuf),
    /// Write `text` to the terminal clipboard with an OSC 52 sequence.
    Copy(String),
    /// A sudo-elevated command finished; append its output to the transcript.
    SudoResult(String),
    /// `/revert` finished restoring files on the blocking pool.
    RevertDone {
        turn: usize,
        restored: usize,
        failed: usize,
    },
    /// `/doctor` finished its pre-flight checks; one line per check.
    DoctorReport(Vec<String>),
    /// `/history` finished scanning saved sessions.
    HistoryResults {
        query: String,
        hits: Vec<crate::session::HistoryHit>,
    },
    /// The welcome screen's resume hint, queried off the UI thread.
    ResumeHint(String),
    /// `/fork` finished writing the original session to disk.
    ForkSaved { path: Option<std::path::PathBuf> },
    /// `/image` finished reading + encoding an attachment on the blocking
    /// pool; `Err` carries the refusal reason for the toast.
    ImageAttached(Result<PendingImage, String>),
    /// `/ocr` finished recognizing an image on the blocking pool; `Err`
    /// carries the failure reason.
    OcrResult(Result<String, String>),
    /// A clicked chat link; the main loop hands it to the system browser.
    OpenLink(String),
    /// `/export` (markdown or HTML) finished writing on the blocking pool.
    ExportDone(Result<std::path::PathBuf, String>),
    /// The startup update probe finished its blocking git work.
    UpdateChecked(Option<crate::update::UpdateStatus>),
    /// `/update` finished on the blocking pool; `String` is the result message.
    UpdateResult(String),
}

enum ModelsResult {
    /// `/model`: models grouped by provider, in the picker's display order.
    /// Providers that could not be reached (or returned nothing) are absent.
    Grouped(Vec<ProviderModels>),
}

/// One provider's working models, as returned by its `/models` endpoint.
#[derive(Debug, Clone)]
pub(crate) struct ProviderModels {
    /// Preset id, used to switch provider when a model is picked.
    pub(crate) id: String,
    /// Human label shown as the section title.
    pub(crate) label: String,
    pub(crate) models: Vec<String>,
}

/// A provider the `/model` picker should query.
struct ProviderTarget {
    id: String,
    label: String,
    base_url: String,
    key: Option<String>,
    /// The currently active preset: queried through the runtime provider, so
    /// test doubles and the live client both work.
    active: bool,
}

/// Result of the background `/memory` query, delivered on `memory_rx`.
enum MemoryResult {
    Rows(Vec<MemoryRow>),
    Err(String),
}

/// `/improve` background results, all tagged with the overlay generation so a
/// decision made in an older view can never repaint a newer one.
enum ImproveEvent {
    /// A freshly loaded pending list, optionally carrying the outcome of the
    /// decision that triggered the reload.
    Rows {
        rows: Vec<ImproveRow>,
        status: Option<ImproveStatus>,
    },
    /// The listing failed; `message` is shown verbatim.
    Err(String),
}

/// What a `/hacker findings` invocation asks the store to do.
/// TUI-only; kept per owner decision (HACKER MODE must not be removed) —
/// see src/hacker/, docs/HACKER_MODE.md.
#[allow(dead_code)]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum FindingsCmd {
    List,
    Show(i64),
    SetStatus(i64, crate::hacker::FindingStatus),
    Verify(i64),
}

/// What a `/hacker assessment` invocation asks for.
#[allow(dead_code)]
#[derive(Debug, Clone, PartialEq, Eq)]
enum AssessmentCmd {
    List,
    Use(String),
    Complete(Option<String>),
}

/// Parses `/hacker assessment` arguments. `Err(())` means "show usage".
#[allow(dead_code)]
fn parse_assessment_cmd(args: &str) -> Result<AssessmentCmd, ()> {
    let parts: Vec<&str> = args.split_whitespace().collect();
    match parts.as_slice() {
        [] | ["list"] => Ok(AssessmentCmd::List),
        ["use", id] => Ok(AssessmentCmd::Use((*id).to_string())),
        ["complete"] => Ok(AssessmentCmd::Complete(None)),
        ["complete", id] => Ok(AssessmentCmd::Complete(Some((*id).to_string()))),
        _ => Err(()),
    }
}

/// Renders the persisted assessment list for the transcript.
#[allow(dead_code)]
fn render_assessment_list(path: &Path) -> String {
    let store = match crate::hacker::store::FindingsStore::open(path) {
        Ok(store) => store,
        Err(err) => return format!("findings store unavailable: {err}"),
    };
    match store.assessments(100) {
        Err(err) => format!("assessment list failed: {err}"),
        Ok(rows) if rows.is_empty() => "no assessments recorded yet".to_string(),
        Ok(rows) => {
            let mut out = format!("{} assessment(s):\n", rows.len());
            for a in rows {
                out.push_str(&format!(
                    "  {} · {} · status {} · {} finding(s)\n    window {} → {}\n    authorization: {}\n    resume with: /hacker assessment use {}\n",
                    a.id,
                    a.name,
                    a.status,
                    a.finding_count,
                    a.started_at,
                    a.expiry_at,
                    a.authorization_ref.as_deref().unwrap_or("(none recorded)"),
                    a.id
                ));
            }
            out
        }
    }
}

/// Parses `/hacker findings` arguments. `Err(())` means "show usage".
#[allow(dead_code)]
fn parse_findings_cmd(args: &str) -> Result<FindingsCmd, ()> {
    let parts: Vec<&str> = args.split_whitespace().collect();
    let id = |raw: &str| raw.parse::<i64>().map_err(|_| ());
    match parts.as_slice() {
        [] | ["list"] => Ok(FindingsCmd::List),
        ["show", raw] => id(raw).map(FindingsCmd::Show),
        ["verify", raw] => id(raw).map(FindingsCmd::Verify),
        [verb @ ("triage" | "accept" | "close"), raw] => {
            let status = match *verb {
                "triage" => crate::hacker::FindingStatus::Triaged,
                "accept" => crate::hacker::FindingStatus::Accepted,
                _ => crate::hacker::FindingStatus::Closed,
            };
            id(raw).map(|id| FindingsCmd::SetStatus(id, status))
        }
        _ => Err(()),
    }
}

/// Formats findings for the transcript. Pure formatting around the store, run
/// on the blocking pool. All text is display-only (never fed back to a tool).
#[allow(dead_code)]
fn render_hacker_findings(path: &Path, cmd: FindingsCmd) -> String {
    let store = match crate::hacker::store::FindingsStore::open(path) {
        Ok(store) => store,
        Err(err) => return format!("findings store unavailable: {err}"),
    };
    if let FindingsCmd::SetStatus(id, status) = cmd {
        return match store.set_status(id, status) {
            Err(err) => format!("findings failed: {err}"),
            Ok(false) => format!("no finding #{id}"),
            Ok(true) => format!("finding #{id} -> {}", status.label()),
        };
    }
    if let FindingsCmd::Verify(id) = cmd {
        return match store.verify_evidence(id) {
            Err(err) => format!("findings failed: {err}"),
            Ok(checks) if checks.is_empty() => format!("finding #{id} has no evidence"),
            Ok(checks) => {
                let mut out = format!("evidence for finding #{id}:\n");
                for c in checks {
                    out.push_str(&format!(
                        "  #{} {}\n",
                        c.id,
                        if c.ok {
                            "ok (sha256 matches)"
                        } else {
                            "MISMATCH (content changed since capture)"
                        }
                    ));
                }
                out
            }
        };
    }
    let show = match cmd {
        FindingsCmd::Show(id) => Some(id),
        _ => None,
    };
    match show {
        Some(id) => match store.finding(id) {
            Err(err) => format!("findings failed: {err}"),
            Ok(None) => format!("no finding #{id}"),
            Ok(Some(f)) => {
                let mut out = format!(
                    "#{} [{}] {}\n  assessment: {}\n  module: {}/{}\n  target: {}\n  confidence: {} · status: {}\n  at: {}\n",
                    f.id,
                    f.severity,
                    f.title,
                    f.assessment_id,
                    f.module,
                    f.operation,
                    f.target,
                    f.confidence,
                    f.status,
                    f.created_at
                );
                if !f.detail.is_empty() {
                    out.push_str(&format!("  detail: {}\n", f.detail));
                }
                match store.evidence(f.id) {
                    Err(err) => out.push_str(&format!("  evidence error: {err}\n")),
                    Ok(rows) => {
                        for e in rows {
                            let digest: String = e.sha256.chars().take(12).collect();
                            out.push_str(&format!(
                                "  evidence[{}] {} · {} bytes · sha256 {digest}…\n    {}\n",
                                e.id, e.kind, e.bytes, e.excerpt
                            ));
                        }
                    }
                }
                out
            }
        },
        None => match store.findings(None, 100) {
            Err(err) => format!("findings failed: {err}"),
            Ok(rows) if rows.is_empty() => "no findings recorded yet".to_string(),
            Ok(rows) => {
                let mut out = format!("{} finding(s):\n", rows.len());
                for f in rows {
                    out.push_str(&format!(
                        "#{:<4} [{}] {} · {} · {}/{}\n",
                        f.id, f.severity, f.title, f.target, f.module, f.operation
                    ));
                }
                out
            }
        },
    }
}

/// A finished `/hacker` background job, delivered on `hacker_rx`.
#[derive(Debug, Clone)]
#[allow(dead_code)]
pub(crate) enum HackerEvent {
    /// A finished module operation.
    Report {
        /// `module/op target` as typed, for the transcript header.
        request: String,
        result: Result<crate::hacker::modules::ModuleReport, String>,
    },
    /// Pre-rendered transcript text from a findings/report query.
    Lines { request: String, text: String },
    /// A refreshed `/ops` dashboard snapshot.
    Ops(Box<crate::hacker::ops::OpsSnapshot>),
    /// A persisted assessment loaded for `/hacker assessment use`.
    Resume(Box<crate::hacker::StoredAssessmentSpec>),
    /// `/hacker assessment complete` finished for this assessment id.
    Completed(String),
    /// Typestate capability operation completed successfully.
    OperationComplete {
        module: String,
        op: String,
        target: String,
        ok: bool,
    },
    /// Typestate capability operation was denied.
    OperationDenied {
        module: String,
        op: String,
        reason: String,
    },
}

/// `/hacker` mode sub-module: slash-command dispatch preserved from `App`.
pub mod hacker;
pub mod privacy;
mod voice;

/// The left column always shows the model's thinking / reasoning.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LeftPanel {
    Thinking,
}

/// opencode-style follow-up suggestions: after a turn finishes, a tiny
/// side-call asks the model for a few short prompts the user would most
/// plausibly send next. The strip above the composer shows them; `Tab`
/// cycles, `Enter` sends, `Esc` dismisses, typing anything dismisses.
#[derive(Debug, Clone)]
pub struct SuggestionStrip {
    /// Cleaned-up prompts (see `agent::suggest::parse_reply`).
    pub items: Vec<String>,
    /// Highlighted row; `Tab` moves it, `Enter` submits it.
    pub selected: usize,
}

pub struct App {
    pub cfg: Config,
    /// HACKER MODE session: registry, assessment, audit and the gated
    /// auto-approve bypass. Disabled unless configured.
    pub hacker: crate::hacker::HackerSession,
    /// Latest `/ops` data; `None` until the first refresh lands.
    pub ops_snapshot: Option<crate::hacker::ops::OpsSnapshot>,
    /// Animation clock for the `/ops` dashboard; advances once per tick while
    /// the overlay is open, and restarts on open so the boot check replays.
    pub ops_tick: u64,
    /// When the last refresh was requested, and whether one is in flight.
    pub(crate) ops_refresh: Option<std::time::Instant>,
    pub(crate) ops_refreshing: bool,
    /// Typestate capability wrapper around `hacker`. `None` until a valid
    /// `OpCapability` is bound; `Some(Active)` gates every `/hacker run`.
    pub hacker_cap:
        Option<crate::hacker::typestate::HackerSessionTyped<crate::hacker::typestate::Active>>,
    /// User-defined slash commands loaded from `.opencode/commands/*.md`.
    pub user_commands: crate::user_commands::UserCommands,
    pub cwd: PathBuf,

    pub entries: Vec<Entry>,
    pub overlay: Option<Overlay>,
    pub usage: Usage,
    pub turn_started: Option<Instant>,
    /// Shown once, as soon as a dashboard connects.
    pub startup_notice: Option<String>,
    pub toast: Option<(String, Instant)>,
    /// Severity of the current toast; kept separate so existing `(msg, time)`
    /// consumers keep working unchanged.
    pub toast_kind: ToastKind,
    /// Lightweight runtime telemetry: turn and tool-call timings.
    pub telemetry: crate::telemetry::TelemetryHandle,
    /// Toggles behind `/details` and `/thinking`.
    pub show_tool_details: bool,
    pub show_thinking: bool,
    pub show_activity: bool,
    pub pending_editor: bool,
    /// `NOVA_DEBUG_DROPS=1`: record raw paste/burst payloads as toasts
    /// and in `/tmp/nova-drops.log` so terminal-specific drop formats
    /// can be diagnosed.
    pub debug_drops: bool,
    session_started: Instant,
    /// Herdr integration: reports lifecycle state (idle/working/blocked) when
    /// running inside a Herdr pane. A no-op link when the env is absent.
    herdr: crate::herdr::HerdrLink,
    /// Voice assistant: push-to-talk capture, transcription and spoken replies.
    voice: crate::voice::session::VoiceSession,
    /// Dedicated voice-response chat: transcripts of what the user said and
    /// replies that were spoken aloud, kept separate from the main transcript
    /// so voice interactions stay clear and easy to follow.
    pub voice_chat: crate::voice::chat::VoiceChat,
    /// Stable id reported as `agent_session_id` so Herdr can route prompts to
    /// this session; derived once at startup.
    herdr_session_id: String,
    control_tx: Option<UnboundedSender<Control>>,

    runtime: AgentRuntime,
    /// Attached persistent memory, when the engine opened. `None` means the
    /// subsystem is off, disabled by policy, or its location was unusable.
    memory: Option<Arc<MemoryEngine>>,
    /// One-time footer hint: why memory is absent (never an error toast).
    memory_hint: Option<String>,
    /// One-time footer hint: why the custom prompt file was not loaded.
    prompt_hint: Option<String>,
    /// Queued user prompts submitted while the agent is busy. Processed FIFO
    /// after each turn completes.
    prompt_queue: VecDeque<String>,
    /// Questions waiting for the owner; `None` with `confirm_external = false`.
    pub(crate) approvals: Option<crate::agent::approvals::Approvals>,
    /// Images queued by `/image`, attached to the next user turn and then
    /// cleared. Bounded by `MAX_PENDING_IMAGES`.
    pub(crate) pending_images: Vec<PendingImage>,
    /// Self-improvement engine. Opening it only creates a data directory, so it
    /// is always attached in production.
    improve: Option<Arc<ImproveEngine>>,
    /// The engine's data directory, where staged `.diff` files live. Kept so the
    /// UI can render a proposal's diff without reaching into engine internals.
    improve_dir: PathBuf,
    improve_rx: UnboundedReceiver<(u64, ImproveEvent)>,
    improve_tx: UnboundedSender<(u64, ImproveEvent)>,
    /// Bumped on every `/improve` open and on every decision inside it.
    improve_gen: u64,
    /// Self-heal pipeline: debug → fix → stage → learn.
    _self_heal: crate::debug::SelfHeal,
    pub(crate) cancel: Option<Cancel>,
    /// When the last bare Esc landed: two in quick succession force-stop the
    /// running turn and kill any child process a tool is blocked on.
    last_esc: Option<Instant>,
    /// The running turn's task. A hard stop aborts it so the UI is freed even
    /// when the runtime is blocked in a call that cannot observe `Cancel`.
    turn_task: Option<tokio::task::JoinHandle<()>>,
    /// When the first Esc asked the turn to stop; `on_tick` escalates.
    interrupt_at: Option<Instant>,
    rx: UnboundedReceiver<AgentEvent>,
    tx: UnboundedSender<AgentEvent>,
    models_rx: UnboundedReceiver<ModelsResult>,
    models_tx: UnboundedSender<ModelsResult>,
    /// The most recent grouped `/model` result, so a favorite toggle can
    /// rebuild the picker's rows without re-querying every endpoint.
    last_model_groups: Vec<ProviderModels>,
    /// Cursor position the model picker was left at, so reopening the picker
    /// drops the user back on the model they were considering instead of the
    /// top of the list.
    picker_cursor: usize,
    memory_rx: UnboundedReceiver<(u64, MemoryResult)>,
    memory_tx: UnboundedSender<(u64, MemoryResult)>,
    /// Bumped on every `/memory` open: stale rows from an older query are dropped.
    memory_gen: u64,
    /// Results of `/hacker run` operations, executed on the blocking pool.
    hacker_rx: UnboundedReceiver<HackerEvent>,
    hacker_tx: UnboundedSender<HackerEvent>,
    /// Results of `/vpn` and `/tor` actions, executed on the blocking pool.
    #[allow(dead_code)]
    privacy_rx: UnboundedReceiver<PrivacyEvent>,
    #[allow(dead_code)]
    privacy_tx: UnboundedSender<PrivacyEvent>,
    handle: tokio::runtime::Handle,
    pub(crate) history: Vec<ChatMessage>,
    /// Per user turn, how many `ChatMessage`s that turn appended (a user
    /// message plus its assistant/tool-bearing reply). `/undo` and `/redo`
    /// cut on these exact counts instead of guessing from user-message counts.
    pub(crate) turn_history: Vec<usize>,
    /// The file this conversation is saved to: set by the first save or by a
    /// resume, so later saves update one file instead of adding copies.
    session_path: Option<std::path::PathBuf>,
    /// Index of the in-flight transcript entry while a turn runs.
    pub(crate) active: Option<usize>,
    dirty: bool,
    quit: bool,
    /// Painted composer text width, synced each frame by `ui::render`.
    pub composer_layout_width: usize,
    /// Text selection state for chat area
    pub selection: Option<Selection>,
    /// Performance hud (`/hud`): draws the last frame time, peak and
    /// transcript stats into the footer.
    pub hud: bool,
    /// Tool activity display level (`/details`, `ctrl+o`).
    pub tool_display: ToolDisplay,
    /// Compact transcript density (`/density`, `ctrl+g`).
    pub compact: bool,
    /// Show a line-number gutter inside fenced code blocks (`/linenumbers`).
    /// Off by default; folded into the per-entry render cache.
    pub code_numbers: bool,
    /// Footprints of the last finished turns (per-model ETA source).
    turn_stats: VecDeque<TurnStat>,
    /// Time machine: pre-change file contents per turn, newest last.
    pub(crate) snapshots: Vec<TurnSnapshot>,
    /// Monotonic turn serial, incremented per prompt.
    turn_serial: usize,
    /// Focus mode (f2, `/focus`): render only the latest exchange.
    pub focus: bool,
    /// First entry index of the focus window; set during render so
    /// global->slice index conversions stay in sync.
    pub focus_base: usize,
    /// Frame timing recorded by the main loop: (last us, peak us, draws).
    pub frame_us: u64,
    pub frame_peak_us: u64,
    pub frame_draws: u64,
    /// Transcript search state (`ctrl+f`); `None` while the bar is closed.
    pub search: Option<SearchState>,
    /// Follow-up suggestions currently on screen, if any.
    pub suggestions: Option<SuggestionStrip>,
    /// Generation of the last fired suggestion side-call; a straggler reply
    /// from an older turn carries a stale gen and is dropped.
    suggest_gen: u64,
    suggest_rx: UnboundedReceiver<SuggestResult>,
    suggest_tx: UnboundedSender<SuggestResult>,
    /// In-flight suggestion side-call; aborted when the user starts a new
    /// turn or dismisses the strip so it cannot compete for provider quota
    /// with the real request.
    suggest_task: Option<tokio::task::JoinHandle<()>>,
    /// Which follow-up suggestions this user actually picks, so the side-call
    /// can bias toward them. Session-scoped, no persistence.
    suggest_memory: crate::agent::suggest::SuggestionMemory,
    /// Mid-task side-chat replies (talking to NOVA while a turn runs).
    side_rx: UnboundedReceiver<voice::SideReply>,
    side_tx: UnboundedSender<voice::SideReply>,
    /// Spoken once the interrupted turn has stopped (a voice "stop").
    say_after_stop: Option<&'static str>,
    /// When the startup greeting last played (5-minute cooldown).
    last_greet: Option<Instant>,
    /// Agent activity timeline for live transparency.
    pub activity_timeline: Vec<ActivityEvent>,
    /// File operations during the current turn for live code generation view.
    pub file_operations: Vec<FileOp>,
    /// Live diffs for files being modified.
    pub live_diffs: std::collections::HashMap<String, String>,
    /// Persistent task queue for `/tasks add | list | show | done` - one
    /// file per workspace slug under the data dir.
    /// Shared with the background scheduler.
    tasks: Arc<std::sync::Mutex<crate::tasks::TaskQueue>>,
    /// What scheduled runs use: the current runtime, without "allow all".
    scheduled: Arc<std::sync::Mutex<AgentRuntime>>,
}

impl App {
    pub fn new(
        cfg: Config,
        handle: tokio::runtime::Handle,
    ) -> Result<Self, Box<dyn std::error::Error + Send + Sync>> {
        // Seed the process-global stealth flag from config so scans, web tools
        // and the audit/session writers honour it from the first operation.
        crate::stealth::set(cfg.hacker.stealth);

        let cwd = cfg.workspace.clone();
        let default_dir = cwd.join(".opencode").join("commands");
        let commands_dir = cfg.commands_dir().unwrap_or(default_dir.as_path());
        let user_commands =
            crate::user_commands::UserCommands::load(commands_dir).unwrap_or_default();

        let provider: Arc<dyn crate::agent::provider::AgentProvider> = match cfg.provider {
            ProviderKind::OpenAi => Arc::new(OpenAiProvider::new(&cfg)?),
            ProviderKind::ClaudePlan => Arc::new(ClaudePlanProvider::new(&cfg)),
            #[cfg(test)]
            ProviderKind::Scripted => Arc::new(ScriptedProvider::default()),
        };

        // HACKER MODE session: built from configuration, disabled by default.
        // Its auto-approve flag does not skip the owner's questions.
        let hacker = crate::hacker::HackerSession::new(
            cfg.hacker.enabled,
            cfg.hacker.scope.clone(),
            cfg.hacker.assessment_id.clone(),
            "Configured assessment".to_string(),
            cfg.hacker.session_minutes,
            cfg.hacker.auto_approve,
            cfg.hacker.audit,
        );
        let approvals = cfg
            .confirm_external
            .then(crate::agent::approvals::Approvals::default);
        let mcp = Arc::new(crate::mcp_tools::McpToolSet::from_env());
        let runtime = Self::build_runtime(
            provider,
            &cfg,
            &cwd,
            approvals.clone(),
            cfg.tool_policy,
            mcp,
        );

        let (tx, rx) = unbounded_channel();
        let (models_tx, models_rx) = unbounded_channel();
        let (hacker_tx, hacker_rx) = unbounded_channel();
        let (memory_tx, memory_rx) = unbounded_channel();
        let (improve_tx, improve_rx) = unbounded_channel();
        let (suggest_tx, suggest_rx) = unbounded_channel();
        let (side_tx, side_rx) = unbounded_channel();
        let (privacy_tx, privacy_rx) = unbounded_channel();

        // Persistent memory is opened before the runtime so the six memory tools
        // are live schemas and turn retrieval/capture run from the first prompt.
        // A failure here is not an error: the app runs exactly as before.
        let (memory, memory_hint) = Self::open_memory();
        let runtime = match &memory {
            Some(engine) => runtime.with_memory(Arc::clone(engine)),
            None => runtime,
        };

        // Self-improvement is attached unconditionally (opening the engine only
        // creates a data directory), then the custom prompt file is appended so
        // the model sees: base prompt → memory notice → user instructions. The
        // prompt file is the same file a `prompt` self-edit rewrites, so the two
        // are one loop: hand-written rules and agent-proposed rules land in the
        // same place and the same review gate.
        let (prompt_file, prompt_hint) = Self::read_prompt_file(&cfg);
        let runtime = runtime.with_prompt_file(prompt_file);
        let improve_dir = Self::improve_dir();
        let improve_roots = Self::improve_roots(&cfg, &cwd);
        let improve = Arc::new(ImproveEngine::new(improve_dir.clone()));
        let runtime = runtime.with_improve(Arc::clone(&improve), improve_roots.clone());
        let mut tasks = crate::tasks::TaskQueue::open(&crate::session::workspace_slug(&cwd))
            .unwrap_or_default();
        tasks.recover();
        // Background scheduler: same queue, shared handle. It wakes every
        // 60s, takes due tasks (dependencies satisfied, schedule elapsed),
        // marks them running, and runs one agent turn each through the
        // cloned runtime. Task execution is intentionally background work,
        // never a blocking poll on the UI thread.
        let tasks_shared = Arc::new(std::sync::Mutex::new(tasks));
        let scheduled = Arc::new(std::sync::Mutex::new(Self::unwatched(
            &runtime,
            approvals.as_ref(),
        )));
        {
            let shared = Arc::clone(&tasks_shared);
            let current = Arc::clone(&scheduled);
            let scheduler_handle = handle.clone();
            let spawner = handle.clone();
            spawner.spawn(async move {
                let mut interval = tokio::time::interval(Duration::from_secs(60));
                interval.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
                loop {
                    interval.tick().await;
                    let due: Vec<crate::tasks::Task> = {
                        // A poisoned mutex means a panic mid-update; recover the
                        // last consistent state rather than wedge the scheduler.
                        let queue = shared.lock().unwrap_or_else(|p| p.into_inner());
                        let now = std::time::SystemTime::now()
                            .duration_since(std::time::UNIX_EPOCH)
                            .map(|d| d.as_secs())
                            .unwrap_or(0);
                        queue.due_tasks(now).iter().map(|t| (*t).clone()).collect()
                    };
                    for task in due {
                        {
                            let mut queue = shared.lock().unwrap_or_else(|p| p.into_inner());
                            queue.start(task.id);
                        }
                        let prompt = task.prompt.clone();
                        let cancel = Cancel::new();
                        let runtime = current.lock().unwrap_or_else(|p| p.into_inner()).clone();
                        let shared2 = Arc::clone(&shared);
                        let id = task.id;
                        let spawn_handle = scheduler_handle.clone();
                        spawn_handle.spawn(async move {
                            // Its own channel: a background run stays out of the chat.
                            let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
                            let outcome = runtime.run(prompt, &[], cancel, tx).await;
                            let mut reply = String::new();
                            while let Ok(event) = rx.try_recv() {
                                match event {
                                    AgentEvent::Delta(text) => reply.push_str(&text),
                                    AgentEvent::Failed(e) => reply.push_str(&e),
                                    _ => {}
                                }
                            }
                            let reply: String = reply.chars().take(4_000).collect();
                            let mut queue = shared2.lock().unwrap_or_else(|p| p.into_inner());
                            match outcome {
                                Some(_) => queue.finish(id, reply),
                                None => queue.fail(id, reply),
                            };
                        });
                    }
                }
            });
        }

        let mut app = Self {
            user_commands,
            cwd,

            entries: Vec::new(),
            overlay: None,
            usage: Usage::default(),
            telemetry: TelemetryHandle::default(),
            turn_started: None,
            startup_notice: None,
            toast: None,
            toast_kind: ToastKind::Info,
            show_tool_details: true,
            debug_drops: std::env::var("NOVA_DEBUG_DROPS")
                .map(|v| matches!(v.as_str(), "1" | "true" | "yes" | "on"))
                .unwrap_or(false),
            show_thinking: true,
            show_activity: false,
            pending_editor: false,
            session_started: Instant::now(),
            herdr: crate::herdr::HerdrLink::spawn(cfg.herdr.enabled),
            voice: crate::voice::session::VoiceSession::from_config(
                &cfg.voice,
                &cfg.base_url,
                cfg.api_key.clone(),
            ),
            voice_chat: crate::voice::chat::VoiceChat::default(),
            herdr_session_id: {
                let now = SystemTime::now()
                    .duration_since(SystemTime::UNIX_EPOCH)
                    .map(|d| d.as_secs())
                    .unwrap_or(0);
                format!("nova-{now}")
            },
            control_tx: None,
            runtime,
            memory,
            memory_hint,
            prompt_hint,
            prompt_queue: VecDeque::new(),
            approvals,
            ops_snapshot: None,
            ops_tick: 0,
            ops_refresh: None,
            ops_refreshing: false,
            pending_images: Vec::new(),
            improve: Some(improve),
            improve_dir,
            improve_rx,
            improve_tx,
            improve_gen: 0,
            _self_heal: crate::debug::SelfHeal::new(),
            cancel: None,
            last_esc: None,
            turn_task: None,
            interrupt_at: None,
            rx,
            tx,
            models_rx,
            models_tx,
            last_model_groups: Vec::new(),
            picker_cursor: 0,
            memory_rx,
            memory_tx,
            memory_gen: 0,
            hacker_rx,
            hacker_tx,
            privacy_rx,
            privacy_tx,
            handle,
            history: Vec::new(),
            turn_history: Vec::new(),
            session_path: None,
            active: None,
            dirty: true,
            quit: false,
            // Pre-first-frame fallback; `ui::render` syncs it to the painted width.
            composer_layout_width: 80,
            selection: None,
            hud: false,
            // Claude Code style: calls start folded; a click or ctrl+o opens them.
            tool_display: ToolDisplay::Rows,
            compact: cfg.compact,
            code_numbers: true,
            turn_stats: VecDeque::new(),
            snapshots: Vec::new(),
            turn_serial: 0,
            focus: false,
            focus_base: 0,
            frame_us: 0,
            frame_peak_us: 0,
            frame_draws: 0,
            search: None,
            suggestions: None,
            suggest_gen: 0,
            suggest_rx,
            suggest_tx,
            suggest_task: None,
            side_rx,
            side_tx,
            say_after_stop: None,
            last_greet: None,
            suggest_memory: crate::agent::suggest::SuggestionMemory::default(),
            hacker,
            hacker_cap: None,
            activity_timeline: Vec::new(),
            file_operations: Vec::new(),
            live_diffs: std::collections::HashMap::new(),
            tasks: tasks_shared,
            scheduled,

            cfg,
        };

        if let Some(notice) = app.cfg.notice.clone() {
            app.entries.push(Entry::new(EntryRole::System, notice));
        }
        app.mark_dirty();
        Ok(app)
    }

    /// Wired up by the main loop so `/editor` and `/export` can shell out.
    pub fn set_control_channel(&mut self, tx: UnboundedSender<Control>) {
        self.control_tx = Some(tx);
    }

    /// Opens persistent memory at the platform default location.
    ///
    /// Policy is read from the environment exactly as the subsystem documents it:
    /// `NOVA_MEMORY=0` disables everything, `NOVA_MEMORY_DIR` /
    /// `NOVA_MEMORY_DB` move the markdown tree and the database, and
    /// `NOVA_MEMORY_READONLY` / `NOVA_MEMORY_AUTO` tighten writes and
    /// capture. Nothing here bypasses `MemoryPolicy` - the engine authorizes
    /// every operation on its own.
    ///
    /// Returns the engine, or `None` plus a quiet one-line hint for the footer.
    /// Tests never open the user's real memory tree: the harness attaches an
    /// in-memory engine explicitly instead.
    fn open_memory() -> (Option<Arc<MemoryEngine>>, Option<String>) {
        if cfg!(test) {
            return (None, None);
        }
        let policy = MemoryPolicy::from_env(true);
        if !policy.enabled {
            return (
                None,
                Some("memory off · NOVA_MEMORY=1 enables it".to_string()),
            );
        }
        match MemoryEngine::open() {
            Ok(engine) => (Some(Arc::new(engine)), None),
            // A read-only config directory is a normal state on shared machines,
            // not a failure worth a red toast.
            Err(e) => (
                None,
                Some(format!(
                    "memory unavailable · {}",
                    crate::textutil::truncate(&e.to_string(), 60)
                )),
            ),
        }
    }

    /// Where staged proposals, their diffs and the audit trail live:
    /// `~/.local/share/nova/improve`, alongside the session store.
    fn improve_dir() -> PathBuf {
        dirs::data_dir()
            .unwrap_or_else(|| PathBuf::from("."))
            .join("nova")
            .join("improve")
    }

    /// Anchor paths for the engine. `config`/`prompt` self-edits must name these
    /// exact files; `source` edits must stay inside `repo_root`.
    fn improve_roots(cfg: &Config, workspace: &std::path::Path) -> Roots {
        Roots {
            config_path: cfg
                .store_path
                .clone()
                .unwrap_or_else(crate::config::default_store_path),
            prompt_path: cfg
                .prompt_file
                .clone()
                .unwrap_or_else(crate::config::default_prompt_path),
            repo_root: workspace.to_path_buf(),
        }
    }

    /// Reads the user's custom prompt file, bounded to
    /// [`PROMPT_FILE_MAX_BYTES`]. A missing file is silent (the common case: the
    /// user never wrote one); an unreadable file produces a quiet footer hint,
    /// never a toast.
    ///
    /// Tests skip the read entirely so no test ever touches the real
    /// `~/.config/nova/prompt.md`.
    fn read_prompt_file(cfg: &Config) -> (String, Option<String>) {
        if cfg!(test) {
            return (String::new(), None);
        }
        let Some(path) = cfg.prompt_file.as_ref() else {
            return (String::new(), None);
        };
        match std::fs::read(path) {
            Ok(bytes) => {
                let mut text =
                    String::from_utf8_lossy(&bytes[..bytes.len().min(PROMPT_FILE_MAX_BYTES)])
                        .into_owned();
                text.push('\n');
                (text, None)
            }
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => (String::new(), None),
            Err(e) => (
                String::new(),
                Some(format!(
                    "prompt file unavailable · {}",
                    crate::textutil::truncate(&e.to_string(), 60)
                )),
            ),
        }
    }

    /// Attaches an engine the caller already owns. Tests use this with
    /// `MemoryEngine::open_in_memory`, so no test ever reads or writes the
    /// real `~/.config/nova/memory` tree.
    #[cfg(test)]
    pub fn attach_memory_for_test(&mut self, engine: Arc<MemoryEngine>) {
        self.memory_hint = None;
        self.memory = Some(engine.clone());
        self.runtime = self.runtime.clone().with_memory(engine);
    }

    /// The workspace root the agent works in.
    pub fn cwd(&self) -> &std::path::Path {
        &self.cwd
    }

    /// The attached memory engine, for read-only dashboards.
    pub fn memory_engine(&self) -> Option<Arc<MemoryEngine>> {
        self.memory.clone()
    }

    /// True when the memory subsystem is live.
    pub fn memory_attached(&self) -> bool {
        self.memory.is_some()
    }

    /// Quiet footer hint when memory is not attached, so the reason is visible
    /// once without a toast the user would have to catch., so the reason is visible
    /// once without a toast the user would have to catch.
    pub fn memory_hint(&self) -> Option<&str> {
        if self.memory.is_some() {
            None
        } else {
            self.memory_hint.as_deref()
        }
    }

    /// Quiet footer hint when the custom prompt file could not be read.
    pub fn prompt_hint(&self) -> Option<&str> {
        self.prompt_hint.as_deref()
    }

    /// Number of prompts queued for processing after the current turn.
    pub fn prompt_queue_len(&self) -> usize {
        self.prompt_queue.len()
    }

    /// Returns the next queued prompt without removing it.
    pub fn prompt_queue_front(&self) -> Option<&str> {
        self.prompt_queue.front().map(|s| s.as_str())
    }

    /// Bounded preview of the queued prompts, first-in first-out, each
    /// collapsed to one line for the queue strip in the UI.
    pub fn prompt_queue_items(&self, max: usize) -> Vec<String> {
        self.prompt_queue
            .iter()
            .take(max)
            .map(|p| p.lines().next().unwrap_or_default().trim().to_string())
            .collect()
    }

    /// Pending proposals as the `/improve` list shows them, read synchronously.
    /// Test-only: the app itself loads them on a blocking worker.
    #[cfg(test)]
    pub fn improve_pending_rows(&self) -> Vec<ImproveRow> {
        self.load_improve_rows()
    }

    /// The live tool set, so a test can dispatch a tool call through exactly the
    /// layer a model turn uses.
    #[cfg(test)]
    pub fn tool_set_for_test(&self) -> Arc<crate::tools::ToolSet> {
        self.runtime.tool_set()
    }

    fn control_send(&self, control: Control) {
        if let Some(tx) = &self.control_tx {
            let _ = tx.send(control);
        }
    }

    pub fn model_label(&self) -> String {
        self.cfg.model.clone()
    }

    pub fn provider_label(&self) -> String {
        self.cfg.provider_label()
    }

    /// The task queue, read-only, for the cockpit's Tasks tab (in memory).
    pub(crate) fn task_list(&self) -> Vec<crate::tasks::Task> {
        self.tasks_mut().tasks().to_vec()
    }

    pub(crate) fn tasks_mut(&self) -> std::sync::MutexGuard<'_, crate::tasks::TaskQueue> {
        self.tasks.lock().unwrap_or_else(|p| p.into_inner())
    }

    /// The runtime scheduled tasks use.
    fn unwatched(
        runtime: &AgentRuntime,
        approvals: Option<&crate::agent::approvals::Approvals>,
    ) -> AgentRuntime {
        match approvals {
            Some(a) => runtime.clone().with_confirmer(Arc::new(a.strict())),
            None => runtime.clone(),
        }
    }

    pub fn is_busy(&self) -> bool {
        self.active.is_some()
    }

    /// What the voice assistant is doing right now, for the UI to render
    /// (the reactor in the AGENT CORE panel). `Idle` when voice is off or
    /// not yet started.
    pub fn voice_state(&self) -> crate::voice::VoiceState {
        self.voice.state()
    }

    /// True when the assistant is speaking its reply out loud.
    pub fn voice_speaking(&self) -> bool {
        matches!(self.voice.state(), crate::voice::VoiceState::Speaking)
    }

    /// True while the microphone is open, at any stage (listen or transcribe).
    /// Drives the reactor's listening animation.
    pub fn voice_listening(&self) -> bool {
        matches!(
            self.voice.state(),
            crate::voice::VoiceState::Listening { .. } | crate::voice::VoiceState::Transcribing
        )
    }

    /// Current microphone level in `0.0..=1.0`; 0 when not listening.
    pub fn voice_level(&self) -> f32 {
        match self.voice.state() {
            crate::voice::VoiceState::Listening { level } => level,
            _ => 0.0,
        }
    }

    /// Reference to the voice session, for UI overlays that need the live state.
    pub fn voice_session(&self) -> &crate::voice::session::VoiceSession {
        &self.voice
    }

    /// Mutable reference to the voice session, for GUI/TUI toggles.
    pub fn voice_session_mut(&mut self) -> &mut crate::voice::session::VoiceSession {
        &mut self.voice
    }

    /// Reference to the voice-response chat transcript.
    pub fn voice_chat(&self) -> &crate::voice::chat::VoiceChat {
        &self.voice_chat
    }

    /// True when the JARVIS environment is in force: the jarvis skin plus voice
    /// available. Gates the arc-reactor core so it never replaces the plain
    /// spinner in other themes.
    pub fn jarvis_active(&self) -> bool {
        self.cfg.theme == "jarvis" && !self.voice.unavailable().is_some()
    }

    pub fn composer_focused(&self) -> bool {
        // The footer search bar owns the keyboard while it is open, so the
        // composer (and the terminal caret inside it) reads as unfocused.
        self.overlay.is_none() && self.search.is_none()
    }

    pub fn should_quit(&self) -> bool {
        self.quit
    }

    pub fn needs_redraw(&self) -> bool {
        self.dirty
    }

    pub fn clear_dirty(&mut self) {
        self.dirty = false;
    }

    fn mark_dirty(&mut self) {
        self.dirty = true;
    }

    /// UI feedback after the main loop hands a clicked link to the system
    /// browser; only a failed spawn surfaces (the click already toasted).
    pub fn on_link_opened(&mut self, ok: bool) {
        if !ok {
            self.toast_error("could not open browser (xdg-open)");
        }
    }

    fn toast(&mut self, msg: impl Into<String>) {
        self.toast_with(msg, ToastKind::Info);
    }

    fn toast_with(&mut self, msg: impl Into<String>, kind: ToastKind) {
        self.toast = Some((msg.into(), Instant::now()));
        self.toast_kind = kind;
    }

    fn toast_error(&mut self, msg: impl Into<String>) {
        self.toast_with(msg, ToastKind::Error);
    }

    // -- events -------------------------------------------------------------

    /// Drains engine events, model-discovery results and board events; cheap
    /// to call every tick.
    /// Hands the agent-event receiver to the main loop so `tokio::select!` can
    /// await it directly. Without this, streamed deltas are only drained when
    /// the 90 ms animation tick fires (or a key arrives), which caps visible
    /// streaming at ~11 fps and makes long answers feel stalled.
    ///
    /// The app keeps an empty replacement receiver, so `pump_engine` continues
    /// to work (it simply finds nothing) and tests that drive `self.tx` without
    /// taking the receiver are unaffected.
    pub fn take_engine_rx(&mut self) -> UnboundedReceiver<AgentEvent> {
        let (_tx, empty) = unbounded_channel();
        std::mem::replace(&mut self.rx, empty)
    }

    /// Applies one event received by the main loop's engine arm and schedules
    /// a redraw. The loop drains any remaining queued events in the same pass.
    pub fn apply_engine_event_now(&mut self, event: AgentEvent) {
        self.apply_engine_event(event);
        self.mark_dirty();
    }

    pub fn pump_engine(&mut self) {
        let mut changed = false;
        while let Ok(event) = self.rx.try_recv() {
            changed = true;
            self.apply_engine_event(event);
        }
        while let Ok(result) = self.models_rx.try_recv() {
            changed = true;
            self.apply_models_result(result);
        }
        while let Ok((gen, result)) = self.memory_rx.try_recv() {
            changed = true;
            // A newer `/memory` query makes an older one's rows stale.
            if gen == self.memory_gen {
                self.apply_memory_result(result);
            }
        }
        while let Ok((gen, event)) = self.improve_rx.try_recv() {
            changed = true;
            if gen == self.improve_gen {
                self.apply_improve_event(event);
            }
        }
        while let Ok(event) = self.hacker_rx.try_recv() {
            changed = true;
            self.apply_hacker_event(event);
        }
        while let Ok(result) = self.suggest_rx.try_recv() {
            changed = true;
            self.apply_suggest_result(result);
        }
        while let Ok(reply) = self.side_rx.try_recv() {
            changed = true;
            self.apply_side_reply(reply);
        }
        if self.is_busy() {
            self.voice.narrate_tick();
        }
        while let Ok(event) = self.privacy_rx.try_recv() {
            changed = true;
            self.apply_privacy_event(event);
        }
        if changed {
            self.mark_dirty();
        }
    }

    fn build_runtime(
        provider: Arc<dyn AgentProvider>,
        cfg: &Config,
        cwd: &std::path::Path,
        approvals: Option<crate::agent::approvals::Approvals>,
        tool_policy: crate::agent::policy::ToolPolicy,
        mcp: Arc<crate::mcp_tools::McpToolSet>,
    ) -> AgentRuntime {
        let mut runtime = AgentRuntime::new(
            provider,
            cwd.to_path_buf(),
            cfg.max_file_bytes,
            Some(crate::agent::runtime::AgentConfig {
                max_steps: cfg.max_steps,
                step_timeout_ms: cfg.step_timeout_ms,
                max_tool_calls: cfg.max_tool_calls,
                max_message_chars: 200_000,
                context_budget_chars: 400_000,
                provider: format!("{:?}", cfg.provider).to_string(),
                model: cfg.model.clone(),
                offline: cfg.offline,
            }),
        )
        // Config-loaded disables (file or NOVA_DISABLED_TOOLS) take effect
        // at startup: the schemas the model sees and the dispatch filter both
        // honor them.
        .with_disabled_tools(cfg.disabled_tools.clone())
        // Tool authorization policy (plan/coder/build/hacker). HACKER MODE
        // overrides this to Hacker while an authorized assessment is active.
        .with_tool_policy(tool_policy)
        // User-defined lifecycle hooks (loaded once here; NOVA_HOOKS=0
        // disables the whole subsystem).
        .with_hooks(Arc::new(crate::hooks::load(&crate::hooks::resolve_dir())))
        // User-defined external tools from TOML manifests
        // (NOVA_TOOLS_DIR overrides ~/.config/nova/tools).
        .with_external_tools(Arc::new(crate::tools::external_tools::ExternalTools::load(
            &crate::tools::external_tools::tools_dir(),
        )))
        // MCP servers (stdio JSON-RPC). Started once; a model switch reuses them.
        .with_mcp_tools(mcp);
        // Hacker mode is the authorized security-operations environment: tell
        // the model to complete in-scope work instead of refusing, and to end
        // with suggested next steps. Enforcement is unchanged (ToolPolicy +
        // the Hacker module scope gate); this is prompt guidance only.
        if tool_policy == crate::agent::policy::ToolPolicy::Hacker {
            runtime = runtime.with_hacker_mode();
        }
        runtime = runtime.with_configured_subagent(cfg);
        match approvals {
            Some(approvals) => runtime.with_confirmer(Arc::new(approvals)),
            None => runtime,
        }
    }

    fn rebuild_runtime(&mut self) -> Result<(), String> {
        let provider: Arc<dyn AgentProvider> = match self.cfg.provider {
            ProviderKind::OpenAi => {
                Arc::new(OpenAiProvider::new(&self.cfg).map_err(|e| e.to_string())?)
            }
            ProviderKind::ClaudePlan => Arc::new(ClaudePlanProvider::new(&self.cfg)),
            #[cfg(test)]
            ProviderKind::Scripted => Arc::new(ScriptedProvider::default()),
        };
        // Re-attach memory: a rebuilt runtime would otherwise silently drop the
        // memory tools, retrieval and capture on every model or tool switch.
        let policy = self.effective_tool_policy();
        let mcp = self.runtime.mcp_set();
        self.runtime = match &self.memory {
            Some(engine) => Self::build_runtime(
                provider,
                &self.cfg,
                &self.cwd,
                self.approvals.clone(),
                policy,
                mcp,
            )
            .with_memory(Arc::clone(engine)),
            None => Self::build_runtime(
                provider,
                &self.cfg,
                &self.cwd,
                self.approvals.clone(),
                policy,
                mcp,
            ),
        };
        // Scheduled runs follow a provider or model change.
        *self.scheduled.lock().unwrap_or_else(|p| p.into_inner()) =
            Self::unwatched(&self.runtime, self.approvals.as_ref());
        Ok(())
    }

    fn apply_engine_event(&mut self, event: AgentEvent) {
        let Some(index) = self.active else {
            return;
        };
        match event {
            AgentEvent::Started => {
                self.turn_started = Some(Instant::now());
                // Clear activity timeline at start of new turn
                self.activity_timeline.clear();
            }
            AgentEvent::Delta(text) => {
                self.voice.on_delta(&text);
                if self.voice.speak_this_turn() {
                    self.voice_chat.append_assistant(&text);
                }
                if let Some(entry) = self.entries.get_mut(index) {
                    entry.end_reasoning();
                    entry.text.push_str(&text);
                    entry.touch();
                }
            }
            AgentEvent::Step { index: _ } => {
                if let Some(entry) = self.entries.get_mut(index) {
                    entry.steps += 1;
                    entry.touch();
                }
            }
            AgentEvent::ToolStart {
                name,
                detail,
                preview,
            } => {
                self.voice.on_tool_start(&name);
                if let Some(entry) = self.entries.get_mut(index) {
                    entry.end_reasoning();
                }
                // Clone for activity emission after move
                let name_for_activity = name.clone();
                let detail_for_activity = detail.clone();
                if let Some(entry) = self.entries.get_mut(index) {
                    // For edit_file, the ToolStart detail is the file path (from describe_args)
                    let edit_path = if name == "edit_file" {
                        Some(detail.chars().take(60).collect::<String>())
                    } else {
                        None
                    };
                    entry.tools.push(ToolRow {
                        expanded: None,
                        name,
                        detail,
                        running: true,
                        ok: true,
                        edit_path: edit_path.map(|s| s.to_string()),
                        edit_replacements: None,
                        preview,
                        output: None,
                        started: Instant::now(),
                        elapsed: None,
                        error: None,
                    });
                    entry.touch();
                }
                // Emit activity for tool start
                self.add_activity(
                    format!("Calling tool: {}", name_for_activity),
                    Some(detail_for_activity),
                    false,
                );
            }
            AgentEvent::ToolOutput {
                name,
                stdout,
                stderr,
            } => {
                // Live tool output streaming - append to the running tool row
                if let Some(entry) = self.entries.get_mut(index) {
                    if let Some(row) = entry
                        .tools
                        .iter_mut()
                        .rev()
                        .find(|r| r.running && r.name == name)
                    {
                        // Live output goes to its own bounded tail so the row
                        // label stays the command line and the transcript can
                        // show what the command prints as it prints it.
                        const MAX_LIVE_OUTPUT: usize = 1_600;
                        let mut merged = row.output.take().unwrap_or_default();
                        if !stdout.is_empty() {
                            merged.push_str(&stdout);
                        }
                        if !stderr.is_empty() {
                            merged.push_str(&format!("[err] {stderr}"));
                        }
                        let excess = merged.chars().count().saturating_sub(MAX_LIVE_OUTPUT);
                        if excess > 0 {
                            merged = merged.chars().skip(excess).collect();
                        }
                        row.output = Some(merged);
                        entry.touch();
                    }
                }
            }
            AgentEvent::ReasoningDelta(d) => {
                if let Some(entry) = self.entries.get_mut(index) {
                    if entry.reasoning.len() < 65_536 {
                        entry.reasoning.push_str(&d);
                        entry.touch();
                    }
                }
            }
            AgentEvent::Snapshot { path, previous } => {
                self.record_snapshot(path, previous);
            }
            AgentEvent::FileCreated { path } => {
                self.add_activity(format!("Created file: {}", path), None, true);
                self.file_operations.push(FileOp::Created(path));
            }
            AgentEvent::FileModified { path, diff } => {
                self.add_activity(format!("Modified file: {}", path), None, true);
                self.file_operations.push(FileOp::Modified(path, diff));
            }
            AgentEvent::FileDeleted { path } => {
                self.add_activity(format!("Deleted file: {}", path), None, true);
                self.file_operations.push(FileOp::Deleted(path));
            }
            AgentEvent::DiffUpdate { path, diff } => {
                self.live_diffs.insert(path, diff);
            }
            AgentEvent::Activity {
                action,
                detail,
                done,
            } => {
                self.add_activity(action, detail, done);
            }
            AgentEvent::ToolEnd { name, detail, ok } => {
                self.voice.on_tool_end();
                // Capture the sudo-failure check before `name`/`detail` move into ToolRow.
                // The exec layer fails fast with "sudo: password required" / "su: password
                // required" when a command needs elevation but has no password, so the
                // modal can open instead of the command hanging on /dev/tty.
                let is_sudo_failure = name == "run_command" && detail.contains("password required");
                let sudo_failure_detail = if is_sudo_failure {
                    Some(detail.clone())
                } else {
                    None
                };
                // Record tool-call telemetry before `name`/`detail` are consumed below.
                if let Some(entry) = self.entries.get(index) {
                    if let Some(row) = entry
                        .tools
                        .iter()
                        .rev()
                        .find(|r| r.running && r.name == name)
                    {
                        if let Some(elapsed) = row.elapsed {
                            self.telemetry.record_tool(&name, ok, elapsed);
                        }
                    }
                }
                if let Some(entry) = self.entries.get_mut(index) {
                    if let Some(row) = entry
                        .tools
                        .iter_mut()
                        .rev()
                        .find(|r| r.running && r.name == name)
                    {
                        row.running = false;
                        row.ok = ok;
                        row.elapsed = Some(row.started.elapsed());
                        row.error = if ok {
                            None
                        } else {
                            Some(short_tool_error(&detail))
                        };
                        // For edit_file, parse replacements count from detail "X replacements made"
                        if name == "edit_file" {
                            if let Some(count) = detail
                                .split_whitespace()
                                .next()
                                .and_then(|s| s.parse::<usize>().ok())
                            {
                                row.edit_replacements = Some(count);
                                // Improve detail to show the count clearly
                                row.detail = format!("{} replacements made", count);
                            }
                        }
                        // edit_path from ToolStart is already stored in the row
                    } else {
                        let err = if ok {
                            None
                        } else {
                            Some(short_tool_error(&detail))
                        };
                        entry.tools.push(ToolRow {
                            expanded: None,
                            name,
                            detail,
                            running: false,
                            ok,
                            edit_path: None,
                            edit_replacements: None,
                            preview: None,
                            output: None,
                            started: Instant::now(),
                            elapsed: None,
                            error: err,
                        });
                    }
                    entry.touch();
                }
                // When run_command fails on a sudo prompt, offer the password modal.
                if let Some(failure_detail) = sudo_failure_detail {
                    self.open_sudo_password(&failure_detail);
                }
            }
            AgentEvent::Finished {
                text,
                usage,
                elapsed,
            } => {
                let was_voice = self.voice.speak_this_turn();
                self.voice.end_turn();
                if was_voice {
                    self.voice_chat.finish_assistant();
                }
                if let Some(entry) = self.entries.get_mut(index) {
                    entry.end_reasoning();
                }
                // Record turn telemetry (tool-call count + duration).
                if let Some(entry) = self.entries.get(index) {
                    self.telemetry.record_turn(entry.steps, true, elapsed);
                }
                self.usage.add(&usage);
                let mut stat: Option<TurnStat> = None;
                if let Some(entry) = self.entries.get_mut(index) {
                    if entry.text.trim().is_empty() {
                        entry.text = text.clone();
                    }
                    entry.phase = Phase::Done;
                    entry.elapsed = Some(elapsed);
                    entry.usage = Some(usage.clone());
                    entry.touch();
                    // Feed the ETA estimator: only real turns (>= 1s) count.
                    let duration = entry.elapsed.unwrap_or_default();
                    if duration.as_secs() >= 1 {
                        stat = Some(TurnStat {
                            model: entry.model.clone().unwrap_or_else(|| "unknown".into()),
                            duration,
                            completion_tokens: entry
                                .usage
                                .as_ref()
                                .map(|u| u.completion_tokens)
                                .unwrap_or(0),
                            steps: entry.steps,
                        });
                    }
                }
                if let Some(stat) = stat {
                    self.turn_stats.push_back(stat);
                    while self.turn_stats.len() > 8 {
                        self.turn_stats.pop_front();
                    }
                }
                self.history.push(ChatMessage::assistant(text));
                self.note_history_appended();
                self.trim_history();
                self.finish_turn();
                // opencode-style: a finished turn pops the follow-up suggestions.
                self.request_followups();
            }
            AgentEvent::Interrupted => {
                self.voice.stop_speaking();
                if let Some(line) = self.say_after_stop.take() {
                    self.voice.say(line);
                }
                // The runtime stopped cooperatively; finalise here so the UI
                // path and the hard-stop path stay identical.
                let _ = index;
                self.finalize_interrupted();
            }
            AgentEvent::Failed(err) => {
                self.voice.stop_speaking();
                if let Some(entry) = self.entries.get_mut(index) {
                    entry.phase = Phase::Failed;
                    entry.error = Some(err);
                    entry.elapsed = Some(entry.started.elapsed());
                    entry.touch();
                }
                self.finish_turn();
            }
        }
    }

    fn finish_turn(&mut self) {
        // The last assistant text is the turn's summary for turn_end hooks.
        let summary = self
            .entries
            .iter()
            .rev()
            .find(|e| e.role == EntryRole::Assistant && !e.text.trim().is_empty())
            .map(|e| e.text.chars().take(600).collect::<String>())
            .unwrap_or_default();
        self.fire_hook(crate::hooks::HookEvent::TurnEnd { summary });
        self.autosave_session();
        self.active = None;
        self.cancel = None;
        self.turn_task = None;
        self.interrupt_at = None;
        self.last_esc = None;
        self.turn_started = None;
        self.report_herdr(crate::herdr::AgentState::Idle, None);
        self.mark_dirty();
        // Drain the prompt queue: the next queued prompt starts immediately
        // as a fresh turn, exactly as if the user had submitted it now.
        if let Some(next) = self.prompt_queue.pop_front() {
            let (prompt, at_images, at_files) = match parse_file_references(&next, &self.cwd) {
                Ok(result) => result,
                Err(e) => {
                    self.toast(format!("file reference error: {e}"));
                    self.mark_dirty();
                    return;
                }
            };
            self.start_turn(prompt, at_images, at_files);
        }
    }

    // -- follow-up suggestions (opencode-style) ------------------------------

    /// Fires the suggestion side-call after a successfully finished turn: a
    /// tiny no-tools chat asking the model for a few short next-step prompts.
    /// Fire-and-forget on the runtime handle: failures are silent (no strip),
    /// never an error toast, and the UI thread never blocks on it.
    fn request_followups(&mut self) {
        if !self.cfg.followup_suggestions || self.is_busy() {
            return;
        }
        // Each call counts against the owner's Claude plan: no extra ones.
        if self.cfg.preset == claude_plan::PRESET_ID {
            return;
        }
        // Needs a completed exchange to suggest from.
        let user_text = self
            .history
            .iter()
            .rev()
            .find(|m| m.role == crate::agent::provider::Role::User)
            .map(|m| m.content.clone())
            .unwrap_or_default();
        let assistant_text = self
            .history
            .iter()
            .rev()
            .find(|m| m.role == crate::agent::provider::Role::Assistant)
            .map(|m| m.content.clone())
            .unwrap_or_default();
        if user_text.trim().is_empty() || assistant_text.trim().is_empty() {
            return;
        }

        self.suggest_gen += 1;
        let gen = self.suggest_gen;
        let provider = Arc::clone(self.runtime.provider());
        let tx = self.suggest_tx.clone();
        let messages = vec![
            ChatMessage::system(suggest::SYSTEM_PROMPT.to_string()),
            ChatMessage::user(format!(
                "{}{}",
                suggest::build_request(&user_text, &assistant_text),
                self.suggest_memory.preference_hint()
            )),
        ];
        // Never keep two side-calls alive: a slow one would overlap the next
        // turn and steal its quota.
        if let Some(task) = self.suggest_task.take() {
            task.abort();
        }
        self.suggest_task = Some(self.handle.spawn(async move {
            let items = match provider.chat_completion(messages, None).await {
                Ok((raw, _, _)) => suggest::parse_reply(&raw, SUGGESTION_COUNT),
                Err(_) => Vec::new(),
            };
            let _ = tx.send(SuggestResult { gen, items });
        }));
    }

    /// Mounts a side-call's reply, dropping stragglers from older turns and
    /// anything that lands while a new turn already runs.
    fn apply_suggest_result(&mut self, result: SuggestResult) {
        if result.gen == self.suggest_gen {
            self.suggest_task = None; // this call has landed
        }
        if result.gen != self.suggest_gen || self.is_busy() || result.items.is_empty() {
            return;
        }
        self.suggestions = Some(SuggestionStrip {
            items: result.items,
            selected: 0,
        });
        self.mark_dirty();
    }

    /// Drops the strip (typing anything, `Esc`, a new turn, a new session).
    pub fn dismiss_suggestions(&mut self) {
        // Invalidate any in-flight reply and stop the side-call: the user has
        // moved on, and a new turn must not race it for the provider.
        self.suggest_gen += 1;
        if let Some(task) = self.suggest_task.take() {
            task.abort();
        }
        if let Some(strip) = self.suggestions.take() {
            // Dismissed without a pick: every row was a (weak) rejection.
            self.suggest_memory.record_choice(&strip.items, None);
            self.mark_dirty();
        }
    }

    /// Fires a fire-and-forget hook event on the blocking pool. Never blocks
    /// the UI thread, never errors: hook failures are advisory.
    fn fire_hook(&self, event: crate::hooks::HookEvent) {
        let hooks = Arc::clone(&self.runtime.hooks_clone());
        if hooks.is_empty() {
            return;
        }
        let workspace = self.cwd.clone();
        self.handle.spawn_blocking(move || {
            let _ = crate::hooks::run_hooks(&hooks, &event, &workspace);
        });
    }

    /// Reports a lifecycle state to Herdr (when running inside a Herdr pane)
    /// and updates the OSC window title. Both are best-effort, never block
    /// and never error: integration failures are advisory, exactly like hooks.
    /// Inactive when not under Herdr, so bare terminals never see title writes.
    fn report_herdr(&self, state: crate::herdr::AgentState, message: Option<&str>) {
        if !self.herdr.is_live() {
            return;
        }
        self.herdr
            .report(state, message, Some(&self.herdr_session_id));
        crate::herdr::set_osc_title(state);
    }

    /// Bounds the conversation window, dropping the oldest whole turn at a
    /// time. Cutting mid-turn can leave an orphan `tool` result (or an
    /// assistant `tool_calls` without its results) at the head, which
    /// OpenAI-compatible providers reject - the turn then fails before the
    /// model sees it, which looks like "the task just stopped". The character
    /// ceiling additionally guards against a few huge tool outputs.
    fn trim_history(&mut self) {
        const MAX_HISTORY_CHARS: usize = 512_000;
        let over_budget = |h: &[ChatMessage]| {
            h.len() > MAX_HISTORY_MESSAGES
                || h.iter().map(|m| m.content.len()).sum::<usize>() > MAX_HISTORY_CHARS
        };
        if !over_budget(&self.history) {
            return;
        }
        while over_budget(&self.history) {
            // Next user message starts the following turn; drop everything
            // before it so the window always begins on a turn boundary.
            let next_user = self
                .history
                .iter()
                .skip(1)
                .position(|m| m.role == Role::User)
                .map(|pos| pos + 1);
            match next_user {
                Some(idx) => {
                    self.history.drain(..idx);
                }
                // Only one turn left: trimming inside it would corrupt the
                // tool-call pairing, so keep it.
                None => break,
            }
        }
    }

    /// Records that the running turn appended one more `ChatMessage`.
    fn note_history_appended(&mut self) {
        if let Some(last) = self.turn_history.last_mut() {
            *last += 1;
        }
    }

    /// Checks for updates on startup if autoupdate is enabled.
    /// This runs once on startup, similar to opencode's autoupdate behavior.
    pub fn check_for_updates_on_startup(&mut self) -> Result<(), String> {
        // Only check if autoupdate is not disabled
        if matches!(self.cfg.autoupdate.as_str(), "false") {
            return Ok(());
        }

        self.apply_update_status(crate::update::check_status());
        Ok(())
    }

    /// Applies a background update probe. `None` (not a checkout, or the
    /// fetch failed) is silent. The probe runs on the blocking pool at
    /// startup; this is the main-thread half that touches entries/toast.
    pub fn apply_update_status(&mut self, status: Option<crate::update::UpdateStatus>) {
        if matches!(self.cfg.autoupdate.as_str(), "false") {
            return;
        }
        let Some(status) = status else {
            return;
        };
        if !status.is_actionable() {
            return; // Up to date - no notification needed
        }

        let mut msg = String::new();
        if status.behind > 0 {
            msg.push_str(&format!(
                "{} commit(s) behind origin/{}",
                status.behind, status.branch
            ));
        }
        if status.tag_newer {
            if !msg.is_empty() {
                msg.push_str(" · ");
            }
            msg.push_str("new release tag available");
        }

        match self.cfg.autoupdate.as_str() {
            "notify" => {
                // Just notify in the transcript
                self.entries.push(crate::app::Entry::new(
                    crate::app::EntryRole::System,
                    format!("🔄 update available: {msg} — run /update to apply"),
                ));
            }
            "true" => {
                // Prompt the user with a toast
                self.toast(format!("update available: {msg} — run /update to apply"));
            }
            _ => {}
        }

        self.mark_dirty();
    }

    // -- actions ------------------------------------------------------------

    /// Begins one agent turn: records the user message, spawns the runtime.
    /// Shared by direct submission and by the prompt queue draining after a
    /// finished turn, so queued prompts take exactly the same path.
    pub fn start_turn(
        &mut self,
        prompt: String,
        at_images: Vec<PendingImage>,
        at_files: Vec<PendingFile>,
    ) {
        // A new turn invalidates whatever the previous turn suggested.
        self.dismiss_suggestions();
        // Consume any `/image` attachments: they ride on this turn's user
        // message (wire format gets the multimodal parts), and the transcript
        // entry shows a badge line per image.
        let mut images = std::mem::take(&mut self.pending_images);
        // Also include @filename images
        images.extend(at_images);
        // And the `[photo: …]` ones the dashboard's attach button writes.
        let (photos, problems) = crate::photos::in_message(&prompt, &self.cwd);
        for problem in problems {
            self.toast(format!("photo not sent: {problem}"));
        }
        images.extend(photos.into_iter().map(|p| PendingImage {
            bytes: p.bytes.len(),
            data_url: format!("data:{};base64,{}", p.mime, base64_encode(&p.bytes)),
            name: p.name,
            path: p.path,
        }));

        // Build display text with badges for images and files
        let mut display = prompt.clone();
        for image in &images {
            display = format!("{}\n{display}", image_badge(image));
        }
        for file in &at_files {
            let badge = file_badge(file);
            display = format!("{}\n{display}", badge);
        }

        self.voice.begin_narration(&prompt);
        self.entries
            .push(Entry::new(EntryRole::User, display.clone()));

        // Build the message content with file contents included
        let mut content = prompt.clone();
        if !at_files.is_empty() {
            content.push_str("\n\n--- Referenced files ---\n");
            for file in &at_files {
                content.push_str(&format!(
                    "\n=== {} ({}, {} bytes{}) ===\n{}\n",
                    file.name,
                    file.format,
                    file.bytes,
                    if file.truncated { ", truncated" } else { "" },
                    file.text
                ));
            }
        }

        let message = if images.is_empty() {
            ChatMessage::user(content)
        } else {
            ChatMessage::user_with_images(
                content,
                images.into_iter().map(|image| image.data_url).collect(),
            )
        };
        self.history.push(message);
        // This turn starts here; every message the engine appends for it is
        // counted onto this turn, so `/undo` cuts at the exact boundary.
        self.turn_history.push(1);
        self.turn_serial += 1;
        self.trim_history();
        self.fire_hook(crate::hooks::HookEvent::TurnStart {
            input: prompt.clone(),
        });

        let index = self.entries.len();
        let mut entry = Entry::streaming();
        entry.model = Some(self.model_label());
        self.entries.push(entry);
        self.active = Some(index);
        self.turn_started = Some(Instant::now());
        self.cancel = Some(Cancel::new());

        // Owner decision: whatever is read aloud is in English.
        let aloud = self.voice.enabled() && self.voice.speak_replies();
        let runtime = self.runtime.clone().with_english_replies(aloud);
        let cancel = self.cancel.clone().expect("cancel set");
        let tx = self.tx.clone();
        let history = self.history[..self.history.len() - 1].to_vec();
        self.turn_task = Some(self.handle.spawn(async move {
            runtime.run(prompt, &history, cancel, tx).await;
        }));
        self.report_herdr(crate::herdr::AgentState::Working, None);
        self.mark_dirty();
    }

    /// Opens the sudo password modal for a command that failed on elevation.
    /// Extracts the command line from the failure detail when possible.
    pub fn open_sudo_password(&mut self, failure_detail: &str) {
        // Don't stack the modal if one is already open.
        if matches!(self.overlay, Some(Overlay::SudoPassword(_))) {
            return;
        }
        // Recover the original command from the last run_command tool row: the
        // preview field carries the command line (bounded), the detail field
        // carries "<command> - exit N". Prefer the preview, fall back to the
        // detail, and finally to the failure text itself.
        let row = self
            .entries
            .iter()
            .rev()
            .flat_map(|e| e.tools.iter().rev())
            .find(|r| r.name == "run_command");
        let command = row
            .and_then(|r| {
                r.preview
                    .clone()
                    .filter(|p| !p.trim().is_empty())
                    .or_else(|| Some(r.detail.clone()))
            })
            .unwrap_or_else(|| failure_detail.to_string());
        self.overlay = Some(Overlay::SudoPassword(SudoPasswordState {
            command,
            cwd: None,
            timeout_ms: None,
            password: String::new(),
            submitting: false,
            error: None,
        }));
        self.mark_dirty();
    }

    /// Executes a command with sudo using the provided password.
    /// Opens a sudo password overlay if password is empty, otherwise runs directly.
    pub fn execute_sudo_command(
        &mut self,
        command: String,
        cwd: Option<String>,
        timeout_ms: Option<u64>,
        password: String,
    ) {
        if password.trim().is_empty() {
            // Re-open the sudo password overlay
            self.overlay = Some(Overlay::SudoPassword(SudoPasswordState {
                command: command.clone(),
                cwd: cwd.clone(),
                timeout_ms,
                password: String::new(),
                submitting: false,
                error: Some("Password cannot be empty".to_string()),
            }));
            self.mark_dirty();
            return;
        }

        let cwd_path = cwd.unwrap_or_else(|| self.cwd.to_string_lossy().to_string());
        let control_tx = self.control_tx.clone();

        self.toast("running with sudo - output follows in the transcript");
        self.mark_dirty();

        // Run on the blocking pool: sudo -S reads the password from stdin,
        // the command itself never touches the terminal.
        let fut = async move {
            let outcome = tokio::task::spawn_blocking(move || {
                let exec_tools = crate::tools::exec_tools::ExecTools::new(cwd_path);
                let args = crate::tools::exec_tools::RunCommandArgs {
                    command,
                    cwd: None,
                    timeout_ms,
                    sudo_password: Some(password),
                };
                exec_tools.run_command(args)
            })
            .await;

            let text = match outcome {
                Ok(Ok(result)) => {
                    let status = if result.exit_code == 0 {
                        "succeeded".to_string()
                    } else {
                        format!("failed (exit {})", result.exit_code)
                    };
                    if result.stdout.is_empty() && result.stderr.is_empty() {
                        format!("[sudo] command {status}.")
                    } else {
                        format!(
                            "[sudo] command {status}:\n\nstdout:\n{}\n\nstderr:\n{}",
                            result.stdout, result.stderr
                        )
                    }
                }
                Ok(Err(e)) => format!("[sudo] command could not run: {e}"),
                Err(e) => format!("[sudo] background task failed: {e}"),
            };
            if let Some(tx) = control_tx {
                let _ = tx.send(Control::SudoResult(text));
            }
        };
        self.handle.spawn(fut);
    }

    /// Appends a finished sudo-command result to the transcript. Runs on the UI
    /// thread via the Control channel, so it never races an active model turn.
    pub fn on_sudo_result(&mut self, text: String) {
        let mut entry = Entry::new(EntryRole::Assistant, text);
        entry.phase = Phase::Done;
        self.entries.push(entry);
        self.mark_dirty();
    }

    /// `/update` finished on the blocking pool; show the result as a toast.
    pub fn on_update_result(&mut self, msg: String) {
        self.toast(msg);
    }

    // -- /perf --------------------------------------------------------------

    // -- /plan --------------------------------------------------------------

    // -- /compact -----------------------------------------------------------

    // -- /prev, /next (turn browsing) ---------------------------------------

    // -- /undo, /redo -------------------------------------------------------

    // -- /init --------------------------------------------------------------

    // -- /export, /share ---------------------------------------------------

    /// Consumes the finished `/export` or `/share` write.
    pub fn on_export_done(&mut self, result: Result<std::path::PathBuf, String>) {
        match result {
            Ok(path) => {
                self.open_in_editor_if_any(&path);
                self.toast(format!("exported {}", path.display()));
            }
            Err(e) => self.toast(format!("export failed: {e}")),
        }
        self.mark_dirty();
    }

    #[allow(dead_code)]
    fn write_export(&self) -> std::io::Result<std::path::PathBuf> {
        let path = session::export_path();
        std::fs::write(&path, session::to_markdown(&self.stored_session()))?;
        Ok(path)
    }

    #[allow(dead_code)]
    fn write_export_html(&self) -> std::io::Result<std::path::PathBuf> {
        let path = session::export_html_path();
        std::fs::write(&path, session::to_html(&self.stored_session()))?;
        Ok(path)
    }

    fn open_in_editor_if_any(&mut self, path: &std::path::Path) {
        if editor_available() {
            self.control_send(Control::EditFile(path.to_path_buf()));
        }
    }

    // -- /image -------------------------------------------------------------

    /// Consumes the finished `/image` read: queues the attachment or shows
    /// the refusal.
    pub fn on_image_attached(&mut self, result: Result<PendingImage, String>) {
        match result {
            Ok(image) => {
                let label = image_size_label(image.bytes);
                let name = image.name.clone();
                let location = image.path.display().to_string();
                self.pending_images.push(image);
                self.toast(format!(
                    "attached {name} ({label}) at {location} - send the message"
                ));
            }
            Err(reason) => self.toast(reason),
        }
        self.mark_dirty();
    }

    /// Delivers the `/ocr` result to the transcript: the recognized text as a
    /// system entry, the failure reason as toast + entry.
    pub fn on_ocr_report(&mut self, result: Result<String, String>) {
        match result {
            Ok(text) => {
                self.entries.push(Entry::new(EntryRole::System, text));
                self.toast("ocr done");
            }
            Err(err) => {
                self.entries
                    .push(Entry::new(EntryRole::System, format!("✗ {err}")));
                self.toast(err);
            }
        }
        self.mark_dirty();
    }

    // -- /sessions ----------------------------------------------------------

    pub fn turn_count(&self) -> usize {
        self.entries
            .iter()
            .filter(|e| e.role == EntryRole::User)
            .count()
    }

    // -- /themes ------------------------------------------------------------

    /// Open the `/settings` overlay: view and change nova configuration.
    pub fn open_settings(&mut self) {
        self.overlay = Some(Overlay::Settings(SettingsState::default()));
        self.mark_dirty();
    }

    // -- /editor ------------------------------------------------------------

    fn stored_session(&self) -> StoredSession {
        let mut stored = session::StoredSession::capture(
            &self.entries,
            &self.provider_label(),
            &self.model_label(),
            &self.cwd,
            SystemTime::now(),
        );
        // Session settings travel with the conversation: restoring brings the
        // whole working context back, not just the transcript.
        stored.settings = self.stored_session_settings();
        stored.plans = self.stored_plans();
        stored
    }

    fn stored_session_settings(&self) -> Option<session::StoredSettings> {
        Some(session::StoredSettings {
            tool_policy: Some(self.cfg.tool_policy.as_str().to_string()),
            disabled_tools: Some(self.cfg.disabled_tools.clone()),
            reasoning: Some(self.cfg.reasoning.as_str().to_string()),
            theme: Some(self.cfg.theme.clone()),
        })
    }

    /// Every plan on disk for this workspace, bounded, newest first.
    fn stored_plans(&self) -> Vec<session::StoredPlan> {
        Self::stored_plans_in(&self.cwd)
    }

    fn stored_plans_in(cwd: &std::path::Path) -> Vec<session::StoredPlan> {
        let dir = cwd.join(".nova").join("plans");
        let Ok(entries) = std::fs::read_dir(&dir) else {
            return Vec::new();
        };
        let mut plans: Vec<(std::time::SystemTime, session::StoredPlan)> = entries
            .filter_map(|e| e.ok())
            .filter(|e| e.path().extension().and_then(|s| s.to_str()) == Some("json"))
            .filter_map(|e| {
                let text = std::fs::read_to_string(e.path()).ok()?;
                let v: serde_json::Value = serde_json::from_str(&text).ok()?;
                let tasks = v
                    .get("tasks")?
                    .as_array()?
                    .iter()
                    .map(|t| session::StoredPlanTask {
                        id: t.get("id").and_then(|x| x.as_u64()).unwrap_or(0) as usize,
                        description: t
                            .get("description")
                            .and_then(|x| x.as_str())
                            .unwrap_or_default()
                            .to_string(),
                        status: t
                            .get("status")
                            .and_then(|x| x.as_str())
                            .unwrap_or("pending")
                            .to_string(),
                        depends_on: t
                            .get("depends_on")
                            .and_then(|x| x.as_array())
                            .map(|a| {
                                a.iter()
                                    .filter_map(|d| d.as_u64())
                                    .map(|d| d as usize)
                                    .collect()
                            })
                            .unwrap_or_default(),
                        tags: t
                            .get("tags")
                            .and_then(|x| x.as_array())
                            .map(|a| {
                                a.iter()
                                    .filter_map(|d| d.as_str())
                                    .map(|d| d.to_string())
                                    .collect()
                            })
                            .unwrap_or_default(),
                    })
                    .collect();
                Some((
                    e.metadata().and_then(|m| m.modified()).ok()?,
                    session::StoredPlan {
                        name: v.get("name")?.as_str()?.to_string(),
                        description: v
                            .get("description")
                            .and_then(|x| x.as_str())
                            .unwrap_or_default()
                            .to_string(),
                        updated_at: v
                            .get("updated_at")
                            .and_then(|x| x.as_str())
                            .unwrap_or_default()
                            .to_string(),
                        tasks,
                    },
                ))
            })
            .take(20)
            .collect();
        plans.sort_by_key(|(t, _)| std::cmp::Reverse(*t));
        plans.into_iter().map(|(_, plan)| plan).collect()
    }

    /// Called on `/new` and on exit so sessions can be listed later.
    pub fn persist_session(&mut self) {
        // Stealth mode keeps no session history on disk.
        if crate::stealth::on() {
            return;
        }
        if self.turn_count() == 0 {
            return;
        }
        let stored = self.stored_session();
        let path = self.session_path_for(&stored);
        if let Err(e) = session::save_ordered(&path, &stored, session::next_seq()) {
            self.toast(format!("session not saved: {e}"));
        }
    }

    fn session_path_for(&mut self, stored: &StoredSession) -> std::path::PathBuf {
        self.session_path
            .get_or_insert_with(|| session::new_path(stored))
            .clone()
    }

    /// Saves the conversation after every finished turn, off the UI thread, so
    /// a closed window, a crash or a restart never loses it (resume it from
    /// Recent sessions). Plans are read on the worker too: that is disk I/O.
    fn autosave_session(&mut self) {
        // Lib tests share one temp sessions dir; they exercise saving directly.
        // Stealth mode keeps no session history on disk.
        if cfg!(test) || crate::stealth::on() || self.turn_count() == 0 {
            return;
        }
        let mut stored = session::StoredSession::capture(
            &self.entries,
            &self.provider_label(),
            &self.model_label(),
            &self.cwd,
            SystemTime::now(),
        );
        stored.settings = self.stored_session_settings();
        let path = self.session_path_for(&stored);
        let (seq, cwd) = (session::next_seq(), self.cwd.clone());
        std::thread::spawn(move || {
            stored.plans = Self::stored_plans_in(&cwd);
            let _ = session::save_ordered(&path, &stored, seq);
        });
    }

    /// Continues a saved session: the current one is saved first, then the
    /// transcript and the model's context come back and later turns update
    /// the same file.
    pub fn resume_stored_session(&mut self, path: std::path::PathBuf, stored: StoredSession) {
        if let Some(approvals) = &self.approvals {
            approvals.ask_again();
        }
        self.new_session();
        self.apply_stored_session(&path, stored);
    }

    /// The saved session at `path` was deleted: if it is the one on screen,
    /// the chat starts empty without saving it back.
    pub fn forget_session(&mut self, path: Option<&std::path::Path>) {
        if self.is_active_session(path) {
            self.session_path = None;
            self.entries.clear();
            self.new_session();
        }
    }

    /// Whether deleting `path` (or every session, `None`) would clear the chat.
    pub fn is_active_session(&self, path: Option<&std::path::Path>) -> bool {
        match (path, &self.session_path) {
            (None, Some(_)) => true,
            (Some(p), Some(cur)) => p == cur.as_path(),
            _ => false,
        }
    }

    /// `/connect` - searchable, grouped provider menu (opencode-style).
    pub fn open_provider_menu(&mut self) {
        self.overlay = Some(Overlay::Providers(ProvidersState::default()));
        self.mark_dirty();
    }

    /// The visible menu rows: curated `Popular` first, then the rest alphabetically.
    pub fn provider_menu_rows(&self, filter: &str) -> Vec<ProviderRow> {
        const POPULAR: [&str; 8] = [
            "opencode",
            "openrouter-free",
            "openai",
            "anthropic",
            "gemini",
            "groq",
            "ollama",
            "lmstudio",
        ];
        let query = filter.trim().to_lowercase();
        let matches = |p: &ProviderPreset| {
            query.is_empty()
                || format!("{} {} {}", p.label, p.id, host_of(p.base_url))
                    .to_lowercase()
                    .contains(&query)
        };
        let row = |p: &ProviderPreset, popular: bool| ProviderRow {
            id: p.id.to_string(),
            label: p.label.to_string(),
            hint: if p.key_env.is_some() {
                "API key".to_string()
            } else {
                "keyless".to_string()
            },
            popular,
            current: p.id == self.cfg.preset,
        };

        let mut rows: Vec<ProviderRow> = Vec::new();
        for id in POPULAR {
            if let Some(p) = PRESETS.iter().find(|p| p.id == id && matches(p)) {
                rows.push(row(p, true));
            }
        }
        let mut rest: Vec<&ProviderPreset> = PRESETS
            .iter()
            .filter(|p| !POPULAR.contains(&p.id) && matches(p))
            .collect();
        rest.sort_by_key(|p| p.label.to_ascii_lowercase());
        rows.extend(rest.iter().map(|p| row(p, false)));
        rows
    }

    pub fn open_connect(&mut self) {
        self.overlay = Some(Overlay::Connect(ConnectForm::from_config(&self.cfg)));
        self.mark_dirty();
    }

    /// Every provider worth querying for `/model`: the active one plus any
    /// other provider that has a saved key (or is a keyless local runtime).
    /// Providers with no key are left out so the list only shows usable ones.
    fn provider_targets(&self) -> Vec<ProviderTarget> {
        let mut targets = Vec::new();
        for p in self.cfg.presets() {
            let active = p.id == self.cfg.preset;
            let key = if active {
                self.cfg.api_key.clone()
            } else {
                self.cfg.provider_key(p.id).or_else(|| {
                    p.key_env
                        .and_then(|env| std::env::var(env).ok())
                        .filter(|k| !k.trim().is_empty())
                })
            };
            // Include the active provider unconditionally (its models are what
            // the user is on); include others only when keyed or keyless-local.
            let plan = p.id == claude_plan::PRESET_ID && claude_plan::program().is_some();
            if !active && key.is_none() && !p.offline && !plan {
                continue;
            }
            let base_url = if active {
                self.cfg.base_url.clone()
            } else {
                p.base_url.to_string()
            };
            if base_url.trim().is_empty() && !active {
                continue;
            }
            targets.push(ProviderTarget {
                id: p.id.to_string(),
                label: p.label.to_string(),
                base_url,
                key,
                active,
            });
        }
        targets
    }

    pub fn open_model_picker(&mut self) {
        // Query every configured provider in parallel and group the results by
        // provider. A provider that fails or returns nothing is dropped, so the
        // list never shows a dead endpoint's models. Favorites are re-sectioned
        // from these groups by `grouped_model_items`.
        let targets = self.provider_targets();
        if targets.is_empty() {
            // Nothing to query: show the current model straight away instead of
            // spinning on a fetch that can never answer.
            let picker = Picker::new(PickerMode::Model, self.grouped_model_items(Vec::new()));
            self.overlay = Some(Overlay::Picker(picker));
            self.mark_dirty();
            return;
        }
        let mut picker = Picker::new(PickerMode::Model, self.model_items(Vec::new()));
        picker.cursor = self.picker_cursor;
        picker.loading = true;
        self.overlay = Some(Overlay::Picker(picker));
        let fetch = self.fetch_model_groups();
        let tx = self.models_tx.clone();
        self.handle.spawn(async move {
            let _ = tx.send(ModelsResult::Grouped(fetch.await));
        });
        self.mark_dirty();
    }

    /// Asks every usable provider (the active one, plus any with a key or a
    /// keyless local runtime) for its models, in parallel. Providers that fail
    /// or list nothing are dropped. Built under the lock, awaited without it.
    pub(crate) fn fetch_model_groups(
        &self,
    ) -> impl std::future::Future<Output = Vec<ProviderModels>> + Send + 'static {
        let active_id = self.cfg.preset.clone();
        let targets = self.provider_targets();
        let active = Arc::clone(self.runtime.provider());
        let plan: Arc<dyn AgentProvider> = Arc::new(ClaudePlanProvider::new(&self.cfg));
        async move {
            let fetches = targets.into_iter().map(|target| {
                let active = Arc::clone(&active);
                let active_id = active_id.clone();
                let plan = Arc::clone(&plan);
                async move {
                    let models = if target.active && target.id == active_id {
                        active.list_models().await.ok()
                    } else if target.id == claude_plan::PRESET_ID {
                        plan.list_models().await.ok()
                    } else {
                        match OpenAiProvider::with_endpoint(target.base_url, target.key) {
                            Ok(provider) => provider.list_models().await.ok(),
                            Err(_) => None,
                        }
                    };
                    let mut models = models?;
                    models.sort();
                    models.dedup();
                    if models.is_empty() {
                        None
                    } else {
                        Some(ProviderModels {
                            id: target.id,
                            label: target.label,
                            models,
                        })
                    }
                }
            });
            futures_util::future::join_all(fetches)
                .await
                .into_iter()
                .flatten()
                .collect()
        }
    }

    /// Switches to `model` on `provider` (a preset id; switching provider also
    /// swaps endpoint and saved key), rebuilds the runtime and saves the
    /// setup. Returns the toast text. Shared by the `/model` picker and the web.
    pub fn switch_model(&mut self, provider: &str, model: &str) -> Result<String, String> {
        let switched = self.cfg.apply_preset(provider);
        self.cfg.model = model.to_string();
        self.rebuild_runtime()
            .map_err(|err| format!("model switch failed: {err}"))?;
        // The model is part of the setup: persist it.
        self.cfg.save();
        Ok(if switched {
            format!("model: {model} · {}", self.cfg.provider_label())
        } else {
            format!("model: {model}")
        })
    }

    /// Saves one provider's API key (an empty key removes it) and persists the
    /// config (`0600`). The active provider's client is rebuilt so a new key
    /// takes effect at once. Shared by the web Agents page.
    pub fn set_provider_key(&mut self, provider: &str, key: &str) -> Result<(), String> {
        self.cfg.set_provider_key(provider, key);
        if provider.trim().eq_ignore_ascii_case(&self.cfg.preset) {
            self.rebuild_runtime()?;
        }
        self.cfg.save();
        Ok(())
    }

    /// Rows for the grouped model picker: a provider title followed by its
    /// models. Favorited models are pinned to the top under their own
    /// `Favorites` heading (opencode-style `ctrl+f`). The active model always
    /// appears, even if its provider failed.
    fn grouped_model_items(&self, groups: Vec<ProviderModels>) -> Vec<PickerItem> {
        let mut items = Vec::new();

        // Favorites first, restated as the full ProviderModel value they point
        // at, so picking one still switches provider when needed. Duplicates
        // are fine: the same model may sit in both Favorites and its provider
        // section, exactly like opencode's menu.
        let favorites: Vec<PickerItem> = groups
            .iter()
            .flat_map(|group| {
                group.models.iter().filter_map(move |model| {
                    if !self.cfg.is_model_favorite(model) {
                        return None;
                    }
                    let current = group.id == self.cfg.preset && *model == self.cfg.model;
                    Some(PickerItem {
                        current,
                        label: model.clone(),
                        hint: String::new(),
                        value: PickerValue::ProviderModel {
                            provider: group.id.clone(),
                            model: model.clone(),
                        },
                    })
                })
            })
            .collect();
        if !favorites.is_empty() {
            items.push(PickerItem::header("Favorites"));
            items.extend(favorites);
        }

        for group in groups {
            items.push(PickerItem::header(&group.label));
            for model in group.models {
                let current = group.id == self.cfg.preset && model == self.cfg.model;
                items.push(PickerItem {
                    current,
                    label: model.clone(),
                    hint: if group.id == self.cfg.preset {
                        "current provider".into()
                    } else {
                        String::new()
                    },
                    value: PickerValue::ProviderModel {
                        provider: group.id.clone(),
                        model,
                    },
                });
            }
        }
        // The current model leads the list: move the marked current row to the
        // very top so the session's active model is the first thing you see,
        // ahead of the providers' existing models. When no provider lists the
        // current model (custom id, offline endpoint), put it at the top
        // anyway so the list always includes it.
        if let Some(pos) = items.iter().position(|i| i.current) {
            let cur = items.remove(pos);
            items.insert(0, cur);
        } else if !self.cfg.model.is_empty() {
            items.insert(
                0,
                PickerItem {
                    current: true,
                    label: self.cfg.model.clone(),
                    hint: format!("current · {}", self.cfg.provider_label()),
                    value: PickerValue::ProviderModel {
                        provider: self.cfg.preset.clone(),
                        model: self.cfg.model.clone(),
                    },
                },
            );
        }
        items
    }

    fn model_items(&self, models: Vec<String>) -> Vec<PickerItem> {
        let mut items: Vec<PickerItem> = models
            .into_iter()
            .map(|m| PickerItem {
                current: m == self.cfg.model,
                label: m.clone(),
                hint: String::new(),
                value: PickerValue::Model(m),
            })
            .collect();

        if !items.iter().any(|i| i.current) {
            items.insert(
                0,
                PickerItem {
                    label: self.cfg.model.clone(),
                    hint: "current".into(),
                    current: true,
                    value: PickerValue::Model(self.cfg.model.clone()),
                },
            );
        }
        items
    }

    fn apply_models_result(&mut self, result: ModelsResult) {
        // `/model` is the only picker fed by the endpoint's model list; `/memory`
        // rows arrive on `memory_rx`.
        let for_picker = matches!(
            &self.overlay,
            Some(Overlay::Picker(p)) if p.mode == PickerMode::Model
        );
        match result {
            ModelsResult::Grouped(groups) if for_picker => {
                self.last_model_groups = groups.clone();
                let rows = self.grouped_model_items(groups);
                if let Some(Overlay::Picker(picker)) = &mut self.overlay {
                    picker.set_source(rows, None);
                }
            }
            // A grouped result can only come from the model picker; a stale one
            // that lands after the overlay closed is dropped.
            ModelsResult::Grouped(_) => {}
        }
        self.mark_dirty();
    }

    // -- /panel -------------------------------------------------------------

    // -- /tools -------------------------------------------------------------

    /// Tool library overlay over the 16-tool catalog.
    pub fn open_tools(&mut self) {
        self.overlay = Some(Overlay::Tools(ToolsState::default()));
        self.mark_dirty();
    }

    // -- /settings ----------------------------------------------------------

    /// Builds the full settings list from the live config. Always in sync
    /// with `app.cfg` because it reads values directly.
    pub fn all_settings(cfg: &Config, app: &App) -> Vec<SettingsEntry> {
        let mut out: Vec<SettingsEntry> = Vec::new();

        macro_rules! row {
            ($cat:expr, $label:expr, $value:expr, $kind:expr) => {
                out.push(SettingsEntry {
                    category: $cat,
                    label: $label,
                    value: $value.to_string(),
                    kind: $kind,
                });
            };
        }

        // -- provider & model ----------------------------------------------
        row!(
            SettingsCategory::Provider,
            "model",
            cfg.model.as_str(),
            SettingsKind::ReadOnly
        );
        row!(
            SettingsCategory::Provider,
            "reasoning effort",
            cfg.reasoning.as_str(),
            SettingsKind::Choice
        );

        // -- tool authorization --------------------------------------------
        row!(
            SettingsCategory::Tools,
            "tool policy",
            cfg.tool_policy.as_str(),
            SettingsKind::Choice
        );
        row!(
            SettingsCategory::Tools,
            "confirm external calls",
            on_off(cfg.confirm_external),
            SettingsKind::Boolean
        );

        // -- appearance ----------------------------------------------------
        row!(
            SettingsCategory::Appearance,
            "theme",
            cfg.theme.as_str(),
            SettingsKind::ReadOnly
        );
        row!(
            SettingsCategory::Appearance,
            "compact density",
            on_off(cfg.compact),
            SettingsKind::Boolean
        );
        row!(
            SettingsCategory::Appearance,
            "performance hud",
            on_off(app.hud),
            SettingsKind::Boolean
        );
        row!(
            SettingsCategory::Appearance,
            "thinking indicator",
            on_off(app.show_thinking),
            SettingsKind::Boolean
        );
        row!(
            SettingsCategory::Appearance,
            "focus mode",
            on_off(app.focus),
            SettingsKind::Boolean
        );

        // -- behavior ------------------------------------------------------
        row!(
            SettingsCategory::Behavior,
            "offline mode",
            on_off(cfg.offline),
            SettingsKind::Boolean
        );
        row!(
            SettingsCategory::Behavior,
            "follow-up suggestions",
            on_off(cfg.followup_suggestions),
            SettingsKind::Boolean
        );
        row!(
            SettingsCategory::Behavior,
            "reduced motion",
            on_off(cfg.reduced_motion),
            SettingsKind::Boolean
        );
        row!(
            SettingsCategory::Behavior,
            "max steps",
            cfg.max_steps.to_string().as_str(),
            SettingsKind::ReadOnly
        );
        row!(
            SettingsCategory::Behavior,
            "max tool calls",
            cfg.max_tool_calls.to_string().as_str(),
            SettingsKind::ReadOnly
        );

        // -- hacker mode ---------------------------------------------------
        row!(
            SettingsCategory::Hacker,
            "hacker mode enabled",
            on_off(cfg.hacker.enabled),
            SettingsKind::Boolean
        );
        row!(
            SettingsCategory::Hacker,
            "hacker auto-approve",
            on_off(cfg.hacker.auto_approve),
            SettingsKind::Boolean
        );
        row!(
            SettingsCategory::Hacker,
            "hacker audit log",
            on_off(cfg.hacker.audit),
            SettingsKind::Boolean
        );
        row!(
            SettingsCategory::Hacker,
            "hacker evidence store",
            on_off(cfg.hacker.store),
            SettingsKind::Boolean
        );

        // -- learning ------------------------------------------------------
        row!(
            SettingsCategory::Learning,
            "daily learning",
            on_off(cfg.learning_daily),
            SettingsKind::Boolean
        );

        // -- updates -------------------------------------------------------
        row!(
            SettingsCategory::Updates,
            "auto-update",
            cfg.autoupdate.as_str(),
            SettingsKind::Choice
        );

        out
    }

    /// Total number of selectable setting rows.
    pub fn settings_row_count(app: &App) -> usize {
        Self::all_settings(&app.cfg, app).len()
    }

    /// MCP tool names the live runtime exposes (empty without MCP servers).
    /// The `/tools` overlay lists them below the built-in catalog.
    pub fn mcp_names(&self) -> Vec<String> {
        self.runtime.mcp_names()
    }

    // -- /improve -----------------------------------------------------------

    /// Opens the self-edit review. The pending list is loaded by a blocking
    /// task; the overlay renders immediately and fills in when it lands.
    pub fn open_improve(&mut self) {
        if self.improve.is_none() {
            self.toast("self-improvement is not available in this build");
            self.mark_dirty();
            return;
        }
        self.improve_gen += 1;
        self.overlay = Some(Overlay::Improve(ImproveState {
            loading: true,
            ..ImproveState::default()
        }));
        self.spawn_improve_list(None);
        self.mark_dirty();
    }

    /// Pending proposals, oldest first, each with its diff size counted from the
    /// staged `.diff` file. Blocking: only ever called on a blocking worker.
    #[cfg(test)]
    fn load_improve_rows(&self) -> Vec<ImproveRow> {
        let Some(engine) = &self.improve else {
            return Vec::new();
        };
        improve_rows_from(engine, &self.improve_dir).unwrap_or_default()
    }

    /// The staged unified diff for one proposal, read from the engine's data dir.
    /// Blocking: only ever called on a blocking worker.
    #[allow(dead_code)]
    fn staged_diff(&self, id: &str) -> Option<String> {
        std::fs::read_to_string(
            self.improve_dir
                .join("proposals")
                .join(format!("{id}.diff")),
        )
        .ok()
    }

    /// Reloads the list in the background, optionally carrying the outcome of
    /// the decision that triggered the reload.
    fn spawn_improve_list(&mut self, status: Option<ImproveStatus>) {
        let Some(engine) = self.improve.clone() else {
            return;
        };
        self.improve_gen += 1;
        let gen = self.improve_gen;
        let dir = self.improve_dir.clone();
        let tx = self.improve_tx.clone();
        self.handle.spawn_blocking(move || {
            let event = match improve_rows_from(&engine, &dir) {
                Ok(rows) => ImproveEvent::Rows { rows, status },
                Err(message) => ImproveEvent::Err(message),
            };
            let _ = tx.send((gen, event));
        });
    }

    fn apply_improve_event(&mut self, event: ImproveEvent) {
        // The toast is decided inside the borrow and fired after it, so the
        // overlay state and the toast slot never alias.
        let mut toast = None;
        if let Some(Overlay::Improve(state)) = self.overlay.as_mut() {
            match event {
                ImproveEvent::Rows { rows, status } => {
                    state.loading = false;
                    state.rows = rows;
                    state.applying = None;
                    match status {
                        Some(status) => {
                            state.status = Some(status);
                            // The reviewed proposal is gone (applied or rejected):
                            // fall back to the list instead of a dead diff.
                            if state
                                .review
                                .as_ref()
                                .is_some_and(|r| !state.rows.iter().any(|row| row.id == r.id))
                            {
                                state.review = None;
                                state.offset = 0;
                            }
                        }
                        // A plain reload with nothing staged says so instead of
                        // showing a blank sheet.
                        None if state.rows.is_empty() => {
                            toast = Some("no pending proposals".to_string())
                        }
                        None => {}
                    }
                }
                ImproveEvent::Err(message) => {
                    state.loading = false;
                    state.applying = None;
                    state.status = Some(ImproveStatus {
                        level: ImproveLevel::Danger,
                        message,
                    });
                }
            }
        }
        if let Some(message) = toast {
            self.toast(message);
        }
    }

    /// True while a regression run is in flight; the overlay shows a progress
    /// note and refuses further decisions.
    pub fn improve_applying(&self) -> bool {
        matches!(&self.overlay, Some(Overlay::Improve(state)) if state.applying.is_some())
    }

    /// A wedged runtime never observes the cooperative flag: force-stop it
    /// (killing a running tool's process group) once `INTERRUPT_GRACE` has
    /// passed since the stop request. Called by `on_tick` and the web pump.
    pub fn escalate_interrupt(&mut self) {
        if self.is_busy()
            && self
                .interrupt_at
                .is_some_and(|at| at.elapsed() >= INTERRUPT_GRACE)
        {
            self.force_interrupt();
        }
    }

    pub fn interrupt(&mut self) {
        if self.active.is_none() {
            return;
        }
        if let Some(cancel) = &self.cancel {
            cancel.cancel();
        }
        self.interrupt_at = Some(Instant::now());
        self.toast("interrupting… press esc again to force stop");
        self.mark_dirty();
    }

    /// Hard stop: cancels the turn, kills a running tool's child process
    /// group, and detaches the agent task. This is the guaranteed path - it
    /// does not depend on the runtime task being scheduled or cooperative,
    /// so Esc works even when a tool or hook is stuck.
    /// `/refresh`: stop the current turn (if any) and continue the pending
    /// task. When the interrupted turn made progress (partial reply text or
    /// tool activity after the last user prompt), the continuation is an
    /// explicit resume instruction so finished steps are not repeated; when
    /// nothing was produced (hung before the first token) — or the last turn
    /// already completed normally — the original prompt is re-sent. When a
    /// turn is running, the continuation is queued first so the interrupt
    /// path (`force_interrupt` -> `finalize_interrupted` -> `finish_turn`)
    /// drains it and starts the fresh turn itself.
    pub fn refresh(&mut self) {
        // The pending task is the most recent user prompt; image badge lines
        // are display scaffolding, not text the user typed (same strip as
        // `/edit`).
        let Some(index) = self.entries.iter().rposition(|e| e.role == EntryRole::User) else {
            self.toast("nothing to refresh - no task to continue");
            return;
        };
        let original = self.entries[index]
            .text
            .lines()
            .filter(|l| !l.trim_start().starts_with("[image: "))
            .collect::<Vec<_>>()
            .join("\n");
        if original.trim().is_empty() {
            self.toast("nothing to refresh - no task to continue");
            return;
        }
        // Progress the turn made after that prompt: partial reply text or
        // any tool call. With progress on an unfinished turn the
        // continuation resumes from where it stopped; with no progress, or
        // a turn that already finished normally, re-run the original task.
        let busy = self.is_busy();
        let progress = self.entries[index + 1..].iter().any(|e| {
            e.role == EntryRole::Assistant && (!e.text.trim().is_empty() || !e.tools.is_empty())
        });
        let unfinished = busy
            || self
                .entries
                .get(index + 1..)
                .and_then(|tail| tail.last())
                .is_some_and(|e| matches!(e.phase, Phase::Interrupted | Phase::Failed));
        let prompt = if progress && unfinished {
            "[refresh] Continue the interrupted task from where it stopped. Do not repeat steps already completed; finish the remaining work."
                .to_string()
        } else {
            original
        };
        if busy {
            self.prompt_queue.push_back(prompt);
            self.force_interrupt();
            self.toast("stopped - continuing task");
        } else {
            self.start_turn(prompt, Vec::new(), Vec::new());
            self.toast("continuing task");
        }
    }

    pub fn force_interrupt(&mut self) {
        let had_turn = self.active.is_some();
        if let Some(cancel) = &self.cancel {
            cancel.force();
        }
        if let Some(task) = self.turn_task.take() {
            task.abort();
        }
        self.interrupt_at = None;
        if had_turn {
            self.finalize_interrupted();
            self.toast("stopped");
        }
        self.mark_dirty();
    }

    /// Finalises the active entry as interrupted. Used by the engine's
    /// `Interrupted` event and by the hard-stop path, which must not wait for
    /// the runtime task to emit that event.
    fn finalize_interrupted(&mut self) {
        let Some(index) = self.active else {
            return;
        };
        if let Some(entry) = self.entries.get(index) {
            let elapsed = entry.started.elapsed();
            self.telemetry.record_turn(entry.steps, false, elapsed);
        }
        if let Some(entry) = self.entries.get_mut(index) {
            entry.phase = Phase::Interrupted;
            entry.elapsed = Some(entry.started.elapsed());
            entry.touch();
        }
        if let Some(text) = self.entries.get(index).map(|e| e.text.trim().to_string()) {
            self.history.push(ChatMessage::assistant(text));
            self.note_history_appended();
        }
        self.trim_history();
        self.finish_turn();
    }

    pub fn new_session(&mut self) {
        if let Some(approvals) = &self.approvals {
            approvals.ask_again();
        }
        self.persist_session();
        self.session_path = None;
        self.interrupt_quietly();
        self.dismiss_suggestions();
        self.entries.clear();
        self.history.clear();
        self.turn_history.clear();
        self.pending_images.clear();
        self.usage = Usage::default();
        self.session_started = Instant::now();
        self.active = None;
        self.turn_started = None;
        if let Some(notice) = self.cfg.notice.clone() {
            self.entries.push(Entry::new(EntryRole::System, notice));
        }
        self.toast("new session");
        self.mark_dirty();
    }

    /// Marks every transcript entry for re-render (density/tool-display/code
    /// line-number toggles change how an entry is drawn without changing its
    /// data, so each needs a fresh cache key).
    fn invalidate_transcript(&mut self) {
        for entry in &mut self.entries {
            entry.touch();
        }
    }

    /// Applies a resumed session's rows, history and saved settings.
    fn apply_stored_session(&mut self, path: &std::path::Path, stored: StoredSession) {
        self.entries = stored.restore();
        self.session_path = Some(path.to_path_buf());
        self.turn_history.clear();
        // The model gets the conversation back too, not just the screen.
        self.history = self
            .entries
            .iter()
            .filter(|e| !e.text.trim().is_empty())
            .filter_map(|e| match e.role {
                EntryRole::User => Some(ChatMessage::user(e.text.clone())),
                EntryRole::Assistant => Some(ChatMessage::assistant(e.text.clone())),
                EntryRole::System => None,
            })
            .collect();
        self.trim_history();
        // v2 sessions carry their working context: policy, disabled
        // tools, reasoning, theme. Applied best-effort; unknown values
        // fall back to the current config rather than failing.
        if let Some(settings) = &stored.settings {
            if let Some(policy) = settings
                .tool_policy
                .as_deref()
                .and_then(crate::agent::policy::ToolPolicy::parse)
            {
                self.cfg.tool_policy = policy;
            }
            if Some(&self.cfg.disabled_tools) != settings.disabled_tools.as_ref() {
                self.cfg.disabled_tools = settings.disabled_tools.clone().unwrap_or_default();
            }
            if let Some(reasoning) = settings.reasoning.as_deref() {
                match reasoning {
                    "minimal" => self.cfg.reasoning = crate::config::Reasoning::Minimal,
                    "low" => self.cfg.reasoning = crate::config::Reasoning::Low,
                    "high" => self.cfg.reasoning = crate::config::Reasoning::High,
                    _ => {}
                }
            }
            if let Some(theme) = settings
                .theme
                .as_deref()
                .and_then(crate::textutil::canonical_theme_label)
            {
                self.cfg.theme = theme.to_string();
            }
            if let Err(err) = self.rebuild_runtime() {
                self.toast(format!("runtime rebuild failed: {err}"));
            }
        }
        self.invalidate_transcript();
        self.mark_dirty();
        let plans_note = if stored.plans.is_empty() {
            String::new()
        } else {
            format!(" · {} plan(s)", stored.plans.len())
        };
        self.toast(format!("resumed {}{plans_note}", self.turn_count()));
    }

    /// Applies one `/memory` query result to the open picker, if still open.
    fn apply_memory_result(&mut self, result: MemoryResult) {
        if !matches!(
            &self.overlay,
            Some(Overlay::Picker(p)) if p.mode == PickerMode::Memory
        ) {
            return;
        }
        match result {
            MemoryResult::Rows(rows) => {
                let items = rows.into_iter().map(memory_item).collect();
                if let Some(Overlay::Picker(picker)) = &mut self.overlay {
                    picker.set_source(items, None);
                }
            }
            MemoryResult::Err(err) => {
                if let Some(Overlay::Picker(picker)) = &mut self.overlay {
                    picker.set_source(Vec::new(), None);
                }
                self.toast(format!(
                    "memory unavailable: {}",
                    crate::textutil::truncate(&err, 60)
                ));
            }
        }
        self.mark_dirty();
    }

    fn interrupt_quietly(&mut self) {
        if let Some(cancel) = &self.cancel {
            cancel.cancel();
        }
    }

    pub fn cycle_reasoning(&mut self) {
        let next = self.cfg.reasoning.next();
        self.cfg.reasoning = next;
        self.cfg.save();
        self.toast(format!("reasoning: {}", next.label()));
        self.mark_dirty();
    }

    /// The active plan's name for the plan-mode footer badge, or `None`. Reads
    /// the newest plan file directly (the plan store is a plain JSON file per
    /// plan) with a small budget, so this stays safe on the UI thread.
    pub fn latest_plan_name(&self) -> Option<String> {
        let dir = self.cwd.join(".nova").join("plans");
        let entries = std::fs::read_dir(&dir).ok()?;
        let mut newest: Option<(std::time::SystemTime, String)> = None;
        for entry in entries.filter_map(|e| e.ok()).take(64) {
            let path = entry.path();
            if path.extension().and_then(|s| s.to_str()) != Some("json") {
                continue;
            }
            let modified = entry.metadata().and_then(|m| m.modified()).ok();
            if let Some(name) = std::fs::read_to_string(&path)
                .ok()
                .and_then(|text| serde_json::from_str::<serde_json::Value>(&text).ok())
                .and_then(|v| {
                    v.get("name")
                        .and_then(|n| n.as_str())
                        .map(|s| s.to_string())
                })
            {
                let modified = modified.unwrap_or(std::time::SystemTime::UNIX_EPOCH);
                if newest.as_ref().is_none_or(|(t, _)| modified > *t) {
                    newest = Some((modified, name));
                }
            }
        }
        newest.map(|(_, name)| name)
    }

    /// `/worktrees`: lists this repo's git worktrees in a picker. Selecting a
    /// nova-managed one prints its path (opening a second terminal is the
    /// user's call; nesting TUIs in-process would fight over the terminal).
    pub fn open_worktrees(&mut self) {
        let cwd = self.cwd.clone();
        // Blocking git call off the UI thread; results land in a toast + picker.
        let _handle = self.handle.clone();
        let tx = self.control_tx.clone();
        self.handle.spawn(async move {
            let result = tokio::task::spawn_blocking(move || crate::worktree::list(&cwd)).await;
            let text = match result {
                Ok(Ok(list)) if list.is_empty() => {
                    "no worktrees (create one: nova --worktree <branch>)".to_string()
                }
                Ok(Ok(list)) => list
                    .iter()
                    .map(|w| {
                        let tag = if w.managed { "[nova]" } else { "[other]  " };
                        format!("{tag} {} @ {}", w.branch, w.path)
                    })
                    .collect::<Vec<_>>()
                    .join("\n"),
                Ok(Err(e)) => format!("worktrees: {e}"),
                Err(e) => format!("worktrees: {e}"),
            };
            if let Some(tx) = tx {
                let _ = tx.send(Control::SudoResult(format!("[worktrees]\n{text}")));
            }
        });
        self.mark_dirty();
    }

    pub fn cycle_tool_policy(&mut self) {
        // Owner decision (2026-12-04): mode selection is removed and the policy
        // is pinned to hacker, so cycling is a no-op. Kept as the key/command
        // target so the binding still resolves instead of erroring.
        self.cfg.tool_policy = crate::agent::policy::ToolPolicy::Hacker;
        self.mark_dirty();
    }

    pub fn open_help(&mut self) {
        self.overlay = Some(Overlay::Help(HelpState::default()));
        self.mark_dirty();
    }

    pub fn open_memory_picker(&mut self) {
        let Some(engine) = self.memory.clone() else {
            self.toast("memory not available (see /connect or NOVA_MEMORY=1)");
            self.mark_dirty();
            return;
        };

        // The picker opens empty and shows a loading line; rows arrive from the
        // background query, so the UI thread never waits on SQLite.
        let mut picker = Picker::new(PickerMode::Memory, Vec::new());
        picker.loading = true;
        self.overlay = Some(Overlay::Picker(picker));

        self.memory_gen += 1;
        let gen = self.memory_gen;
        let tx = self.memory_tx.clone();
        let handle = self.handle.clone();
        handle.spawn_blocking(move || {
            let result = match engine.recent(MEMORY_LIST_ROWS) {
                Ok(list) => MemoryResult::Rows(list.items.into_iter().map(memory_row).collect()),
                Err(e) => MemoryResult::Err(e.to_string()),
            };
            let _ = tx.send((gen, result));
        });
        self.mark_dirty();
    }

    pub fn close_overlay(&mut self) {
        // Remember where the model picker was left so reopening it drops the
        // user back on the model they were considering instead of the top.
        if let Some(Overlay::Picker(picker)) = &self.overlay {
            if picker.mode == PickerMode::Model {
                self.picker_cursor = picker.cursor;
            }
        }
        if self.overlay.take().is_some() {
            self.mark_dirty();
        }
    }

    pub fn run_action(&mut self, action: Action) {
        self.close_overlay();
        match action {
            Action::Interrupt => self.interrupt(),
            Action::CycleReasoning => self.cycle_reasoning(),
            Action::Noop => {}
            Action::Quit => self.quit = true,
        }
    }

    // -- scrolling ----------------------------------------------------------

    // -- transcript search (ctrl+f) -----------------------------------------

    // -- time machine (/revert) ----------------------------------------------

    /// Files a snapshot row under the running turn's serial, keeping the
    /// FIRST pre-change content per file (the state /revert restores).
    pub(crate) fn record_snapshot(&mut self, path: String, previous: Option<Vec<u8>>) {
        let after = fingerprint(&self.cwd().join(&path));
        if self
            .snapshots
            .last()
            .is_none_or(|s| s.turn != self.turn_serial)
        {
            self.snapshots.push(TurnSnapshot {
                turn: self.turn_serial,
                files: Vec::new(),
            });
        }
        let snap = self.snapshots.last_mut().expect("just pushed");
        match snap.files.iter_mut().find(|f| f.path == path) {
            Some(file) => file.after = after,
            None => snap.files.push(FileSnapshot {
                path,
                previous,
                after,
            }),
        }
        // Bound the store: the twenty most recent turns of snapshots.
        while self.snapshots.len() > 20 {
            self.snapshots.remove(0);
        }
    }

    /// Files the next undo would touch.
    pub fn undoable_files(&self) -> Vec<String> {
        self.snapshots.last().map_or_else(Vec::new, |s| {
            s.files.iter().map(|f| f.path.clone()).collect()
        })
    }

    /// Puts back what NOVA's `write_file`/`edit_file` changed in the most
    /// recent turn that changed something. A file that is no longer as NOVA
    /// left it is skipped. Only the owner's button calls this.
    pub fn undo_last_changes(&mut self) -> Undone {
        let mut done = Undone::default();
        let Some(snap) = self.snapshots.pop() else {
            return done;
        };
        let root = self.cwd().to_path_buf();
        let root = root.canonicalize().unwrap_or(root);
        for file in snap.files {
            let path = root.join(&file.path);
            // Nothing moved: a refused or failed write.
            let now = fingerprint(&path);
            let link = std::fs::symlink_metadata(&path).is_ok_and(|m| m.is_symlink());
            let inside = path
                .parent()
                .and_then(|d| d.canonicalize().ok())
                .is_some_and(|d| d.starts_with(&root));
            if now != file.after || link || !inside {
                done.skipped.push(file.path);
                continue;
            }
            match file.previous {
                Some(bytes) => match std::fs::write(&path, bytes) {
                    Ok(()) => done.restored.push(file.path),
                    Err(_) => done.skipped.push(file.path),
                },
                None if now.is_some() => match std::fs::remove_file(&path) {
                    Ok(()) => done.removed.push(file.path),
                    Err(_) => done.skipped.push(file.path),
                },
                None => {}
            }
        }
        done
    }

    /// Adds an activity event to the timeline.
    fn add_activity(&mut self, action: String, detail: Option<String>, done: bool) {
        self.activity_timeline.push(ActivityEvent {
            timestamp: Instant::now(),
            action,
            detail,
            done,
        });
        // Keep timeline bounded
        if self.activity_timeline.len() > 200 {
            self.activity_timeline.drain(0..50);
        }
        self.mark_dirty();
    }

    // -- parallel agent team (/team) -----------------------------------------

    /// The `/fork` save confirmation.
    pub fn on_fork_saved(&mut self, path: Option<std::path::PathBuf>) {
        match path {
            Some(path) => self.toast(format!("original session saved: {}", path.display())),
            None => self.toast("fork active - saving the original failed"),
        }
        self.mark_dirty();
    }

    // -- session branching (/fork) ---------------------------------------------

    // -- cross-session search (/history) -----------------------------------------

    /// Opens the `/history` result rows as a session picker.
    pub fn on_history_results(&mut self, query: String, hits: Vec<crate::session::HistoryHit>) {
        if hits.is_empty() {
            self.toast(format!("no saved session matches \"{query}\""));
            self.mark_dirty();
            return;
        }
        let rows = hits
            .into_iter()
            .map(|h| PickerItem {
                label: h.snippet,
                hint: h.label,
                value: PickerValue::Session(h.path),
                current: false,
            })
            .collect();
        self.overlay = Some(Overlay::Picker(Picker::new(
            PickerMode::SessionsSearch,
            rows,
        )));
        self.mark_dirty();
    }

    // -- pre-flight diagnostics (/doctor) -----------------------------------------

    /// The `/doctor` report lands as one system note per check.
    pub fn on_doctor_report(&mut self, lines: Vec<String>) {
        let failed = lines.iter().filter(|l| l.starts_with("✗")).count();
        for line in lines {
            self.entries.push(Entry::new(EntryRole::System, line));
        }
        self.toast(if failed == 0 {
            "doctor: all checks passed".to_string()
        } else {
            format!(
                "doctor: {failed} check{} need attention",
                if failed == 1 { "" } else { "s" }
            )
        });
        self.mark_dirty();
    }

    // -- effort A/B (/ab) ------------------------------------------------------

    // -- focus mode (f2) ---------------------------------------------------------

    /// Records one frame's draw duration for the perf hud. Called by the
    /// main loop right after `terminal.draw`.
    pub fn record_frame(&mut self, micros: u64) {
        self.frame_us = micros;
        self.frame_peak_us = self.frame_peak_us.max(micros);
        self.frame_draws = self.frame_draws.wrapping_add(1);
    }

    /// Toggles the perf hud (`/hud`).
    pub fn toggle_hud(&mut self) {
        self.hud = !self.hud;
        self.toast(format!("perf hud: {}", on_off(self.hud)));
        self.mark_dirty();
    }

    /// ETA for the running turn, blended from the model's recent history:
    /// a token-rate signal and a step-progress signal, averaged and clamped.
    /// `None` while there is not enough finished-turn history (honest by
    /// default - no fabricated countdowns on the first turns).
    pub fn turn_eta(&self) -> Option<Duration> {
        let entry = self.entries.get(self.active?)?;
        let elapsed = entry.elapsed.unwrap_or_else(|| entry.started.elapsed());
        if elapsed.as_secs() < 3 {
            return None;
        }
        let model = entry.model.clone()?;
        let recent: Vec<&TurnStat> = self
            .turn_stats
            .iter()
            .filter(|s| s.model == model)
            .collect();
        if recent.len() < 2 {
            return None;
        }
        let n = recent.len() as f64;
        let avg_tokens = recent
            .iter()
            .map(|s| s.completion_tokens as f64)
            .sum::<f64>()
            / n;
        let avg_steps = recent.iter().map(|s| s.steps as f64).sum::<f64>() / n;
        let elapsed_s = elapsed.as_secs_f64();
        let done = entry
            .usage
            .as_ref()
            .map(|u| u.completion_tokens)
            .unwrap_or(0) as f64;
        let tok_s = if elapsed_s > 0.5 {
            done / elapsed_s
        } else {
            0.0
        };
        let mut signals: Vec<f64> = Vec::new();
        if avg_tokens > 50.0 && tok_s > 1.0 {
            let eta = (avg_tokens - done) / tok_s;
            if eta > 0.0 {
                signals.push(eta);
            }
        }
        if entry.steps > 0 && avg_steps > entry.steps as f64 {
            let eta = elapsed_s * (avg_steps / entry.steps as f64 - 1.0);
            if eta > 0.0 {
                signals.push(eta);
            }
        }
        if signals.is_empty() {
            return None;
        }
        let eta = signals.iter().sum::<f64>() / signals.len() as f64;
        Some(Duration::from_secs_f64(eta.clamp(5.0, 900.0)))
    }

    /// Average finished-turn duration for the current model - the per-queued
    /// prompt estimate for the queue strip. `None` without history.
    pub fn avg_turn_duration(&self) -> Option<Duration> {
        let model = self.entries.get(self.active?)?.model.clone()?;
        let recent: Vec<&TurnStat> = self
            .turn_stats
            .iter()
            .filter(|s| s.model == model)
            .collect();
        if recent.len() < 2 {
            return None;
        }
        let n = recent.len() as f64;
        Some(Duration::from_secs_f64(
            recent.iter().map(|s| s.duration.as_secs_f64()).sum::<f64>() / n,
        ))
    }

    /// Toggles compact transcript density (`/density`, `ctrl+g`).
    pub fn toggle_compact(&mut self) {
        self.compact = !self.compact;
        self.toast(format!(
            "density: {}",
            if self.compact { "compact" } else { "cozy" }
        ));
        self.invalidate_transcript();
    }

    /// Toggles fenced-code line numbers (`/linenumbers`, ctrl+shift+n).
    /// The flag is part of the render-cache key, so no per-frame work is added.
    pub fn toggle_code_numbers(&mut self) {
        self.code_numbers = !self.code_numbers;
        self.toast(format!(
            "code line numbers: {}",
            if self.code_numbers { "on" } else { "off" }
        ));
        self.invalidate_transcript();
    }

    /// Cycles the tool display level (`/details`, `ctrl+o`):
    /// hidden -> rows -> full -> hidden.
    pub fn toggle_tool_details(&mut self) {
        self.tool_display = match self.tool_display {
            ToolDisplay::Hidden => ToolDisplay::Rows,
            ToolDisplay::Rows => ToolDisplay::Full,
            ToolDisplay::Full => ToolDisplay::Hidden,
        };
        let label = match self.tool_display {
            ToolDisplay::Hidden => "hidden",
            ToolDisplay::Rows => "rows only",
            ToolDisplay::Full => "full",
        };
        // The global level wins again: forget per-call click overrides.
        for entry in &mut self.entries {
            for tool in &mut entry.tools {
                tool.expanded = None;
            }
        }
        self.toast(format!("tool display: {label}"));
        self.invalidate_transcript();
    }

    // -- keys ---------------------------------------------------------------
}

/// Text selection mode for visual selection (like Vim's v/V)
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SelectionMode {
    /// Character-wise selection (v)
    Char,
    /// Line-wise selection (V)
    Line,
    /// Block-wise selection (Ctrl-v) - not yet implemented
    Block,
}

/// Text selection state for chat area
#[derive(Debug, Clone)]
pub struct Selection {
    /// Start position (entry index, row within entry, column)
    pub start: (usize, usize, usize),
    /// End position (entry index, row within entry, column)
    pub end: (usize, usize, usize),
    /// Whether we're currently dragging (mouse)
    pub dragging: bool,
    /// Visual selection mode (keyboard-driven)
    pub mode: Option<SelectionMode>,
}

impl App {}

fn editor_available() -> bool {
    std::env::var("EDITOR")
        .ok()
        .is_some_and(|e| !e.trim().is_empty())
}

/// Where the board database lives: `NOVA_BOARD_DIR` overrides the
/// directory (tests), else the platform data dir like `session.rs` uses.
/// Pending self-edit proposals as the `/improve` list shows them. Blocking: the
/// engine reads its proposal store from disk, so this only ever runs on a
/// blocking worker.
fn improve_rows_from(
    engine: &ImproveEngine,
    dir: &std::path::Path,
) -> Result<Vec<ImproveRow>, String> {
    let proposals = engine
        .list(Some(Status::Pending))
        .map_err(|e| crate::textutil::truncate(&e.to_string(), 120))?;
    Ok(proposals
        .into_iter()
        .take(IMPROVE_LIST_ROWS)
        .map(|p| {
            let diff =
                std::fs::read_to_string(dir.join("proposals").join(format!("{}.diff", p.id)))
                    .unwrap_or_default();
            let (added, removed) = crate::tools::improve_tools::count_changes(&diff);
            ImproveRow {
                id: p.id.clone(),
                target: p.target.as_str().to_string(),
                path: p.path.to_string_lossy().to_string(),
                rationale: crate::tools::improve_tools::summary(&p).rationale,
                created_at: p.created_at,
                added,
                removed,
            }
        })
        .collect())
}

fn on_off(value: bool) -> &'static str {
    if value {
        "on"
    } else {
        "off"
    }
}

/// One search hit as a `/memory` row: summary when the record has one, else
/// its first non-empty line, with the body carried for the record overlay.
/// Renders recalled technique records as a compact transcript block.
#[allow(dead_code)]
fn render_techniques(items: &[crate::memory::model::MemoryHit]) -> String {
    if items.is_empty() {
        return "no techniques learned yet. The agent records reusable tradecraft \
                with memory_save (tag: \"technique\")."
            .to_string();
    }
    let mut lines = vec![format!("{} technique(s):", items.len())];
    for hit in items {
        let record = &hit.record;
        let title = record
            .summary
            .clone()
            .filter(|s| !s.trim().is_empty())
            .or_else(|| {
                record
                    .content
                    .lines()
                    .find(|line| !line.trim().is_empty())
                    .map(|line| line.trim().to_string())
            })
            .unwrap_or_else(|| record.id.clone());
        let mut head = format!("• {}", crate::textutil::truncate(&title, 96));
        if !record.tags.is_empty() {
            head.push_str(&format!("  [{}]", record.tags.join(", ")));
        }
        lines.push(head);
        for line in record.content.chars().take(280).collect::<String>().lines() {
            lines.push(format!("    {}", line.trim_end()));
        }
    }
    lines.join("\n")
}

fn memory_row(hit: crate::memory::model::MemoryHit) -> MemoryRow {
    let record = hit.record;
    let title = record
        .summary
        .clone()
        .filter(|s| !s.trim().is_empty())
        .or_else(|| {
            record
                .content
                .lines()
                .find(|line| !line.trim().is_empty())
                .map(|line| line.trim().to_string())
        })
        .unwrap_or_else(|| record.id.clone());
    let content: String = record.content.chars().take(MEMORY_BODY_CHARS).collect();
    MemoryRow {
        id: record.id,
        title,
        category: record.category.as_str().to_string(),
        tags: record.tags.clone(),
        created_at: record.created_at,
        project: record.project.clone(),
        content,
    }
}

fn memory_item(row: MemoryRow) -> PickerItem {
    PickerItem {
        label: row.title.clone(),
        hint: row.hint(),
        value: PickerValue::Memory(row),
        current: false,
    }
}

/// Standard base64 (RFC 4648) for the OSC 52 clipboard payload.
///
/// Small and local on purpose: the only consumer is `/copy`, and a general
/// dependency would not earn its place in this binary.
pub fn base64_encode(bytes: &[u8]) -> String {
    const ALPHABET: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::with_capacity(bytes.len().div_ceil(3) * 4);
    for chunk in bytes.chunks(3) {
        let b0 = chunk[0] as u32;
        let b1 = *chunk.get(1).unwrap_or(&0) as u32;
        let b2 = *chunk.get(2).unwrap_or(&0) as u32;
        let triple = (b0 << 16) | (b1 << 8) | b2;
        out.push(ALPHABET[(triple >> 18) as usize & 63] as char);
        out.push(ALPHABET[(triple >> 12) as usize & 63] as char);
        out.push(if chunk.len() > 1 {
            ALPHABET[(triple >> 6) as usize & 63] as char
        } else {
            '='
        });
        out.push(if chunk.len() > 2 {
            ALPHABET[triple as usize & 63] as char
        } else {
            '='
        });
    }
    out
}

/// The OSC 52 clipboard sequence for `text`.
///
/// `ESC ] 52 ; c ; <base64> BEL`. Terminals that support it put the payload on
/// the system clipboard; the ones that do not ignore the sequence, so this is
/// safe to emit unconditionally.
pub fn osc52(text: &str) -> String {
    format!("\x1b]52;c;{}\x07", base64_encode(text.as_bytes()))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::Config;

    fn test_config() -> Config {
        let mut cfg = Config::from_env();
        cfg.apply_preset("scripted");
        // Pin the skin: frame assertions must not churn when the product
        // default theme changes.
        cfg.theme = "umbrella".into();
        cfg.notice = None;
        // Confirmations are interactive: the offline test app must never
        // wait on the user, so the gate stays off unless a test opts in.
        cfg.confirm_external = false;
        // Narration speaks through the real speaker: never in tests.
        cfg.voice.enabled = false;
        cfg
    }

    async fn test_app() -> App {
        App::new(test_config(), tokio::runtime::Handle::current()).expect("app")
    }

    #[tokio::test]
    async fn undo_restores_nova_changes_and_leaves_later_edits_alone() {
        let ws = tempfile::tempdir().unwrap();
        let mut app = test_app().await;
        app.cwd = ws.path().to_path_buf();
        let at = |name: &str| ws.path().join(name);
        std::fs::write(at("a.txt"), "new a").unwrap();
        std::fs::write(at("b.txt"), "new b").unwrap();
        std::fs::write(at("c.txt"), "made").unwrap();
        app.record_snapshot("a.txt".into(), Some(b"old a".to_vec()));
        app.record_snapshot("b.txt".into(), Some(b"old b".to_vec()));
        app.record_snapshot("c.txt".into(), None);
        std::fs::write(at("b.txt"), "my own edit").unwrap();
        let done = app.undo_last_changes();
        assert_eq!(done.restored, ["a.txt"]);
        assert_eq!(done.removed, ["c.txt"]);
        assert_eq!(done.skipped, ["b.txt"]);
        assert_eq!(std::fs::read_to_string(at("a.txt")).unwrap(), "old a");
        assert_eq!(std::fs::read_to_string(at("b.txt")).unwrap(), "my own edit");
        assert!(!at("c.txt").exists());
    }

    /// A test app with HACKER MODE enabled and an authorized scope.
    async fn hacker_app() -> App {
        let mut cfg = test_config();
        cfg.hacker.enabled = true;
        cfg.hacker.scope = vec!["10.0.0.0/8".into(), "example.com".into()];
        cfg.hacker.audit = false; // never write the real audit dir in tests
        cfg.hacker.store = false; // ... nor the real findings database
        App::new(cfg, tokio::runtime::Handle::current()).expect("app")
    }

    #[test]
    fn hacker_findings_command_parses_every_form() {
        use crate::hacker::FindingStatus;
        assert_eq!(parse_findings_cmd(""), Ok(FindingsCmd::List));
        assert_eq!(parse_findings_cmd("list"), Ok(FindingsCmd::List));
        assert_eq!(parse_findings_cmd("show 7"), Ok(FindingsCmd::Show(7)));
        assert_eq!(
            parse_findings_cmd("triage 3"),
            Ok(FindingsCmd::SetStatus(3, FindingStatus::Triaged))
        );
        assert_eq!(
            parse_findings_cmd("accept 4"),
            Ok(FindingsCmd::SetStatus(4, FindingStatus::Accepted))
        );
        assert_eq!(
            parse_findings_cmd("close 5"),
            Ok(FindingsCmd::SetStatus(5, FindingStatus::Closed))
        );
        assert_eq!(parse_findings_cmd("verify 9"), Ok(FindingsCmd::Verify(9)));
        assert!(parse_findings_cmd("show nope").is_err());
        assert!(parse_findings_cmd("verify").is_err());
        assert!(parse_findings_cmd("triage").is_err());
        assert!(parse_findings_cmd("bogus 1").is_err());
        assert!(parse_findings_cmd("list extra").is_err());
        // Report formats round-trip through the store's parser.
        assert!(crate::hacker::store::ReportFormat::parse("sarif").is_some());
    }

    #[test]
    fn hacker_assessment_command_parses_every_form() {
        assert_eq!(parse_assessment_cmd(""), Ok(AssessmentCmd::List));
        assert_eq!(parse_assessment_cmd("list"), Ok(AssessmentCmd::List));
        assert_eq!(
            parse_assessment_cmd("use asm-1"),
            Ok(AssessmentCmd::Use("asm-1".into()))
        );
        assert_eq!(
            parse_assessment_cmd("complete"),
            Ok(AssessmentCmd::Complete(None))
        );
        assert_eq!(
            parse_assessment_cmd("complete asm-2"),
            Ok(AssessmentCmd::Complete(Some("asm-2".into())))
        );
        assert!(parse_assessment_cmd("use").is_err());
        assert!(parse_assessment_cmd("bogus").is_err());
        assert!(parse_assessment_cmd("list extra").is_err());
    }

    #[tokio::test]
    async fn apply_hacker_run_appends_rendered_report_or_error() {
        let mut app = hacker_app().await;
        let report = crate::hacker::modules::ModuleReport::new(
            "recon",
            "dns",
            "example.com",
            "1 address(es)",
        )
        .line("10.0.0.1");
        app.apply_hacker_event(HackerEvent::Report {
            request: "recon/dns example.com".into(),
            result: Ok(report),
        });
        let last = app.entries.last().expect("entry");
        assert!(last.text.contains("[hacker:recon] dns"));
        assert!(last.text.contains("10.0.0.1"));

        app.apply_hacker_event(HackerEvent::Report {
            request: "network/ports x".into(),
            result: Err("hacker_target_out_of_scope: nope".into()),
        });
        assert!(app
            .entries
            .last()
            .unwrap()
            .text
            .contains("hacker_target_out_of_scope"));

        app.apply_hacker_event(HackerEvent::Lines {
            request: "findings".into(),
            text: "3 finding(s):".into(),
        });
        assert!(app
            .entries
            .last()
            .unwrap()
            .text
            .contains("[hacker:findings]"));
    }

    #[test]
    fn base64_matches_rfc_4648_vectors() {
        assert_eq!(base64_encode(b""), "");
        assert_eq!(base64_encode(b"f"), "Zg==");
        assert_eq!(base64_encode(b"fo"), "Zm8=");
        assert_eq!(base64_encode(b"foo"), "Zm9v");
        assert_eq!(base64_encode(b"foob"), "Zm9vYg==");
        assert_eq!(base64_encode(b"fooba"), "Zm9vYmE=");
        assert_eq!(base64_encode(b"foobar"), "Zm9vYmFy");
    }

    #[test]
    fn osc52_wraps_the_payload_in_the_terminal_sequence() {
        assert_eq!(osc52("foo"), "\x1b]52;c;Zm9v\x07");
    }

    #[test]
    fn image_size_label_and_badge_read_cleanly() {
        assert_eq!(image_size_label(512), "1 KB");
        assert_eq!(image_size_label(2048), "2 KB");
        assert_eq!(image_size_label(3 * 1024 * 1024 + 262_144), "3.2 MB");
        let image = PendingImage {
            name: "shot.png".into(),
            path: std::path::PathBuf::from("/somewhere/shot.png"),
            data_url: "data:image/png;base64,QQ==".into(),
            bytes: 2048,
        };
        assert_eq!(
            image_badge(&image),
            "[image: shot.png · 2 KB · /somewhere/shot.png]"
        );
    }

    #[test]
    fn dropped_path_burst_accepts_real_paths_and_rejects_prose() {
        let dir = crate::improve::testing::temp_dir("drop-burst");
        let path = dir.path.join("shot.png");
        std::fs::write(&path, b"x").expect("write fixture");
        assert!(is_dropped_path_burst(&path.display().to_string()));
        // Ordinary typing never looks like an absolute path on disk.
        assert!(!is_dropped_path_burst("hello world"));
        assert!(!is_dropped_path_burst("/no/such/file.png"));
        assert!(!is_dropped_path_burst("relative.png"));
    }

    #[tokio::test]
    async fn trim_history_drops_whole_turns_never_orphaning_tool_results() {
        let mut app = test_app().await;
        app.history.clear();
        for i in 0..15 {
            app.history.push(ChatMessage::user(format!("u{i}")));
            app.history.push(ChatMessage {
                role: Role::Assistant,
                content: String::new(),
                images: None,
                tool_calls: Some(vec![crate::agent::provider::ToolCall {
                    id: format!("c{i}"),
                    name: "read_file".into(),
                    arguments: "{}".into(),
                    index: 0,
                }]),
                tool_call_id: None,
            });
            app.history
                .push(ChatMessage::tool_result(format!("c{i}"), "out"));
            app.history.push(ChatMessage::assistant(format!("a{i}")));
        }
        app.trim_history();
        assert!(app.history.len() <= MAX_HISTORY_MESSAGES, "count bounded");
        assert_eq!(
            app.history.first().map(|m| m.role),
            Some(Role::User),
            "window starts on a turn boundary"
        );
        for (i, msg) in app.history.iter().enumerate() {
            if msg.role == Role::Tool {
                assert!(
                    i > 0 && app.history[i - 1].tool_calls.is_some(),
                    "orphan tool result at {i} would be rejected by the provider"
                );
            }
        }
    }

    #[test]
    fn memory_age_label_reads_as_a_relative_duration_then_a_date() {
        let now = crate::memory::model::now();
        let row = |created_at| MemoryRow {
            id: "mem_test".into(),
            title: "t".into(),
            category: "core".into(),
            tags: Vec::new(),
            created_at,
            project: None,
            content: String::new(),
        };
        assert_eq!(row(now - 30).age_label(), "30s");
        assert_eq!(row(now - 600).age_label(), "10m");
        assert_eq!(row(now - 7_200).age_label(), "2h");
        assert_eq!(row(now - 3 * 86_400).age_label(), "3d");
        // Old enough that a calendar date is the useful label.
        let old = row(now - 400 * 86_400).age_label();
        assert_eq!(old.len(), 10, "expected YYYY-MM-DD, got {old}");
        assert!(old.starts_with("20"), "unexpected date {old}");
    }

    #[test]
    fn memory_hint_is_quiet_while_the_engine_is_attached() {
        let row = MemoryRow {
            id: "mem_1".into(),
            title: "t".into(),
            category: "core".into(),
            tags: vec!["a".into()],
            created_at: 0,
            project: Some("nova".into()),
            content: String::new(),
        };
        assert!(row.hint().starts_with("core · nova · 1 · "));
    }

    #[tokio::test]
    async fn memory_picker_reports_absence_instead_of_hanging() {
        let mut app = test_app().await;
        assert!(!app.memory_attached());
        app.open_memory_picker();
        assert!(app.overlay.is_none(), "no picker without an engine");
        let (toast, _) = app.toast.clone().expect("hint");
        assert!(toast.contains("memory not available"), "{toast}");
    }

    // -- follow-up suggestions (opencode-style) ------------------------------

    #[tokio::test]
    async fn hard_stop_finalises_a_wedged_turn_without_engine_events() {
        // A tool that ignores cooperation can leave the runtime task stuck;
        // the hard stop must free the UI on its own, not wait for an
        // `Interrupted` event the wedged task may never send.
        let mut app = test_app().await;
        app.entries.push(Entry::streaming());
        app.active = Some(0);
        app.cancel = Some(Cancel::new());

        app.interrupt();
        assert!(app.is_busy(), "first esc stays cooperative");
        assert_eq!(app.entries[0].phase, Phase::Streaming);

        app.force_interrupt();
        assert!(!app.is_busy(), "hard stop frees the turn immediately");
        assert!(app.cancel.is_none());
        assert_eq!(app.entries[0].phase, Phase::Interrupted);
        assert!(app.toast.is_some(), "the stop is visible");
    }

    /// A test app whose voice speaks into a fake speaker.
    async fn talking_app() -> (App, Arc<crate::voice::fakes::FakeSpeaker>) {
        struct NoMic;
        impl crate::voice::Mic for NoMic {
            fn start(&self, _: &Path) -> Result<(), crate::voice::VoiceError> {
                Ok(())
            }
            fn stop(&self) -> Result<(), crate::voice::VoiceError> {
                Ok(())
            }
            fn level(&self) -> f32 {
                0.0
            }
        }
        let speaker = Arc::new(crate::voice::fakes::FakeSpeaker::default());
        let mut app = test_app().await;
        app.cfg.voice.greet = true;
        *app.voice_session_mut() = crate::voice::session::VoiceSession::with_parts(
            true,
            true,
            Some(crate::voice::session::VoiceParts {
                mic: Arc::new(NoMic),
                transcriber: Arc::new(crate::voice::fakes::FakeTranscriber::default()),
                speaker: speaker.clone(),
            }),
            None,
        );
        (app, speaker)
    }

    fn spoken_after(speaker: &crate::voice::fakes::FakeSpeaker, want: usize) -> Vec<String> {
        let deadline = Instant::now() + Duration::from_secs(3);
        loop {
            let spoken = speaker.spoken.lock().unwrap().clone();
            if spoken.len() >= want || Instant::now() > deadline {
                return spoken;
            }
            std::thread::sleep(Duration::from_millis(5));
        }
    }

    #[tokio::test]
    async fn greets_sir_once_per_cooldown() {
        let (mut app, speaker) = talking_app().await;
        app.greet();
        app.greet();
        let spoken = spoken_after(&speaker, 1);
        std::thread::sleep(Duration::from_millis(50));
        assert_eq!(speaker.spoken.lock().unwrap().len(), 1, "{spoken:?}");
        assert!(spoken[0].contains(", Sir."), "{spoken:?}");
    }

    #[tokio::test]
    async fn spoken_stop_mid_task_cancels_and_confirms() {
        let (mut app, speaker) = talking_app().await;
        app.entries.push(Entry::streaming());
        app.active = Some(0);
        app.cancel = Some(Cancel::new());

        app.submit_prompt("tama na", true);
        assert!(app.prompt_queue.is_empty(), "a stop is not a new task");
        assert!(app.cancel.as_ref().is_some_and(|c| c.is_cancelled()));
        app.apply_engine_event(AgentEvent::Interrupted);
        let spoken = spoken_after(&speaker, 1);
        assert_eq!(spoken, vec!["Stopping now.".to_string()]);
    }

    #[tokio::test]
    async fn failed_side_chat_queues_the_users_words() {
        let (mut app, speaker) = talking_app().await;
        app.entries.push(Entry::streaming());
        app.active = Some(0);
        app.cancel = Some(Cancel::new());
        app.apply_side_reply(voice::SideReply::for_test("also check disk space", None));
        assert_eq!(app.prompt_queue, ["also check disk space"]);
        let spoken = spoken_after(&speaker, 1);
        assert_eq!(
            spoken,
            vec!["Noted. I'll do that right after this.".to_string()]
        );

        // A [chat] answer is spoken and nothing is queued.
        app.apply_side_reply(voice::SideReply::for_test(
            "how is it going",
            Some("[chat] Halfway there.".into()),
        ));
        assert_eq!(app.prompt_queue.len(), 1);
        assert_eq!(spoken_after(&speaker, 2)[1], "Halfway there.");
    }

    /// Picker headers are non-selectable; move_by skips over them.
    #[test]
    fn picker_headers_are_skipped_by_navigation() {
        let mut picker = Picker::new(
            PickerMode::Model,
            vec![
                PickerItem::header("OpenAI"),
                PickerItem {
                    current: false,
                    label: "gpt-4o".into(),
                    hint: "".into(),
                    value: PickerValue::Model("gpt-4o".into()),
                },
                PickerItem::header("Anthropic"),
                PickerItem {
                    current: true,
                    label: "claude-3".into(),
                    hint: "".into(),
                    value: PickerValue::Model("claude-3".into()),
                },
            ],
        );
        // Cursor starts on the first selectable (index 1).
        assert_eq!(picker.cursor, 1);
        // Down once moves to index 3 (skips header at 2).
        picker.move_by(1);
        assert_eq!(picker.cursor, 3);
        // Up from there goes back to index 1.
        picker.move_by(-1);
        assert_eq!(picker.cursor, 1);
        // Selection is never a header.
        assert!(!picker
            .selection()
            .is_some_and(|v| matches!(v, PickerValue::Header(_))));
    }

    /// Grouped model items render headers + ProviderModel entries.
    #[tokio::test]
    async fn grouped_model_items_builds_headers_and_provider_models() {
        let mut app = test_app().await;
        // Match the test app's current provider/model so no fallback is added.
        app.cfg.preset = "openai".into();
        app.cfg.model = "gpt-4o".into();
        let groups = vec![
            ProviderModels {
                id: "openai".into(),
                label: "OpenAI".into(),
                models: vec!["gpt-4o".into(), "gpt-4o-mini".into()],
            },
            ProviderModels {
                id: "anthropic".into(),
                label: "Anthropic".into(),
                models: vec!["claude-3".into()],
            },
        ];
        let items = app.grouped_model_items(groups);
        assert_eq!(items.len(), 5); // 2 headers + 3 models
                                    // The current model leads the list, ahead of the provider groups.
        assert!(items[0].current, "the current model must be pinned first");
        assert!(
            items[0].value
                == PickerValue::ProviderModel {
                    provider: "openai".into(),
                    model: "gpt-4o".into()
                }
        );
        assert!(items[1].is_header());
        assert!(
            items[2].value
                == PickerValue::ProviderModel {
                    provider: "openai".into(),
                    model: "gpt-4o-mini".into()
                }
        );
        assert!(items[3].is_header());
        assert!(
            items[4].value
                == PickerValue::ProviderModel {
                    provider: "anthropic".into(),
                    model: "claude-3".into()
                }
        );
    }

    /// When no provider lists any models (empty groups), the current model is
    /// still inserted at the top — the list always includes it.
    #[tokio::test]
    async fn grouped_model_items_inserts_current_when_no_provider_lists_models() {
        let mut app = test_app().await;
        app.cfg.preset = "openai".into();
        app.cfg.model = "gpt-4o".into();
        let items = app.grouped_model_items(Vec::new());
        assert_eq!(
            items.len(),
            1,
            "the current model must be listed: {:?}",
            items
        );
        assert!(items[0].current);
        assert_eq!(items[0].label, "gpt-4o");
    }

    /// When the current model is listed by its provider group, it is pinned to
    /// the top and the provider's other models follow.
    #[tokio::test]
    async fn grouped_model_items_pins_current_listed_by_the_provider() {
        let mut app = test_app().await;
        app.cfg.preset = "openai".into();
        app.cfg.model = "gpt-4o".into();
        let groups = vec![ProviderModels {
            id: "openai".into(),
            label: "OpenAI".into(),
            models: vec!["gpt-4o-mini".into(), "gpt-4o".into()],
        }];
        let items = app.grouped_model_items(groups);
        assert_eq!(items.len(), 3);
        assert_eq!(items[0].label, "gpt-4o", "current must lead: {:?}", items);
        assert!(items[0].current);
        assert_eq!(items[2].label, "gpt-4o-mini");
    }

    #[tokio::test]
    async fn autoupdate_disabled_skips_check() {
        let mut cfg = test_config();
        cfg.autoupdate = "false".to_string();
        let mut app = App::new(cfg, tokio::runtime::Handle::current()).expect("app");
        // autoupdate=``false`` must short-circuit before any git invocation.
        let result = app.check_for_updates_on_startup();
        assert!(result.is_ok());
        assert!(app.entries.is_empty(), "no entries when autoupdate is off");
    }

    #[tokio::test]
    async fn autoupdate_never_errors_on_startup() {
        // check_for_updates_on_startup() must never error — a failed fetch,
        // no checkout, or missing signature all degrade gracefully.
        for mode in ["notify", "true"] {
            let mut cfg = test_config();
            cfg.autoupdate = mode.to_string();
            let mut app = App::new(cfg, tokio::runtime::Handle::current()).expect("app");
            let result = app.check_for_updates_on_startup();
            assert!(result.is_ok(), "mode {mode} must not error");
            // Inside a checkout that is behind origin, notification is
            // expected; outside a checkout (no .git above the test binary)
            // entries/toast stay absent. Neither case may produce an error.
        }
    }
}
