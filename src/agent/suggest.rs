//! opencode-style follow-up suggestions.
//!
//! When a turn finishes, the app fires a tiny side-call (no tools, clipped
//! context) asking the model for a few short prompts the user would most
//! plausibly send next. The UI mounts them as a slim strip above the
//! composer: `Tab` cycles, `Enter` sends the highlighted one, `Esc`
//! dismisses, and typing anything dismisses and types normally.
//!
//! Only the pure logic lives here (prompt shape + reply parsing + the
//! accept/reject learning); the app owns the channel, the generation counter
//! and the rendering.
//!
//! ## Learning
//!
//! [`SuggestionMemory`] records which suggestions the user actually accepted
//! and derives keyword affinities from them. `preference_hint()` folds that
//! into the side-call prompt so the model re-offers what this user tends to
//! pick. It is deliberately crude — token frequency, no embeddings — because
//! it must stay offline, dependency-free and deterministic.

/// Result of one follow-up suggestion side-call, sent back to the UI thread.
#[derive(Debug, Clone)]
pub struct SuggestResult {
    /// Generation of the request that produced this result. A straggler from
    /// an older turn (its gen no longer current) is dropped by the app.
    pub gen: u64,
    /// Cleaned-up suggestions, ready to render and submit verbatim.
    pub items: Vec<String>,
}

/// System prompt for the side-call. Deliberately strict about shape — one
/// suggestion per line and nothing else — so parsing stays trivial and any
/// instruction-following model works.
pub const SYSTEM_PROMPT: &str = "\
You generate follow-up prompt suggestions for an AI coding assistant (web GUI and terminal UI). \
Given the last exchange, reply with exactly 3 short prompts the user would \
most plausibly send next. Rules:
- one per line, no numbering, no bullets, no quotes
- at most 8 words each, imperative voice
- concrete next actions (verify, test, commit, refactor, explore), not questions
- output ONLY the 3 lines";

/// How much of each side of the finished exchange the side-call sees. The
/// gist is enough for good suggestions; whole transcripts would only burn
/// tokens on an extra request every turn.
const CONTEXT_CHARS: usize = 2_000;

/// Upper bound for one suggestion; longer lines mean the model ignored the
/// shape instructions, so they are hard-clipped.
const MAX_ITEM_CHARS: usize = 80;

/// Builds the user-side prompt from the finished exchange.
pub fn build_request(user_text: &str, assistant_text: &str) -> String {
    format!(
        "The user asked:\n{}\n\nThe agent answered:\n{}\n\nReply with the 3 suggestion lines now.",
        clip(user_text, CONTEXT_CHARS),
        clip(assistant_text, CONTEXT_CHARS)
    )
}

/// Parses a raw completion into at most `max` suggestions: strips bullets,
/// numbering, wrapping quotes and code fences, drops blanks and duplicates,
/// clamps each item to [`MAX_ITEM_CHARS`].
pub fn parse_reply(raw: &str, max: usize) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    for line in raw.lines() {
        let mut s = line.trim();
        if s.starts_with("```") {
            continue;
        }
        // One leading bullet / numbering prefix, then whitespace.
        s = s
            .trim_start_matches(['-', '*', '•', '·', '›', '>', '▸', '‣', '–'])
            .trim();
        if let Some(rest) = s
            .strip_prefix(|c: char| c.is_ascii_digit())
            .and_then(|r| r.trim_start().strip_prefix(['.', ')']))
        {
            s = rest.trim_start();
        }
        // Wrapping quotes or backticks around the whole line.
        for pair in [('"', '"'), ('`', '`'), ('‘', '’')] {
            if s.len() >= 2 && s.starts_with(pair.0) && s.ends_with(pair.1) {
                s = s[1..s.len() - pair.1.len_utf8()].trim();
            }
        }
        if s.is_empty() {
            continue;
        }
        // Case-insensitive dedupe: the same action twice helps nobody. Long
        // lines mean the model ignored the shape rules, so they are clipped.
        let item = if s.chars().count() > MAX_ITEM_CHARS {
            format!(
                "{}…",
                s.chars().take(MAX_ITEM_CHARS - 1).collect::<String>()
            )
        } else {
            s.to_string()
        };
        if out.iter().any(|i| i.eq_ignore_ascii_case(&item)) {
            continue;
        }
        out.push(item);
        if out.len() == max {
            break;
        }
    }
    out
}

/// Hard character clip that keeps the text a valid prompt fragment.
fn clip(text: &str, max: usize) -> String {
    if text.chars().count() <= max {
        return text.to_string();
    }
    let mut out: String = text.chars().take(max).collect();
    out.push('…');
    out
}

