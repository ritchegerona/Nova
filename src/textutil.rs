//! Small pure string helpers used by the app core and the web dashboard.
//! Split out of the old TUI rendering layer, which these never depended on.

/// Truncates to `max` chars, appending an ellipsis when it has to cut.
pub fn truncate(s: &str, max: usize) -> String {
    if max == 0 {
        return String::new();
    }
    if s.chars().count() <= max {
        return s.to_string();
    }
    let mut out: String = s.chars().take(max.saturating_sub(1)).collect();
    out.push('…');
    out
}

/// Keeps the tail of a path visible (`src/…/runtime.rs`) when trimming the head.
pub fn truncate_head(s: &str, max: usize) -> String {
    if s.chars().count() <= max {
        return s.to_string();
    }
    let keep = max.saturating_sub(1);
    let tail: String = s
        .chars()
        .rev()
        .take(keep)
        .collect::<Vec<_>>()
        .into_iter()
        .rev()
        .collect();
    format!("…{tail}")
}

pub fn format_tokens(n: u64) -> String {
    if n >= 1_000_000 {
        format!("{:.1}M", n as f64 / 1_000_000.0)
    } else if n >= 1_000 {
        format!("{:.1}k", n as f64 / 1_000.0)
    } else {
        n.to_string()
    }
}

/// `3 steps` / `1 step` — count with a pluralised noun, no format-string drift.
pub fn plural(n: usize, noun: &str) -> String {
    format!("{n} {noun}{}", if n == 1 { "" } else { "s" })
}

/// The selectable theme labels (persisted in `[config] theme` and served to
/// the web dashboard). Picking a colour palette for them is the web
/// frontend's job now; the backend only validates and stores the label.
pub const THEME_LABELS: [&str; 5] = ["jarvis", "friday", "edith", "karen", "ultron"];

/// Resolves a saved/typed label back to one of [`THEME_LABELS`], or `None`.
/// Comparison strips punctuation and case, so `F.R.I.D.A.Y.` still matches `friday`.
pub fn canonical_theme_label(label: &str) -> Option<&'static str> {
    let norm = |s: &str| {
        s.trim()
            .to_ascii_lowercase()
            .chars()
            .filter(|c| c.is_ascii_alphanumeric())
            .collect::<String>()
    };
    let want = norm(label);
    THEME_LABELS.iter().find(|l| norm(l) == want).copied()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn truncate_keeps_short_strings_whole() {
        assert_eq!(truncate("hi", 10), "hi");
    }

    #[test]
    fn truncate_cuts_and_marks_long_strings() {
        assert_eq!(truncate("hello world", 5), "hell…");
    }

    #[test]
    fn canonical_theme_label_is_case_and_punctuation_insensitive() {
        assert_eq!(canonical_theme_label("F.R.I.D.A.Y."), Some("friday"));
        assert_eq!(canonical_theme_label("unknown-theme"), None);
    }
}
