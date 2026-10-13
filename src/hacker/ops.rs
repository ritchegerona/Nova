//! Live ops dashboard model (`/ops`).
//!
//! Everything here is a read-only view over data the HACKER MODE subsystem
//! already produces: the append-only audit log and the findings store. The
//! only I/O is [`collect`], which is blocking and must run on the blocking
//! pool (invariant 1: the UI thread never does I/O). Rendering lives in
//! `ui::panels`; this module is pure data plus small pure helpers.

use std::io::{Read, Seek, SeekFrom};
use std::path::Path;

/// Bytes read from the end of the audit log. Large enough for a few hundred
/// records, small enough that a refresh stays instant on a multi-GB log.
const TAIL_BYTES: u64 = 64 * 1024;

/// Audit rows kept in a snapshot.
pub const AUDIT_ROWS: usize = 64;

/// One audit record, reduced to what the stream pane shows.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AuditLine {
    /// `HH:MM:SS`, taken from the record's RFC 3339 timestamp.
    pub time: String,
    /// `module/operation`, or the tool name, or `-`.
    pub action: String,
    pub target: String,
    /// `allowed` or `denied`.
    pub decision: String,
    pub status: String,
}

impl AuditLine {
    /// Parses one JSONL audit record; malformed lines return `None`.
    pub fn parse(line: &str) -> Option<Self> {
        let v: serde_json::Value = serde_json::from_str(line).ok()?;
        let s = |k: &str| v.get(k).and_then(|x| x.as_str());
        let stamp = s("timestamp")?;
        let time = stamp.get(11..19).unwrap_or(stamp).to_string();
        let action = match (s("module"), s("operation")) {
            (Some(m), Some(o)) => format!("{m}/{o}"),
            (Some(m), None) => m.to_string(),
            _ => s("tool").unwrap_or("-").to_string(),
        };
        Some(Self {
            time,
            action,
            target: s("target").unwrap_or("-").to_string(),
            decision: s("decision")?.to_string(),
            status: s("status").unwrap_or("-").to_string(),
        })
    }

    pub fn is_denied(&self) -> bool {
        self.decision == "denied" || self.status == "denied"
    }
}

/// Newest-last audit rows read from the end of `path`. Missing or unreadable
/// logs yield an empty list: the dashboard degrades quietly.
pub fn tail_audit(path: &Path, rows: usize) -> Vec<AuditLine> {
    let Ok(mut file) = std::fs::File::open(path) else {
        return Vec::new();
    };
    let len = file.metadata().map(|m| m.len()).unwrap_or(0);
    let start = len.saturating_sub(TAIL_BYTES);
    if file.seek(SeekFrom::Start(start)).is_err() {
        return Vec::new();
    }
    let mut buf = Vec::new();
    if file.take(TAIL_BYTES).read_to_end(&mut buf).is_err() {
        return Vec::new();
    }
    let text = String::from_utf8_lossy(&buf);
    let mut lines = text.lines();
    if start > 0 {
        // The window starts mid-record; drop the partial first line.
        lines.next();
    }
    let mut parsed: Vec<AuditLine> = lines.filter_map(AuditLine::parse).collect();
    if parsed.len() > rows {
        parsed.drain(..parsed.len() - rows);
    }
    parsed
}

/// A point-in-time view of the engagement for the dashboard.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct OpsSnapshot {
    pub total_findings: usize,
    /// `(severity label, count)`, in the store's severity order.
    pub by_severity: Vec<(String, usize)>,
    pub audit: Vec<AuditLine>,
    /// False when the findings store is disabled or unreadable.
    pub store_ok: bool,
}

impl OpsSnapshot {
    pub fn denied(&self) -> usize {
        self.audit.iter().filter(|l| l.is_denied()).count()
    }

    pub fn max_severity_count(&self) -> usize {
        self.by_severity.iter().map(|(_, n)| *n).max().unwrap_or(0)
    }
}

/// Reads the audit tail and findings summary. Blocking: call from
/// `spawn_blocking`.
pub fn collect(
    audit_path: Option<&Path>,
    store_path: Option<&Path>,
    assessment: Option<&str>,
) -> OpsSnapshot {
    let mut snap = OpsSnapshot {
        audit: audit_path
            .map(|p| tail_audit(p, AUDIT_ROWS))
            .unwrap_or_default(),
        ..OpsSnapshot::default()
    };
    if let Some(path) = store_path {
        if let Ok(store) = super::store::FindingsStore::open(path) {
            if let Ok(summary) = store.summary(assessment) {
                snap.total_findings = summary.total;
                snap.by_severity = summary.by_severity;
                snap.store_ok = true;
            }
        }
    }
    snap
}