/// Affinity-tracking over accepted follow-up suggestions.
///
/// Records every accepted (and, implicitly, every *shown but not accepted*)
/// suggestion, and derives which words this user gravitates toward. The hint
/// is appended to the side-call prompt so the model favours those actions.
///
/// Bounded on purpose: scores are clamped and rejected rows subtract, so one
/// bad suggestion cannot outvote several good ones. No persistence — a
/// session's taste is a session's.
#[derive(Debug, Clone, Default)]
pub struct SuggestionMemory {
    /// word -> score. Higher means "this user picks suggestions like this".
    affinity: std::collections::HashMap<String, i32>,
    /// Accepted-suggestion count, for the hint's phrasing.
    accepted: usize,
    /// Suggestions shown but never picked (the strip was dismissed or a
    /// different row was chosen).
    rejected: usize,
}

/// Words too common or too short to signal anything. Kept small and explicit
/// rather than pulling in a stopword list.
const STOPWORDS: &[&str] = &[
    "the", "a", "an", "and", "or", "to", "for", "of", "in", "on", "with", "it", "is", "be", "this",
    "that", "run", "add", "fix", "make", "use", "new",
];

/// Multiplier applied to an accepted row's words; a *rejected* row subtracts a
/// smaller amount, so one bad suggestion cannot outvote several good ones.
const ACCEPT_WEIGHT: i32 = 3;
const REJECT_WEIGHT: i32 = 1;
/// Scores are clamped to this magnitude so no single word runs away.
const AFFINITY_CAP: i32 = 24;

impl SuggestionMemory {
    /// Records the strip the user was shown and which row they took. `None`
    /// means the strip was dismissed without a pick.
    ///
    /// Pass the full list that was displayed: every row other than `chosen`
    /// counts as a (weak) rejection, which is what makes the signal work.
    pub fn record_choice(&mut self, shown: &[String], chosen: Option<usize>) {
        for (idx, text) in shown.iter().enumerate() {
            let weight = if Some(idx) == chosen {
                ACCEPT_WEIGHT
            } else {
                REJECT_WEIGHT
            };
            let sign = if Some(idx) == chosen { 1 } else { -1 };
            for word in keywords(text) {
                let entry = self.affinity.entry(word).or_insert(0);
                *entry = (*entry + sign * weight).clamp(-AFFINITY_CAP, AFFINITY_CAP);
            }
        }
        if chosen.is_some() {
            self.accepted += 1;
        } else {
            self.rejected += 1;
        }
    }

    /// True once there is enough signal to be worth biasing the prompt. Before
    /// that, the hint is empty and behaviour is exactly the old one.
    pub fn has_signal(&self) -> bool {
        self.accepted >= 2
    }

    /// The bias line to append to the side-call prompt, or an empty string
    /// when there is nothing to say. Ranks words by score, then alphabetically,
    /// so the output is deterministic.
    pub fn preference_hint(&self) -> String {
        if !self.has_signal() {
            return String::new();
        }
        let mut ranked: Vec<(&String, &i32)> = self
            .affinity
            .iter()
            .filter(|(_, score)| **score > 0)
            .collect();
        ranked.sort_by(|a, b| b.1.cmp(a.1).then_with(|| a.0.cmp(b.0)));
        let words: Vec<&str> = ranked.iter().take(6).map(|(w, _)| w.as_str()).collect();
        format!(
            "\n\nThe user has recently preferred suggestions involving: {}.",
            words.join(", ")
        )
    }

    /// Diagnostics for tests and the ops panel.
    pub fn stats(&self) -> (usize, usize) {
        (self.accepted, self.rejected)
    }
}

/// Lowercased, stopword-filtered, de-duplicated words of one suggestion.
fn keywords(text: &str) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    for raw in text.split(|c: char| !c.is_alphanumeric()) {
        let word = raw.trim().to_ascii_lowercase();
        if word.len() < 3 || STOPWORDS.contains(&word.as_str()) {
            continue;
        }
        if !out.contains(&word) {
            out.push(word);
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parse_strips_bullets_numbering_and_quotes() {
        let raw =
            "1. run the tests\n- commit the fix\n* `add a changelog entry`\n\"deploy to staging\"";
        assert_eq!(
            parse_reply(raw, 4),
            vec![
                "run the tests",
                "commit the fix",
                "add a changelog entry",
                "deploy to staging"
            ]
        );
    }

    #[test]
    fn parse_drops_blanks_fences_and_duplicates() {
        let raw = "```\nrun the tests\n\nRun the tests\n```\ncommit the fix";
        assert_eq!(parse_reply(raw, 3), vec!["run the tests", "commit the fix"]);
    }

    #[test]
    fn parse_caps_at_max_and_clips_long_lines() {
        let raw = "a\nb\nc\nd";
        assert_eq!(parse_reply(raw, 3).len(), 3);
        let long = "x".repeat(200);
        let parsed = parse_reply(&long, 1);
        assert_eq!(parsed.len(), 1);
        assert!(parsed[0].chars().count() <= MAX_ITEM_CHARS);
        assert!(parsed[0].ends_with('…'));
    }

    #[test]
    fn parse_empty_reply_yields_no_items() {
        assert!(parse_reply("", 3).is_empty());
        assert!(parse_reply("   \n  \n", 3).is_empty());
    }

    #[test]
    fn request_carries_both_sides_and_clips() {
        let req = build_request("fix the bug", "done, here is the diff");
        assert!(req.contains("fix the bug"));
        assert!(req.contains("done, here is the diff"));
        let long_user = "u".repeat(5_000);
        let req = build_request(&long_user, "ok");
        assert!(req.chars().count() < CONTEXT_CHARS * 2 + 200);
        assert!(req.contains('…'));
    }

    #[test]
    fn memory_stays_silent_until_there_is_signal() {
        let mut mem = SuggestionMemory::default();
        assert!(!mem.has_signal());
        assert!(mem.preference_hint().is_empty(), "no hint before signal");
        // One accept is not yet a taste.
        mem.record_choice(&["run the tests".into(), "commit now".into()], Some(0));
        assert!(!mem.has_signal());
        assert!(mem.preference_hint().is_empty());
        // The second accept crosses the threshold.
        mem.record_choice(&["run the tests".into(), "commit now".into()], Some(0));
        assert!(mem.has_signal());
        let hint = mem.preference_hint();
        assert!(
            hint.contains("tests"),
            "accepted word should surface: {hint}"
        );
    }

    #[test]
    fn memory_favours_repeatedly_accepted_words() {
        let mut mem = SuggestionMemory::default();
        // "tests" accepted three times, "deploy" rejected each time.
        for _ in 0..3 {
            mem.record_choice(
                &["verify the tests".into(), "deploy the cluster".into()],
                Some(0),
            );
        }
        let hint = mem.preference_hint();
        assert!(hint.contains("tests"), "{hint}");
        assert!(
            !hint.contains("deploy"),
            "rejected words are excluded: {hint}"
        );
        assert_eq!(mem.stats(), (3, 0));
    }

    #[test]
    fn rejection_does_not_outvote_several_accepts() {
        let mut mem = SuggestionMemory::default();
        // Two accepts outweigh one rejection of the same word.
        mem.record_choice(&["profile the queries".into()], Some(0));
        mem.record_choice(&["profile the queries".into()], Some(0));
        mem.record_choice(&["profile the queries".into(), "drop it".into()], None);
        // "profile" and "queries" were accepted twice and rejected once.
        let hint = mem.preference_hint();
        assert!(hint.contains("queries"), "{hint}");
    }

    #[test]
    fn hint_is_deterministic_and_rank_ordered() {
        let mut mem = SuggestionMemory::default();
        for _ in 0..4 {
            mem.record_choice(
                &["audit the schema".into(), "tune the cache".into()],
                Some(0),
            );
        }
        let a = mem.preference_hint();
        let b = mem.preference_hint();
        assert_eq!(a, b, "hint must be deterministic");
        // Only words with a positive score are offered: the accepted row's
        // words rank, and the rejected row's are filtered out entirely.
        assert!(a.contains("schema"), "{a}");
        assert!(!a.contains("cache"), "rejected word must not appear: {a}");
        // Both accepted words score equally here, so the tie-break is
        // alphabetical: "audit" before "schema".
        assert!(a.find("audit").unwrap() < a.find("schema").unwrap(), "{a}");
    }

    #[test]
    fn higher_scoring_word_ranks_ahead_of_a_lower_one() {
        let mut mem = SuggestionMemory::default();
        // "tune" is accepted in 3 suggestions (score 9); "audit" is accepted
        // twice but *rejected* once (net 3*2 - 1 = 5), so "tune" must lead.
        for _ in 0..3 {
            mem.record_choice(&["tune the index".into()], Some(0));
        }
        mem.record_choice(&["audit the index".into()], Some(0));
        mem.record_choice(&["audit the index".into(), "drop it".into()], None);
        let hint = mem.preference_hint();
        assert!(
            hint.find("tune").unwrap() < hint.find("audit").unwrap(),
            "score beats alphabet: {hint}"
        );
    }

    #[test]
    fn scores_are_clamped_so_one_word_cannot_run_away() {
        let mut mem = SuggestionMemory::default();
        for _ in 0..50 {
            mem.record_choice(&["refactor everything".into()], Some(0));
        }
        assert!(mem.has_signal());
        // Still a usable hint, not an unbounded runaway.
        let hint = mem.preference_hint();
        assert!(!hint.is_empty());
    }
}