/// What the status core shows. Derived from app state, never from model text.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Reactor {
    Idle,
    Working,
    /// A tool call is waiting on the operator.
    Awaiting,
}

impl Reactor {
    pub fn from_flags(busy: bool, awaiting_approval: bool) -> Self {
        if awaiting_approval {
            Reactor::Awaiting
        } else if busy {
            Reactor::Working
        } else {
            Reactor::Idle
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Reactor::Idle => "STANDBY",
            Reactor::Working => "ENGAGED",
            Reactor::Awaiting => "AWAITING APPROVAL",
        }
    }

    /// Three rows of core art for animation tick `t`. All rows are the same
    /// display width so the core never jitters.
    pub fn art(self, t: u64) -> [String; 3] {
        const CORNERS: [[&str; 4]; 4] = [
            ["╭", "╮", "╰", "╯"],
            ["◜", "◝", "◟", "◞"],
            ["◜", "◝", "◟", "◞"],
            ["╭", "╮", "╰", "╯"],
        ];
        let (ring, centre) = match self {
            // Slow breathing pulse.
            Reactor::Idle => (
                0,
                if (t / 8).is_multiple_of(2) {
                    "◉"
                } else {
                    "◎"
                },
            ),
            // Spinning ring, bright core.
            Reactor::Working => (1 + (t / 2) as usize % 2, "◉"),
            // Blinking core.
            Reactor::Awaiting => (
                0,
                if (t / 4).is_multiple_of(2) {
                    "◈"
                } else {
                    "◇"
                },
            ),
        };
        let c = CORNERS[ring];
        [
            format!("{}───{}", c[0], c[1]),
            format!("│ {centre} │"),
            format!("{}───{}", c[2], c[3]),
        ]
    }
}

/// A fixed-width bar of `width` cells, `count` of `max` filled.
pub fn bar(count: usize, max: usize, width: usize) -> String {
    let filled = if max == 0 {
        0
    } else {
        ((count * width).div_ceil(max)).min(width)
    };
    let mut s = "█".repeat(filled);
    s.push_str(&"░".repeat(width - filled));
    s
}

/// How many boot-check rows are revealed after `t` animation ticks.
pub fn boot_revealed(t: u64, total: usize) -> usize {
    ((t / 3) as usize).min(total)
}

/// Which dashboard layout is showing.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum OpsView {
    /// Status core, threat posture, active ops, audit tail, callout.
    #[default]
    Overview,
    /// Scope radar and the observed attack-surface tree.
    Surface,
    /// Full-height audit stream with a filter.
    Audit,
}

impl OpsView {
    pub const ALL: [OpsView; 3] = [OpsView::Overview, OpsView::Surface, OpsView::Audit];

    pub fn label(self) -> &'static str {
        match self {
            OpsView::Overview => "overview",
            OpsView::Surface => "surface",
            OpsView::Audit => "audit",
        }
    }

    pub fn next(self) -> Self {
        let i = Self::ALL.iter().position(|v| *v == self).unwrap_or(0);
        Self::ALL[(i + 1) % Self::ALL.len()]
    }

    pub fn prev(self) -> Self {
        let i = Self::ALL.iter().position(|v| *v == self).unwrap_or(0);
        Self::ALL[(i + Self::ALL.len() - 1) % Self::ALL.len()]
    }
}

/// Audit rows matching `query`. Every whitespace-separated word must appear
/// (case-insensitively) in the row's time, action, target or status;
/// `blocked` also matches denied rows. An empty query matches everything.
pub fn filter_audit<'a>(rows: &'a [AuditLine], query: &str) -> Vec<&'a AuditLine> {
    let words: Vec<String> = query
        .split_whitespace()
        .map(|w| w.to_ascii_lowercase())
        .collect();
    rows.iter()
        .filter(|row| {
            let hay = format!(
                "{} {} {} {} {}",
                row.time, row.action, row.target, row.decision, row.status
            )
            .to_ascii_lowercase();
            words
                .iter()
                .all(|w| hay.contains(w.as_str()) || (w == "blocked" && row.is_denied()))
        })
        .collect()
}

/// One target the audit log has touched, with what was attempted against it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SurfaceNode {
    pub target: String,
    /// `(action, blocked)`, deduplicated, in first-seen order.
    pub actions: Vec<(String, bool)>,
}

impl SurfaceNode {
    /// True when every attempt against this target was refused: it is
    /// outside the authorized scope.
    pub fn out_of_scope(&self) -> bool {
        !self.actions.is_empty() && self.actions.iter().all(|(_, blocked)| *blocked)
    }
}

/// The *observed* surface: targets and actions taken from the audit log. It
/// is a map of what was touched, not a network topology.
pub fn surface_nodes(rows: &[AuditLine]) -> Vec<SurfaceNode> {
    let mut nodes: Vec<SurfaceNode> = Vec::new();
    for row in rows {
        if row.target == "-" {
            continue;
        }
        let entry = (row.action.clone(), row.is_denied());
        match nodes.iter_mut().find(|n| n.target == row.target) {
            Some(node) => {
                if !node.actions.contains(&entry) {
                    node.actions.push(entry);
                }
            }
            None => nodes.push(SurfaceNode {
                target: row.target.clone(),
                actions: vec![entry],
            }),
        }
    }
    nodes
}

/// What one radar cell shows.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RadarCell {
    Empty,
    Ring,
    Centre,
    Sweep,
    /// A target the audit shows as in scope.
    Blip,
    /// A target whose every attempt was refused.
    BlipBlocked,
}

fn fnv(s: &str) -> u64 {
    let mut h = 0xcbf29ce484222325u64;
    for b in s.bytes() {
        h ^= u64::from(b);
        h = h.wrapping_mul(0x100000001b3);
    }
    h
}

/// A `w`x`h` radar: an elliptical ring, a sweep line at animation tick `t`,
/// and one blip per surface node at a stable position derived from its name.
pub fn radar(nodes: &[SurfaceNode], w: usize, h: usize, t: u64) -> Vec<Vec<RadarCell>> {
    let mut grid = vec![vec![RadarCell::Empty; w]; h];
    if w < 5 || h < 3 {
        return grid;
    }
    let (cx, cy) = ((w - 1) as f64 / 2.0, (h - 1) as f64 / 2.0);
    let (rx, ry) = (cx, cy);
    let put = |grid: &mut Vec<Vec<RadarCell>>, x: f64, y: f64, c: RadarCell| {
        let (xi, yi) = (x.round() as i64, y.round() as i64);
        if xi >= 0 && yi >= 0 && (xi as usize) < w && (yi as usize) < h {
            grid[yi as usize][xi as usize] = c;
        }
    };
    // Ring: sample the ellipse densely enough that no gap shows.
    for step in 0..(4 * w.max(h)) {
        let a = step as f64 / (4 * w.max(h)) as f64 * std::f64::consts::TAU;
        put(
            &mut grid,
            cx + rx * a.cos(),
            cy + ry * a.sin(),
            RadarCell::Ring,
        );
    }
    // Sweep: a ray from the centre that turns with the clock.
    let theta = t as f64 * 0.15;
    let samples = 2 * w.max(h);
    for i in 1..=samples {
        let f = i as f64 / samples as f64;
        put(
            &mut grid,
            cx + rx * f * theta.cos(),
            cy + ry * f * theta.sin(),
            RadarCell::Sweep,
        );
    }
    put(&mut grid, cx, cy, RadarCell::Centre);
    // Blips draw last so the sweep never hides a target.
    for node in nodes.iter().take(24) {
        let hash = fnv(&node.target);
        let a = (hash % 3600) as f64 / 3600.0 * std::f64::consts::TAU;
        let r = 0.3 + 0.62 * ((hash >> 16) % 1000) as f64 / 1000.0;
        let kind = if node.out_of_scope() {
            RadarCell::BlipBlocked
        } else {
            RadarCell::Blip
        };
        put(
            &mut grid,
            cx + rx * r * a.cos(),
            cy + ry * r * a.sin(),
            kind,
        );
    }
    grid
}

/// How loudly a callout speaks.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum CalloutLevel {
    Info,
    Warn,
    Alert,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Callout {
    pub level: CalloutLevel,
    pub text: String,
}

/// Rule-based observations about the engagement, most urgent first. Purely
/// local: no model call, no network. Always returns at least one entry.
pub fn callouts(snap: &OpsSnapshot, has_assessment: bool) -> Vec<Callout> {
    let mut out = Vec::new();
    let sev = |needle: &str| {
        snap.by_severity
            .iter()
            .filter(|(l, _)| l.to_ascii_lowercase().contains(needle))
            .map(|(_, n)| *n)
            .sum::<usize>()
    };
    let critical = sev("crit");
    if critical > 0 {
        out.push(Callout {
            level: CalloutLevel::Alert,
            text: format!("{critical} critical finding(s) open — validation recommended."),
        });
    }
    let denied = snap.denied();
    if denied > 0 {
        out.push(Callout {
            level: CalloutLevel::Warn,
            text: format!(
                "{denied} out-of-scope attempt(s) were blocked — review the audit stream."
            ),
        });
    }
    if !has_assessment {
        out.push(Callout {
            level: CalloutLevel::Info,
            text: "No active assessment. Run /hacker to load an authorized scope.".into(),
        });
    }
    if !snap.store_ok {
        out.push(Callout {
            level: CalloutLevel::Info,
            text: "Findings store offline — results will not persist.".into(),
        });
    }
    if out.is_empty() {
        out.push(Callout {
            level: CalloutLevel::Info,
            text: "All systems nominal. Awaiting operator.".into(),
        });
    }
    out.sort_by_key(|c| std::cmp::Reverse(c.level));
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::hacker::audit::{AuditLog, AuditRecord};

    fn temp_dir(tag: &str) -> std::path::PathBuf {
        let dir = std::env::temp_dir().join(format!("nova-ops-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn parses_audit_records_written_by_the_real_log() {
        let dir = temp_dir("parse");
        let log = AuditLog::open(&dir);
        log.append(
            &AuditRecord::new("allowed", "ok")
                .with_module("recon")
                .with_operation("dns")
                .with_target("example.test"),
        );
        log.append(&AuditRecord::new("denied", "denied").with_target("8.8.8.8"));
        let rows = tail_audit(&dir.join("audit.jsonl"), 10);
        assert_eq!(rows.len(), 2);
        assert_eq!(rows[0].action, "recon/dns");
        assert_eq!(rows[0].target, "example.test");
        assert_eq!(rows[0].time.len(), 8, "HH:MM:SS: {:?}", rows[0].time);
        assert!(!rows[0].is_denied());
        assert!(rows[1].is_denied());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn tail_keeps_only_the_newest_rows_and_skips_garbage() {
        let dir = temp_dir("tail");
        let path = dir.join("audit.jsonl");
        let mut body = String::from("not json\n");
        for i in 0..10 {
            body.push_str(&format!(
                "{{\"timestamp\":\"2026-01-01T00:00:{i:02}+00:00\",\"decision\":\"allowed\",\"status\":\"ok\",\"target\":\"h{i}\"}}\n"
            ));
        }
        std::fs::write(&path, body).unwrap();
        let rows = tail_audit(&path, 3);
        assert_eq!(rows.len(), 3);
        assert_eq!(rows[2].target, "h9");
        assert_eq!(rows[0].target, "h7");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn missing_log_degrades_to_empty() {
        assert!(tail_audit(Path::new("/nonexistent/nova/audit.jsonl"), 5).is_empty());
        let snap = collect(None, None, None);
        assert_eq!(snap, OpsSnapshot::default());
        assert!(!snap.store_ok);
    }

    #[test]
    fn collect_reads_findings_counts_from_the_store() {
        let dir = temp_dir("store");
        let path = dir.join("findings.db");
        let _ = crate::hacker::store::FindingsStore::open(&path).unwrap();
        let snap = collect(None, Some(&path), None);
        assert!(snap.store_ok);
        assert_eq!(snap.total_findings, 0);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn reactor_priority_is_awaiting_then_working_then_idle() {
        assert_eq!(Reactor::from_flags(true, true), Reactor::Awaiting);
        assert_eq!(Reactor::from_flags(true, false), Reactor::Working);
        assert_eq!(Reactor::from_flags(false, false), Reactor::Idle);
    }

    #[test]
    fn reactor_art_keeps_a_constant_width_in_every_state_and_frame() {
        use unicode_width::UnicodeWidthStr;
        for state in [Reactor::Idle, Reactor::Working, Reactor::Awaiting] {
            for t in 0..64 {
                for row in state.art(t) {
                    assert_eq!(UnicodeWidthStr::width(row.as_str()), 5, "{state:?} t={t}");
                }
            }
        }
    }

    #[test]
    fn bars_scale_and_never_overflow() {
        assert_eq!(bar(0, 0, 4), "░░░░");
        assert_eq!(bar(0, 5, 4), "░░░░");
        assert_eq!(bar(5, 5, 4), "████");
        assert_eq!(bar(1, 100, 4), "█░░░", "any non-zero count shows a cell");
        assert_eq!(bar(9, 5, 4), "████");
    }

    #[test]
    fn boot_reveal_is_monotonic_and_capped() {
        assert_eq!(boot_revealed(0, 5), 0);
        assert_eq!(boot_revealed(3, 5), 1);
        assert_eq!(boot_revealed(1000, 5), 5);
    }
}

#[cfg(test)]
mod surface_tests {
    use super::*;

    fn line(action: &str, target: &str, denied: bool) -> AuditLine {
        AuditLine {
            time: "14:02:31".into(),
            action: action.into(),
            target: target.into(),
            decision: if denied { "denied" } else { "allowed" }.into(),
            status: if denied { "denied" } else { "ok" }.into(),
        }
    }

    #[test]
    fn views_cycle_both_ways() {
        let mut v = OpsView::Overview;
        for want in [OpsView::Surface, OpsView::Audit, OpsView::Overview] {
            v = v.next();
            assert_eq!(v, want);
        }
        assert_eq!(OpsView::Overview.prev(), OpsView::Audit);
    }

    #[test]
    fn filter_matches_all_words_and_the_blocked_keyword() {
        let rows = vec![
            line("recon/dns", "example.test", false),
            line("web/probe", "10.0.0.12", false),
            line("network/scan", "8.8.8.8", true),
        ];
        assert_eq!(filter_audit(&rows, "").len(), 3);
        assert_eq!(filter_audit(&rows, "RECON").len(), 1);
        assert_eq!(filter_audit(&rows, "web 10.0").len(), 1);
        assert_eq!(filter_audit(&rows, "web 8.8").len(), 0);
        let blocked = filter_audit(&rows, "blocked");
        assert_eq!(blocked.len(), 1);
        assert_eq!(blocked[0].target, "8.8.8.8");
    }

    #[test]
    fn surface_groups_by_target_and_flags_out_of_scope() {
        let rows = vec![
            line("recon/dns", "a.test", false),
            line("web/probe", "a.test", false),
            line("recon/dns", "a.test", false),
            line("network/scan", "8.8.8.8", true),
            line("x", "-", false),
        ];
        let nodes = surface_nodes(&rows);
        assert_eq!(nodes.len(), 2, "the `-` placeholder target is skipped");
        assert_eq!(nodes[0].actions.len(), 2, "duplicates collapse");
        assert!(!nodes[0].out_of_scope());
        assert!(nodes[1].out_of_scope());
    }

    #[test]
    fn radar_is_bounded_stable_and_marks_blips() {
        let nodes = surface_nodes(&[
            line("recon/dns", "a.test", false),
            line("network/scan", "8.8.8.8", true),
        ]);
        for (w, h) in [(5, 3), (21, 9), (41, 15), (3, 3), (0, 0)] {
            let g = radar(&nodes, w, h, 7);
            assert_eq!(g.len(), h);
            assert!(g.iter().all(|r| r.len() == w));
        }
        let a = radar(&nodes, 21, 9, 3);
        assert_eq!(a, radar(&nodes, 21, 9, 3), "deterministic");
        let flat: Vec<_> = a.iter().flatten().collect();
        assert!(flat.contains(&&RadarCell::Blip));
        assert!(flat.contains(&&RadarCell::BlipBlocked));
        assert!(flat.contains(&&RadarCell::Sweep));
        // The sweep turns: a later tick draws a different frame.
        assert_ne!(a, radar(&nodes, 21, 9, 20));
    }

    #[test]
    fn callouts_rank_alerts_first_and_never_come_back_empty() {
        let calm = OpsSnapshot {
            store_ok: true,
            ..Default::default()
        };
        let c = callouts(&calm, true);
        assert_eq!(c.len(), 1);
        assert_eq!(c[0].level, CalloutLevel::Info);

        let hot = OpsSnapshot {
            store_ok: true,
            by_severity: vec![("critical".into(), 2)],
            audit: vec![line("network/scan", "8.8.8.8", true)],
            ..Default::default()
        };
        let c = callouts(&hot, false);
        assert_eq!(c[0].level, CalloutLevel::Alert);
        assert!(c[0].text.contains("2 critical"));
        assert_eq!(c[1].level, CalloutLevel::Warn);
        assert!(c.iter().any(|x| x.text.contains("No active assessment")));
        assert!(c.windows(2).all(|w| w[0].level >= w[1].level));
    }
}
