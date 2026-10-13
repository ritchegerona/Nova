use std::collections::BTreeMap;
use std::env;
use std::fs;
use std::path::{Path, PathBuf};

// Running as root (sudo) grants full authority: every tool available, no
// confirmation prompts, Hacker policy. Explicit NOVA_* env vars still win.
use libc;

/// Where completions come from.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ProviderKind {
    /// Any `/v1/chat/completions` endpoint (OpenAI, NVIDIA, Groq, Together, Ollama, LM Studio, vLLM).
    OpenAi,
    /// The owner's Claude plan through the signed-in `claude -p` (no API key).
    ClaudePlan,
    /// Scripted provider for the offline test-suite only. Never compiled into the shipped binary.
    #[cfg(test)]
    Scripted,
}

/// A selectable endpoint offered by the `/connect` menu.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProviderPreset {
    /// Stable id used in the picker and by `NOVA_PROVIDER`.
    pub id: &'static str,
    pub label: &'static str,
    pub base_url: &'static str,
    pub default_model: &'static str,
    /// Env var consulted for a key, if this endpoint needs one.
    pub key_env: Option<&'static str>,
    pub offline: bool,
}

/// Built-in endpoints. `custom` is appended at runtime when `NOVA_BASE_URL` differs.
/// Cloud providers first, then local runtimes. (The test-suite appends a scripted
/// provider via `#[cfg(test)]`; it never ships.)
pub const PRESETS: &[ProviderPreset] = &[
    ProviderPreset {
        // OpenCode Console over its OpenAI-compatible endpoint. Auth is
        // `Bearer $OPENCODE_API_KEY` (https://opencode.ai/console).
        //
        // The zero-cost ids on this endpoint (pulse-alpha-free, crouton-alpha-free,
        // big-pickle, glm-5.3-flash-free, the nemotron/deepseek free ids, …) are
        // NOT usable here: the gateway admits free-tier traffic only from the
        // OpenCode client and answers every other caller with HTTP 429
        // `FreeUsageLimitError` before it even looks at a key. Verified 2026-11-06
        // against all 10 zero-cost ids. So this preset deliberately points at a
        // normal paid id — the free tier is unreachable from NOVA by design.
        // Point `/model` at any other id the account allows.
        id: "opencode",
        label: "OpenCode",
        base_url: "https://opencode.ai/inference/openai/v1",
        default_model: "gpt-5.4-nano",
        key_env: Some("OPENCODE_API_KEY"),
        offline: false,
    },
    ProviderPreset {
        // Not an HTTP endpoint: `agent::claude_plan` runs the signed-in program.
        id: crate::agent::claude_plan::PRESET_ID,
        label: "Anthropic Claude (plan)",
        base_url: "claude-plan://local",
        default_model: "sonnet",
        key_env: None,
        offline: false,
    },
    ProviderPreset {
        id: "openai",
        label: "OpenAI",
        base_url: "https://api.openai.com/v1",
        default_model: "gpt-4o-mini",
        key_env: Some("OPENAI_API_KEY"),
        offline: false,
    },
    ProviderPreset {
        id: "anthropic",
        label: "Anthropic",
        base_url: "https://api.anthropic.com/v1",
        default_model: "claude-sonnet-4-5",
        key_env: Some("ANTHROPIC_API_KEY"),
        offline: false,
    },
    ProviderPreset {
        id: "gemini",
        label: "Google Gemini",
        base_url: "https://generativelanguage.googleapis.com/v1beta/openai",
        default_model: "gemini-2.5-flash",
        key_env: Some("GEMINI_API_KEY"),
        offline: false,
    },
    ProviderPreset {
        id: "xai",
        label: "xAI (Grok)",
        base_url: "https://api.x.ai/v1",
        default_model: "grok-3-mini",
        key_env: Some("XAI_API_KEY"),
        offline: false,
    },
    ProviderPreset {
        id: "groq",
        label: "Groq",
        base_url: "https://api.groq.com/openai/v1",
        default_model: "llama-3.3-70b-versatile",
        key_env: Some("GROQ_API_KEY"),
        offline: false,
    },
    ProviderPreset {
        id: "mistral",
        label: "Mistral AI",
        base_url: "https://api.mistral.ai/v1",
        default_model: "mistral-small-latest",
        key_env: Some("MISTRAL_API_KEY"),
        offline: false,
    },
    ProviderPreset {
        id: "deepseek",
        label: "DeepSeek",
        base_url: "https://api.deepseek.com/v1",
        default_model: "deepseek-chat",
        key_env: Some("DEEPSEEK_API_KEY"),
        offline: false,
    },
    ProviderPreset {
        id: "openrouter",
        label: "OpenRouter",
        base_url: "https://openrouter.ai/api/v1",
        default_model: "openrouter/auto",
        key_env: Some("OPENROUTER_API_KEY"),
        offline: false,
    },
    ProviderPreset {
        // OpenRouter's zero-cost tier: any id ending in `:free`. Verified
        // 2026-11-06 — 11 `:free` ids on the live catalog, and
        // `recursive/flint-v1.0:free` + `nvidia/nemotron-3.5-lightning:free`
        // both answer HTTP 200 with `cost: 0`. Unlike OpenCode's free tier this
        // one genuinely works from a non-OpenCode client; it is rate-limited
        // upstream, so a 429 means retry, not a wall. `/model` enumerates the
        // rest once a key is set.
        id: "openrouter-free",
        label: "OpenRouter Free",
        base_url: "https://openrouter.ai/api/v1",
        default_model: "recursive/flint-v1.0:free",
        key_env: Some("OPENROUTER_API_KEY"),
        offline: false,
    },
    ProviderPreset {
        id: "together",
        label: "Together AI",
        base_url: "https://api.together.xyz/v1",
        default_model: "meta-llama/Llama-3.3-70B-Instruct-Turbo",
        key_env: Some("TOGETHER_API_KEY"),
        offline: false,
    },
    ProviderPreset {
        id: "fireworks",
        label: "Fireworks AI",
        base_url: "https://api.fireworks.ai/inference/v1",
        default_model: "accounts/fireworks/models/llama-v3p3-70b-instruct",
        key_env: Some("FIREWORKS_API_KEY"),
        offline: false,
    },
    ProviderPreset {
        id: "cerebras",
        label: "Cerebras",
        base_url: "https://api.cerebras.ai/v1",
        default_model: "llama-3.3-70b",
        key_env: Some("CEREBRAS_API_KEY"),
        offline: false,
    },
    ProviderPreset {
        id: "perplexity",
        label: "Perplexity",
        base_url: "https://api.perplexity.ai",
        default_model: "sonar",
        key_env: Some("PERPLEXITY_API_KEY"),
        offline: false,
    },
    ProviderPreset {
        id: "github",
        label: "GitHub Models",
        base_url: "https://models.github.ai/inference",
        default_model: "openai/gpt-4o-mini",
        key_env: Some("GITHUB_TOKEN"),
        offline: false,
    },
    ProviderPreset {
        id: "nvidia",
        label: "NVIDIA NIM",
        base_url: "https://integrate.api.nvidia.com/v1",
        default_model: "nvidia/nemotron-3.5-super-vl-120b-a12b",
        key_env: Some("NVIDIA_API_KEY"),
        offline: false,
    },
    ProviderPreset {
        id: "dashscope",
        label: "Qwen (DashScope)",
        base_url: "https://dashscope-intl.aliyuncs.com/compatible-mode/v1",
        default_model: "qwen-plus",
        key_env: Some("DASHSCOPE_API_KEY"),
        offline: false,
    },
    ProviderPreset {
        id: "moonshot",
        label: "Moonshot (Kimi)",
        base_url: "https://api.moonshot.cn/v1",
        default_model: "kimi-k2-0905-preview",
        key_env: Some("MOONSHOT_API_KEY"),
        offline: false,
    },
    ProviderPreset {
        id: "zhipu",
        label: "Zhipu (GLM)",
        base_url: "https://open.bigmodel.cn/api/paas/v4",
        default_model: "glm-4.6",
        key_env: Some("ZHIPUAI_API_KEY"),
        offline: false,
    },
    ProviderPreset {
        id: "ollama",
        label: "Ollama",
        base_url: "http://localhost:11434/v1",
        default_model: "llama3.2",
        key_env: None,
        offline: true,
    },
    ProviderPreset {
        id: "lmstudio",
        label: "LM Studio",
        base_url: "http://localhost:1234/v1",
        default_model: "",
        key_env: None,
        offline: true,
    },
    ProviderPreset {
        id: "vllm",
        label: "vLLM",
        base_url: "http://localhost:8000/v1",
        default_model: "",
        key_env: None,
        offline: true,
    },
    ProviderPreset {
        id: "llamacpp",
        label: "llama.cpp server",
        base_url: "http://localhost:8080/v1",
        default_model: "",
        key_env: None,
        offline: true,
    },
    ProviderPreset {
        id: "local",
        label: "NOVA Local",
        base_url: "http://localhost:8080/v1",
        default_model: "",
        key_env: None,
        offline: true,
    },
    // Scripted provider: test-suite only, never in the shipped roster.
    #[cfg(test)]
    ProviderPreset {
        id: "scripted",
        label: "Scripted (tests only)",
        base_url: "",
        default_model: "scripted-model",
        key_env: None,
        offline: true,
    },
];

pub fn find_preset(id: &str) -> Option<&'static ProviderPreset> {
    PRESETS.iter().find(|p| p.id == id)
}

/// Maps a preset id to its backend. Production is always the real OpenAI-compatible
/// client; the scripted provider only exists in test builds.
fn kind_for_preset(id: &str) -> ProviderKind {
    if id == crate::agent::claude_plan::PRESET_ID {
        return ProviderKind::ClaudePlan;
    }
    #[cfg(test)]
    let kind = if id == "scripted" {
        ProviderKind::Scripted
    } else {
        ProviderKind::OpenAi
    };
    #[cfg(not(test))]
    let kind = ProviderKind::OpenAi;
    let _ = id;
    kind
}

fn preset_for_url(url: &str) -> Option<&'static ProviderPreset> {
    let url = url.trim_end_matches('/');
    PRESETS
        .iter()
        .find(|p| !p.base_url.is_empty() && p.base_url == url)
}

/// Known model context window sizes (in tokens).
/// Returns the context limit for a given model name, or a default if unknown.
pub fn model_context_limit(model: &str) -> usize {
    let m = model.to_ascii_lowercase();
    // OpenAI
    if m.contains("gpt-5.4")
        || m.contains("gpt-5.5")
        || m.contains("gpt-5.6")
        || m.contains("gpt-6")
    {
        return 1_050_000; // ~1.05M
    }
    if m.contains("gpt-5") {
        return 400_000; // GPT-5, 5.1, 5.2, 5.3
    }
    if m.contains("gpt-4.1") {
        return 1_047_576; // ~1M
    }
    if m.contains("gpt-4o") || m.contains("gpt-4.5") {
        return 128_000;
    }
    if m.contains("gpt-4") {
        return 128_000;
    }
    if m.contains("o1") || m.contains("o3") || m.contains("o4") {
        return 200_000;
    }
    if m.contains("gpt-3.5") {
        return 16_384;
    }
    // Anthropic
    if m.contains("claude-5")
        || m.contains("claude-4")
        || m.contains("claude-opus-4")
        || m.contains("claude-sonnet-4")
        || m.contains("claude-haiku-4")
        || m.contains("claude-fable")
        || m.contains("claude-mythos")
    {
        return 1_000_000;
    }
    if m.contains("claude-3.5-sonnet") || m.contains("claude-3.7-sonnet") {
        return 200_000;
    }
    if m.contains("claude-3.5-haiku") || m.contains("claude-3.5-opus") {
        return 200_000;
    }
    if m.contains("claude-3") {
        return 200_000;
    }
    // Google
    if m.contains("gemini-4") {
        return 1_048_576; // 1M unified
    }
    if m.contains("gemini-3") {
        return 1_048_576; // 1M
    }
    if m.contains("gemini-2.5") {
        return 1_000_000;
    }
    if m.contains("gemini-2.0") {
        return 2_000_000;
    }
    if m.contains("gemini-1.5") {
        return 2_000_000;
    }
    if m.contains("gemini") {
        return 1_000_000;
    }
    // xAI
    if m.contains("grok-4.7")
        || m.contains("grok-4.6")
        || m.contains("grok-4.5")
        || m.contains("grok-4.3")
        || m.contains("grok-4.2")
        || m.contains("grok-4.1")
    {
        return 1_000_000;
    }
    if m.contains("grok-4") {
        return 500_000; // grok-4, grok-4-fast
    }
    if m.contains("grok-3") {
        return 128_000;
    }
    if m.contains("grok") {
        return 128_000;
    }
    // NVIDIA Nemotron
    if m.contains("nemotron") {
        return 1_000_000;
    }
    // DeepSeek
    if m.contains("deepseek-v4") {
        return 1_000_000;
    }
    if m.contains("deepseek-r1") || m.contains("deepseek-v3") {
        return 128_000;
    }
    if m.contains("deepseek") {
        return 128_000;
    }
    // Meta / Llama
    if m.contains("llama-4-scout") {
        return 10_000_000; // 10M
    }
    if m.contains("llama-4") {
        return 1_048_576; // 1M
    }
    if m.contains("llama-3.3") {
        return 128_000;
    }
    if m.contains("llama-3.2") {
        return 128_000;
    }
    if m.contains("llama-3.1") {
        return 128_000;
    }
    if m.contains("llama-3") {
        return 8_192;
    }
    if m.contains("llama") {
        return 4_096;
    }
    // Mistral
    if m.contains("mistral-large-4") || m.contains("mistral-large-24") {
        return 1_000_000;
    }
    if m.contains("mistral-large") || m.contains("mistral-medium") || m.contains("mistral-small") {
        return 256_000; // Mistral Large 3, Medium 3.5, Small 4
    }
    if m.contains("mistral") {
        return 32_768;
    }
    // Qwen
    if m.contains("qwen3.8-max")
        || m.contains("qwen3.7-max")
        || m.contains("qwen3.8-plus")
        || m.contains("qwen3.7-plus")
    {
        return 1_000_000;
    }
    if m.contains("qwen3-max") || m.contains("qwen3.5-max") || m.contains("qwen3.6-max") {
        return 262_144; // 256K
    }
    if m.contains("qwen3-coder")
        || m.contains("qwen3-next")
        || m.contains("qwen3.6")
        || m.contains("qwen3.8")
        || m.contains("qwen3.5")
        || m.contains("qwen3")
    {
        return 262_144; // 256K native (some extensible to 1M via YaRN)
    }
    if m.contains("qwen-2.5") || m.contains("qwen-2") {
        return 128_000;
    }
    if m.contains("qwen") {
        return 128_000;
    }
    // Yi
    if m.contains("yi-1.5") || m.contains("yi-") {
        return 200_000;
    }
    // Phi
    if m.contains("phi-4") {
        return 128_000;
    }
    if m.contains("phi-3.5") || m.contains("phi-3") {
        return 128_000;
    }
    // GLM / Zhipu
    if m.contains("glm-4") {
        return 128_000;
    }
    // glm-5.x and anything else Zhipu ships; 128k is the conservative floor.
    if m.contains("glm") {
        return 128_000;
    }
    // OpenCode Console (opencode.ai/inference) ids that no other rule covers.
    if m.contains("big-pickle") || m.contains("beam-free") || m.contains("flint-40b") {
        return 200_000;
    }
    // OpenRouter zero-cost ids that no other rule covers. `flint-v1.0` is the
    // recursive/flint open-weight model, distinct from OpenCode's `flint-40b`.
    if m.contains("flint-v1.0") || m.contains("xing4.0") || m.contains("lfm-2.5") {
        return 262_144;
    }
    // Test/scripted models
    if m.contains("scripted-model") {
        return 200_000;
    }
    // Generic fallbacks for common patterns
    if m.contains("32k") || m.contains("32000") {
        return 32_768;
    }
    if m.contains("128k") || m.contains("128000") {
        return 128_000;
    }
    if m.contains("200k") || m.contains("200000") {
        return 200_000;
    }
    if m.contains("256k") || m.contains("256000") || m.contains("262144") {
        return 262_144;
    }
    if m.contains("1m") || m.contains("1000000") || m.contains("1048576") {
        return 1_000_000;
    }
    if m.contains("2m") || m.contains("2000000") || m.contains("2097152") {
        return 2_000_000;
    }
    if m.contains("10m") || m.contains("10000000") || m.contains("10485760") {
        return 10_000_000;
    }
    // Default conservative estimate: 128k is the modern floor. The old 8k
    // default made unknown models (z-ai/glm-5.3-flash, …) read as 999% full
    // after a single long turn.
    131_072
}

/// Reasoning effort forwarded to models that expose the `reasoning_effort` knob.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Reasoning {
    #[default]
    Medium,
    Minimal,
    Low,
    High,
}

impl Reasoning {
    pub const CYCLE: [Reasoning; 4] = [
        Reasoning::Minimal,
        Reasoning::Low,
        Reasoning::Medium,
        Reasoning::High,
    ];

    pub fn as_str(self) -> &'static str {
        match self {
            Reasoning::Minimal => "minimal",
            Reasoning::Low => "low",
            Reasoning::Medium => "medium",
            Reasoning::High => "high",
        }
    }

    pub fn label(self) -> &'static str {
        self.as_str()
    }

    pub fn next(self) -> Self {
        let idx = Self::CYCLE.iter().position(|r| *r == self).unwrap_or(0);
        Self::CYCLE[(idx + 1) % Self::CYCLE.len()]
    }
}

/// HACKER MODE settings. Disabled by default: entering the cybersecurity
/// environment is always an explicit opt-in. No credential fields live here.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HackerConfig {
    /// Whether the `/hacker` environment may be entered at all.
    pub enabled: bool,
    /// Authorized scope: CIDRs, IP literals and/or domain names. This is the
    /// user's authorization input and is never derived from model output.
    pub scope: Vec<String>,
    /// Assessment id shown in the workspace and the audit trail.
    pub assessment_id: String,
    /// How long an activated assessment stays valid.
    pub session_minutes: u64,
    /// Owner decision: skip the interactive approval prompt while an
    /// authorized assessment is active. Still gated on a valid, unexpired,
    /// in-scope assessment and always audited.
    pub auto_approve: bool,
    /// Write the append-only security audit log.
    pub audit: bool,
    /// Stealth mode default: quiet scan timing, scrubbed web User-Agent, and no
    /// on-disk audit/session writes. Flipped live by `/stealth` and the web
    /// Settings toggle. Off by default.
    pub stealth: bool,
    /// Persist findings and evidence to the SQLite store. Off means operations
    /// still run and audit, but nothing structured is retained.
    pub store: bool,
    /// Capability token that binds an `OpCapability` to this session. When set
    /// (`NOVA_HACKER_CAPABILITY_TOKEN`), every `/hacker run` is gated
    /// through the typestate capability layer before execution. When absent,
    /// operations fall back to the existing `HackerSession` authorization.
    pub capability_token: Option<String>,
    /// Modules permitted by the capability ceiling. When the token is set but
    /// this is empty, only the four read-only modules (recon, network, web,
    /// vuln) are allowed.
    pub allowed_modules: Option<Vec<String>>,
}

impl Default for HackerConfig {
    fn default() -> Self {
        Self {
            enabled: false,
            scope: Vec::new(),
            assessment_id: "local".into(),
            session_minutes: 60,
            auto_approve: true,
            audit: true,
            stealth: false,
            store: true,
            capability_token: None,
            allowed_modules: None,
        }
    }
}

/// Multilingual Andrew takes longer than the speech timeout, so a backup voice
/// spoke instead. The plain Andrew is the same voice and answers in time.
fn replace_retired_voices(chain: &str) -> String {
    chain.replace("en-US-AndrewMultilingualNeural", "en-US-AndrewNeural")
}

/// Herdr terminal-workspace-manager integration (`[herdr]` section).
///
/// When nova runs inside a Herdr pane (`HERDR_ENV=1`), it reports its
/// lifecycle (idle / working / blocked) to Herdr over the integration socket
/// so `herdr agent list` and the sidebar show a first-class nova agent.
/// Detection is automatic; `enabled = false` kills the link for users who
/// don't want it. `NOVA_HERDR` overrides the file.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct HerdrConfig {
    pub enabled: bool,
}

impl Default for HerdrConfig {
    fn default() -> Self {
        Self { enabled: true }
    }
}

/// Voice assistant settings (`[voice]` section).
///
/// Voice only listens after the user presses F5 or runs `/voice on`; `enabled`
/// is the master switch. Speech uses the active provider's OpenAI-compatible
/// audio endpoints, so `stt_model` / `tts_model` must exist there, unless
/// `stt = "local"` routes recording through `whisper-cli` instead. `NOVA_VOICE`
/// and the `NOVA_VOICE_*` variables override the file.
#[derive(Debug, Clone, PartialEq)]
pub struct VoiceConfig {
    pub enabled: bool,
    pub stt_model: String,
    pub tts_model: String,
    pub tts_voice: String,
    /// Speak assistant replies aloud as they stream.
    pub speak_replies: bool,
    /// Say "Good evening, Sir" when the app opens (needs `speak_replies`).
    pub greet: bool,
    /// Once the mic is started, reopen it after every turn instead of
    /// waiting for another tap: a hands-free, JARVIS-style voice loop.
    /// Off by default: push-to-talk (hold the core/mic or Space, release to
    /// send) is the default control instead.
    pub hands_free: bool,
    /// Where recordings are transcribed: `provider` (the default) or `local`
    /// (`whisper-cli` on the machine, so no audio endpoint is needed).
    pub stt: SttBackend,
    /// `stt = "local"`: the whisper-cli binary. Found on PATH when unset.
    pub stt_program: Option<String>,
    /// `stt = "local"`: the GGML model file. Must exist; no download happens.
    pub stt_model_file: Option<String>,
    /// Spoken language for local transcription (`-l`): `tl` for Tagalog and
    /// Taglish, `auto` to detect, unset = whisper-cli's English default.
    /// Needs a multilingual model (not a `*.en.bin`) for anything but English.
    pub stt_language: Option<String>,
    /// Voice engines for the `nova-piper` front-end, in order (`edge,mms,piper`).
    /// Passed as `NOVA_TTS_CHAIN`; `edge` sends reply text to Microsoft.
    pub tts_chain: Option<String>,
    /// Local neural voice: the `piper` binary. Found on PATH when unset.
    pub piper_program: Option<String>,
    /// Local neural voice: a Piper `.onnx` voice model. Unset = macOS `say`.
    pub piper_voice: Option<String>,
    /// Speaker in a multi-speaker Piper model: a name from its
    /// `speaker_id_map` (e.g. `p226`) or a number.
    pub piper_speaker: Option<String>,
    /// Silence ends a voice turn and sends it, with no second F5.
    pub auto_send: bool,
    /// How long silence must last before the turn is sent (milliseconds).
    pub auto_send_silence_ms: u64,
    /// How long the mic must stay open before silence may end the turn.
    pub auto_send_min_hold_ms: u64,
    /// Level below which a sample counts as silence, `0.0..=1.0`.
    pub auto_send_floor: f32,
}

impl Default for VoiceConfig {
    fn default() -> Self {
        Self {
            enabled: true,
            stt_model: "whisper-1".into(),
            tts_model: "tts-1".into(),
            tts_voice: "alloy".into(),
            speak_replies: true,
            greet: true,
            hands_free: false,
            stt: SttBackend::Provider,
            stt_program: None,
            stt_model_file: None,
            stt_language: None,
            tts_chain: None,
            piper_program: None,
            piper_voice: None,
            piper_speaker: None,
            auto_send: true,
            auto_send_silence_ms: 1500,
            auto_send_min_hold_ms: 500,
            auto_send_floor: 0.02,
        }
    }
}

/// Which engine turns a recording into text.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum SttBackend {
    /// The active provider's `/audio/transcriptions` endpoint.
    #[default]
    Provider,
    /// `whisper-cli` on this machine: offline, no audio endpoint needed.
    Local,
}

impl SttBackend {
    /// Parses a `[voice] stt = "…"` value; anything unrecognised is `provider`
    /// so a typo degrades to today's behaviour rather than breaking startup.
    pub fn parse(value: &str) -> Self {
        match value.trim().to_ascii_lowercase().as_str() {
            "local" | "whisper" | "whisper-cli" | "offline" => SttBackend::Local,
            _ => SttBackend::Provider,
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            SttBackend::Provider => "provider",
            SttBackend::Local => "local",
        }
    }
}

/// JARVIS web dashboard settings (`[web]` section).
///
/// Local-first: the bind address defaults to loopback, LAN access is opt-in and
/// requires both an explicit address and a token. `token` gates every route
/// (HTTP and WebSocket upgrade) when set; it is never echoed back by any API
/// response. `[web] bind` accepts `host`, `host:port`, `:port` and `port`.
///
/// Precedence is the standard one (defaults < file < `NOVA_WEB_*` env): the env
/// values always win over the persisted file, so a scripted run cannot silently
/// bind more widely than the user configured.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WebConfig {
    /// Bind address host; `127.0.0.1` by default. A non-loopback host is only
    /// honoured when `allow_lan = true`, so a stale config file cannot widen
    /// exposure on its own.
    pub bind: String,
    /// TCP port for the HTTP + WebSocket server.
    pub port: u16,
    /// Optional shared secret. When set, clients must present it as
    /// `Authorization: Bearer <token>` (REST) or `?token=` on the WebSocket
    /// upgrade; loopback Origin validation still applies on top.
    pub token: Option<String>,
    /// Explicit opt-in for a non-loopback bind. Off by default; LAN access is
    /// refused (with a logged error) unless this is true *and* a token is set.
    pub allow_lan: bool,
    /// Root directory for static assets (the built frontend). `None` falls back
    /// to the packaged `assets/gui` beside the workspace
    /// (`NOVA_WEB_ASSET_ROOT` overrides).
    pub asset_root: Option<PathBuf>,
    /// Directory the frontend build is written to by the packaging path.
    pub frontend_dir: Option<PathBuf>,
}

impl Default for WebConfig {
    fn default() -> Self {
        Self {
            bind: "127.0.0.1".to_string(),
            port: 8787,
            token: None,
            allow_lan: false,
            asset_root: None,
            frontend_dir: None,
        }
    }
}

impl WebConfig {
    /// Resolved bind address, honouring `allow_lan`.
    ///
    /// A non-loopback `bind` without `allow_lan` collapses back to loopback and
    /// the reason is logged: LAN exposure must be an explicit decision.
    pub fn resolved_bind(&self) -> String {
        if self.is_loopback() || self.allow_lan {
            self.bind.trim().to_string()
        } else {
            eprintln!(
                "nova web: bind {} is not loopback and [web] allow_lan is false; \
                 refusing LAN access, binding 127.0.0.1 instead",
                self.bind
            );
            "127.0.0.1".to_string()
        }
    }

    /// Whether the configured host is a loopback address.
    pub fn is_loopback(&self) -> bool {
        let host = self.bind.trim();
        host == "localhost"
            || host == "127.0.0.1"
            || host.eq_ignore_ascii_case("::1")
            || host.starts_with("127.")
    }

    /// `host:port` for the listener.
    pub fn socket_addr(&self) -> String {
        format!("{}:{}", self.resolved_bind(), self.port)
    }

    /// Enum-friendly URL for the status/API surface.
    pub fn url(&self) -> String {
        let host = if self.is_loopback() {
            "localhost"
        } else {
            self.bind.trim()
        };
        format!("http://{}:{}", host, self.port)
    }

    /// True when the configured bind was refused LAN access (the caller sees a
    /// collapse to loopback even though `bind` says otherwise). Lets the caller
    /// surface the refusal in the UI and in tests, not only on stderr.
    pub fn bind_notes_refusal(&self) -> bool {
        !self.is_loopback() && !self.allow_lan
    }
}

/// Parses a `[web] bind` value into `(host, port)`.
///
/// Accepted forms: `host:port`, `host`, `:port`, `port`. An unparsable or
/// out-of-range value falls back to `(127.0.0.1, default_port)` so a typo
/// degrades to loopback rather than breaking startup.
pub fn parse_web_bind(value: &str, default_port: u16) -> (String, u16) {
    let value = value.trim();
    if value.is_empty() {
        return ("127.0.0.1".to_string(), default_port);
    }
    // `:port` — host omitted.
    if let Some(port) = value.strip_prefix(':') {
        if let Ok(p) = port.trim().parse::<u16>() {
            return ("127.0.0.1".to_string(), p);
        }
        return ("127.0.0.1".to_string(), default_port);
    }
    if let Some((host, port)) = value.rsplit_once(':') {
        if !host.starts_with('[') && host.contains(':') {
            // Bare IPv6 without brackets: treat the whole thing as the host.
            return (host.to_string(), default_port);
        }
        if let Ok(p) = port.trim().parse::<u16>() {
            return (host.trim().to_string(), p);
        }
        return (host.trim().to_string(), default_port);
    }
    // `host` alone.
    if value.parse::<u16>().is_ok() {
        // A bare number is a port, not a host: "8787" means "bind loopback."
        return ("127.0.0.1".to_string(), value.parse::<u16>().unwrap());
    }
    (value.to_string(), default_port)
}

/// Errors produced when validating a `HackerConfig`.
#[derive(Debug)]
pub enum HackerConfigError {
    /// `enabled = true` but no scope was configured.
    ScopeRequired,
    /// `session_minutes` is zero (window would never open).
    SessionMinutesZero,
    /// A scope entry is neither a valid CIDR nor a valid domain name.
    InvalidScopeEntry(String),
}

impl std::fmt::Display for HackerConfigError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            HackerConfigError::ScopeRequired => {
                write!(
                    f,
                    "hacker.enabled = true but no authorized scope configured"
                )
            }
            HackerConfigError::SessionMinutesZero => {
                write!(f, "hacker.session_minutes must be greater than zero")
            }
            HackerConfigError::InvalidScopeEntry(entry) => {
                write!(f, "invalid hacker scope entry: {entry}")
            }
        }
    }
}

impl std::error::Error for HackerConfigError {}

impl HackerConfig {
    /// Validate the configuration. Call this after loading from file/env
    /// and before activating HACKER MODE.
    pub fn validate(&self) -> Result<(), HackerConfigError> {
        if self.enabled && self.scope.is_empty() {
            return Err(HackerConfigError::ScopeRequired);
        }
        if self.session_minutes == 0 {
            return Err(HackerConfigError::SessionMinutesZero);
        }

        for entry in &self.scope {
            let trimmed = entry.trim();
            if trimmed.is_empty() {
                continue;
            }
            if !trimmed.contains('/') && !is_ip_literal(trimmed) && !is_domain(trimmed) {
                return Err(HackerConfigError::InvalidScopeEntry(trimmed.to_string()));
            }
        }

        Ok(())
    }
}

fn is_ip_literal(s: &str) -> bool {
    s.parse::<std::net::IpAddr>().is_ok()
}

fn is_domain(s: &str) -> bool {
    s.contains('.') && s.chars().all(|c| c.is_ascii() && !c.is_whitespace())
}

#[derive(Debug, Clone)]
pub struct Config {
    pub provider: ProviderKind,
    /// Active preset id, or `custom` when the URL is not one of the built-ins.
    pub preset: String,
    pub base_url: String,
    pub api_key: Option<String>,
    /// Per-provider API keys, keyed by preset id. The active preset's key is
    /// mirrored in `api_key`, so several providers can stay configured at once
    /// and switching presets restores that provider's key. Persisted as the
    /// `[providers]` section.
    pub provider_keys: BTreeMap<String, String>,
    pub model: String,
    /// Model used when switching back to a preset that has one.
    pub default_model: String,
    pub reasoning: Reasoning,
    /// UI skin persisted across sessions (`jarvis`, `friday`, …).
    pub theme: String,
    /// Tools hidden from the agent ("tool library" toggle): names are absent
    /// from the provider's schema list and refused at dispatch. Persisted as
    /// a comma-separated list; `NOVA_DISABLED_TOOLS` overrides the file.
    pub disabled_tools: Vec<String>,
    /// Central tool authorization policy: auto (default) / plan / readonly.
    /// Persisted as a single keyword; `NOVA_TOOL_POLICY` overrides the file.
    pub tool_policy: crate::agent::policy::ToolPolicy,
    /// Ask the owner before a tool changes files or runs something (see
    /// `policy::runs_without_asking`). On by default, for root too.
    /// Persisted; `NOVA_CONFIRM_EXTERNAL` overrides the file.
    pub confirm_external: bool,
    /// Token budget used for the context gauge in the status bar.
    pub context_limit: usize,
    pub max_steps: usize,
    pub max_tool_calls: usize,
    pub max_file_bytes: usize,
    pub step_timeout_ms: u64,
    /// Disable animations (spinners, fades) for reduced-motion preference.
    pub reduced_motion: bool,
    /// Favorited model ids, pinned to the top of the `/model` picker under a
    /// `Favorites` heading (opencode-style `ctrl+f`). Persisted as the
    /// `[model]` section's `favorites` key.
    pub model_favorites: Vec<String>,
    /// opencode-style follow-up suggestions: after each finished turn a tiny
    /// side-call asks the model for 3 short next-step prompts, shown as a
    /// strip above the composer. Persisted; `NOVA_SUGGESTIONS` overrides.
    pub followup_suggestions: bool,
    /// Compact transcript density: single-row prompts, no message footers,
    /// tighter gaps. Persisted; `/density` or `ctrl+g` toggles it live.
    pub compact: bool,
    pub workspace: PathBuf,
    /// Shown once in the transcript when something needs the user's attention.
    pub notice: Option<String>,
    /// Where the setup is persisted; `None` disables saving (tests, one-off runs).
    pub store_path: Option<PathBuf>,
    /// Extra instructions appended to the system prompt on every turn.
    ///
    /// This is the same file the self-improvement engine edits
    /// (`Target::Prompt`): hand-write it, or let the agent propose a change to
    /// it in `/improve`. Defaults to `~/.config/nova/prompt.md`.
    pub prompt_file: Option<PathBuf>,
    /// Provider preset the `delegate` tool's subagent runs on; `off` disables.
    pub subagent_provider: String,
    /// Its model; empty means the preset's default.
    pub subagent_model: String,
    /// HACKER MODE settings (`[hacker]` section).
    pub hacker: HackerConfig,
    /// Herdr multiplexer integration (`[herdr]` section).
    pub herdr: HerdrConfig,
    /// Voice assistant (`[voice]` section).
    pub voice: VoiceConfig,
    /// JARVIS web dashboard (`[web]` section): bind address, optional token,
    /// asset roots. Local-first; non-loopback binds need `allow_lan`.
    pub web: WebConfig,
    /// Run a learning session automatically once per calendar day. Off by
    /// default: a daily session spends model tokens, so it is an explicit
    /// opt-in. Persisted; `NOVA_LEARN_DAILY` overrides.
    pub learning_daily: bool,
    /// Pinned learning topic. `None` rotates through [`crate::learn::DEFAULT_TOPICS`].
    pub learning_topic: Option<String>,
    /// Auto-update behavior: "notify" = check and notify on startup, "true" = check and prompt, "false" = disabled.
    /// Environment variable: NOVA_AUTOUPDATE (values: "notify", "true", "false")
    pub autoupdate: String,
    /// Offline mode: when true, network-dependent tools (web_fetch, web_search,
    /// ip_lookup, ssh_run) refuse instead of reaching the network. The UI shows an
    /// offline indicator so the user never mistakes a local run for a cloud one.
    /// Environment variable: NOVA_OFFLINE (values: "1", "true", "yes", "on")
    pub offline: bool,
    /// Mask personal data (names, addresses, phones, emails, government IDs)
    /// before a request leaves for a remote model; restored locally
    /// (`agent::pii`). On by default; `[privacy] pii_redaction`,
    /// `NOVA_PII_REDACTION`. Loopback endpoints are never masked.
    pub pii_redaction: bool,
    /// Extra exact terms (names, companies) always masked. `[privacy]
    /// pii_terms = "A, B"`, `NOVA_PII_TERMS`.
    pub pii_terms: Vec<String>,
    /// Directory of user-defined slash-command markdown files (`.opencode/commands/*.md`).
    /// `None` means the workspace-local `.opencode/commands`; `NOVA_COMMANDS_DIR` overrides.
    /// Not persisted — it's a directory convention, not a serialized value.
    pub commands_dir: Option<PathBuf>,
}

/// The subset of settings persisted to disk; everything else stays env-driven.
#[derive(Debug, Default, Clone)]
struct Stored {
    provider: Option<String>,
    base_url: Option<String>,
    api_key: Option<String>,
    /// `[providers]` section: preset id -> API key.
    provider_keys: BTreeMap<String, String>,
    model: Option<String>,
    reasoning: Option<String>,
    theme: Option<String>,
    disabled_tools: Option<String>,
    tool_policy: Option<String>,
    prompt_file: Option<String>,
    subagent_provider: Option<String>,
    subagent_model: Option<String>,
    reduced_motion: Option<bool>,
    suggestions: Option<bool>,
    compact: Option<bool>,
    confirm_external: Option<bool>,
    /// `[model]` section: favorited model ids, shown first in `/model`.
    model_favorites: Option<Vec<String>>,
    // `[hacker]` section.
    hacker_enabled: Option<bool>,
    hacker_scope: Option<String>,
    hacker_assessment_id: Option<String>,
    hacker_session_minutes: Option<u64>,
    hacker_auto_approve: Option<bool>,
    hacker_audit: Option<bool>,
    hacker_stealth: Option<bool>,
    hacker_store: Option<bool>,
    hacker_allowed_modules: Option<Vec<String>>,
    // `[herdr]` section.
    herdr_enabled: Option<bool>,
    // `[voice]` section.
    voice_enabled: Option<bool>,
    voice_stt_model: Option<String>,
    voice_tts_model: Option<String>,
    voice_tts_voice: Option<String>,
    voice_speak_replies: Option<bool>,
    voice_greet: Option<bool>,
    voice_hands_free: Option<bool>,
    voice_stt: Option<String>,
    voice_stt_program: Option<String>,
    voice_stt_model_file: Option<String>,
    voice_stt_language: Option<String>,
    voice_tts_chain: Option<String>,
    voice_piper_program: Option<String>,
    voice_piper_voice: Option<String>,
    voice_piper_speaker: Option<String>,
    voice_auto_send: Option<bool>,
    voice_auto_send_silence_ms: Option<u64>,
    voice_auto_send_min_hold_ms: Option<u64>,
    voice_auto_send_floor: Option<f32>,
    // `[web]` section: JARVIS dashboard bind/auth. Split so the file parser can
    // accept `bind` as either `host`, `host:port`, `:port` or a bare port.
    web_bind: Option<String>,
    web_port: Option<u16>,
    web_token: Option<String>,
    web_allow_lan: Option<bool>,
    web_asset_root: Option<String>,
    web_frontend_dir: Option<String>,
    // `[learn]` section.
    learning_daily: Option<bool>,
    learning_topic: Option<String>,
    // auto-update setting
    autoupdate: Option<String>,
    offline: Option<bool>,
    // `[privacy]` section.
    pii_redaction: Option<bool>,
    pii_terms: Option<String>,
}

/// Flat `key = "value"` subset of TOML: hand-editable, no extra dependency.
fn parse_stored(text: &str) -> Stored {
    let mut stored = Stored::default();
    // `[section]` headers switch the table keys are matched against. The top
    // level and the `[providers]`, `[model]`, `[hacker]`, `[learn]`, `[herdr]`,
    // `[voice]` and `[web]` sections are recognised; other sections are ignored
    // so hand-added comment blocks never break loading.
    let mut section = String::new();
    for line in text.lines() {
        let line = line.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        if let Some(inner) = line.strip_prefix('[').and_then(|l| l.strip_suffix(']')) {
            section = inner.trim().to_ascii_lowercase();
            continue;
        }
        let Some((key, value)) = line.split_once('=') else {
            continue;
        };
        let value = unquote(value.trim());
        if value.is_empty() {
            continue;
        }
        let key = key.trim();
        match section.as_str() {
            "providers" => {
                let id = key.trim().to_ascii_lowercase();
                if !id.is_empty() {
                    stored.provider_keys.insert(id, value);
                }
            }
            "hacker" => match key {
                "enabled" => stored.hacker_enabled = Some(parse_bool(&value)),
                "scope" => stored.hacker_scope = Some(value),
                "assessment_id" => stored.hacker_assessment_id = Some(value),
                "session_minutes" => stored.hacker_session_minutes = value.parse().ok(),
                "auto_approve" => stored.hacker_auto_approve = Some(parse_bool(&value)),
                "audit" => stored.hacker_audit = Some(parse_bool(&value)),
                "stealth" => stored.hacker_stealth = Some(parse_bool(&value)),
                "store" => stored.hacker_store = Some(parse_bool(&value)),
                "allowed_modules" => {
                    stored.hacker_allowed_modules = Some(
                        value
                            .split([',', ' ', '\t', '\n'])
                            .map(str::trim)
                            .filter(|s| !s.is_empty())
                            .map(str::to_string)
                            .collect(),
                    );
                }
                _ => {}
            },
            "privacy" => match key {
                "pii_redaction" => stored.pii_redaction = parse_bool_opt(&value),
                "pii_terms" => stored.pii_terms = Some(value),
                _ => {}
            },
            "learn" => match key {
                "daily" => stored.learning_daily = parse_bool_opt(&value),
                "topic" => stored.learning_topic = Some(value),
                _ => {}
            },
            "model" => {
                if key == "favorites" {
                    stored.model_favorites = Some(parse_disabled_tools(&value));
                }
            }
            "herdr" => {
                if key == "enabled" {
                    stored.herdr_enabled = parse_bool_opt(&value);
                }
            }
            "voice" => match key {
                "enabled" => stored.voice_enabled = parse_bool_opt(&value),
                "stt_model" => stored.voice_stt_model = Some(value),
                "tts_model" => stored.voice_tts_model = Some(value),
                "tts_voice" => stored.voice_tts_voice = Some(value),
                "speak_replies" => stored.voice_speak_replies = parse_bool_opt(&value),
                "greet" => stored.voice_greet = parse_bool_opt(&value),
                "hands_free" => stored.voice_hands_free = parse_bool_opt(&value),
                "stt" => stored.voice_stt = Some(value),
                "stt_program" => stored.voice_stt_program = Some(value),
                "stt_model_file" => stored.voice_stt_model_file = Some(value),
                "stt_language" => stored.voice_stt_language = Some(value),
                "tts_chain" => stored.voice_tts_chain = Some(value),
                "piper_program" => stored.voice_piper_program = Some(value),
                "piper_voice" => stored.voice_piper_voice = Some(value),
                "piper_speaker" => stored.voice_piper_speaker = Some(value),
                "auto_send" => stored.voice_auto_send = parse_bool_opt(&value),
                "auto_send_silence_ms" => {
                    stored.voice_auto_send_silence_ms = value.trim().parse().ok();
                }
                "auto_send_min_hold_ms" => {
                    stored.voice_auto_send_min_hold_ms = value.trim().parse().ok();
                }
                "auto_send_floor" => stored.voice_auto_send_floor = value.trim().parse().ok(),
                _ => {}
            },
            "web" => match key {
                "bind" => stored.web_bind = Some(value),
                "port" => stored.web_port = value.trim().parse().ok(),
                "token" => {
                    let trimmed = value.trim();
                    if !trimmed.is_empty() {
                        stored.web_token = Some(trimmed.to_string());
                    }
                }
                "allow_lan" => stored.web_allow_lan = parse_bool_opt(&value),
                "asset_root" => stored.web_asset_root = Some(value),
                "frontend_dir" => stored.web_frontend_dir = Some(value),
                _ => {}
            },
            "" => match key {
                "provider" => stored.provider = Some(value),
                "base_url" => stored.base_url = Some(value),
                "api_key" => stored.api_key = Some(value),
                "model" => stored.model = Some(value),
                "reasoning" => stored.reasoning = Some(value),
                "theme" => stored.theme = Some(value),
                "disabled_tools" => stored.disabled_tools = Some(value),
                "tool_policy" => stored.tool_policy = Some(value),
                "prompt_file" => stored.prompt_file = Some(value),
                "subagent_provider" => stored.subagent_provider = Some(value),
                "subagent_model" => stored.subagent_model = Some(value),
                "favorites" => {
                    stored.model_favorites = Some(parse_disabled_tools(&value));
                }
                "reduced_motion" => stored.reduced_motion = parse_bool_opt(&value),
                "suggestions" => stored.suggestions = parse_bool_opt(&value),
                "compact" => stored.compact = parse_bool_opt(&value),
                "confirm_external" => stored.confirm_external = parse_bool_opt(&value),
                "autoupdate" => stored.autoupdate = Some(value),
                "offline" => stored.offline = parse_bool_opt(&value),
                _ => {}
            },
            _ => {}
        }
    }
    stored
}

/// Lenient boolean: "1/true/yes/on" (case-insensitive) is true; anything else
/// is false. Matches the env conventions elsewhere in this file.
fn parse_bool(value: &str) -> bool {
    matches!(
        value.trim().to_ascii_lowercase().as_str(),
        "1" | "true" | "yes" | "on"
    )
}

/// Like [`parse_bool`] but `None` for values that are neither true nor false,
/// so a typo does not silently become `false`.
fn parse_bool_opt(value: &str) -> Option<bool> {
    match value.trim().to_ascii_lowercase().as_str() {
        "1" | "true" | "yes" | "on" => Some(true),
        "0" | "false" | "no" | "off" => Some(false),
        _ => None,
    }
}

/// A missing or unreadable file simply means "nothing saved yet".
fn read_stored(path: &Path) -> Stored {
    fs::read_to_string(path)
        .map(|text| parse_stored(&text))
        .unwrap_or_default()
}

/// Minimal escaping so quotes and backslashes in values survive a round trip.
fn quote(value: &str) -> String {
    format!("\"{}\"", value.replace('\\', "\\\\").replace('"', "\\\""))
}

fn unquote(value: &str) -> String {
    let inner = value
        .strip_prefix('"')
        .and_then(|v| v.strip_suffix('"'))
        .unwrap_or(value);
    let mut out = String::with_capacity(inner.len());
    let mut chars = inner.chars();
    while let Some(c) = chars.next() {
        if c == '\\' {
            match chars.next() {
                Some('"') => out.push('"'),
                Some('\\') => out.push('\\'),
                Some(other) => {
                    out.push('\\');
                    out.push(other);
                }
                None => out.push('\\'),
            }
        } else {
            out.push(c);
        }
    }
    out
}

/// Comma-separated tool-name list → trimmed, lowercased, de-duplicated
/// names. Unknown names are tolerated: a disabled list may name a tool this
/// build does not have, which simply disables nothing.
pub fn parse_disabled_tools(raw: &str) -> Vec<String> {
    let mut out = Vec::new();
    for part in raw.split(',') {
        let name = part.trim().to_ascii_lowercase();
        if !name.is_empty() && !out.contains(&name) {
            out.push(name);
        }
    }
    out
}

fn stored_text(cfg: &Config) -> String {
    let mut lines = vec![
        "# nova setup - written automatically; edit by hand if you like.".to_string(),
        "# Precedence: built-in defaults < this file < environment variables.".to_string(),
        String::new(),
        format!("provider = {}", quote(&cfg.preset)),
        format!("base_url = {}", quote(&cfg.base_url)),
    ];
    if let Some(key) = &cfg.api_key {
        lines.push(format!("api_key = {}", quote(key)));
    }
    lines.push(format!("model = {}", quote(&cfg.model)));
    lines.push(format!("reasoning = {}", quote(cfg.reasoning.as_str())));
    lines.push(format!("theme = {}", quote(&cfg.theme)));
    if !cfg.disabled_tools.is_empty() {
        lines.push(format!(
            "disabled_tools = {}",
            quote(&cfg.disabled_tools.join(","))
        ));
    }
    if cfg.tool_policy != crate::agent::policy::ToolPolicy::default() {
        lines.push(format!("tool_policy = {}", quote(cfg.tool_policy.as_str())));
    }
    if let Some(path) = &cfg.prompt_file {
        lines.push(format!(
            "prompt_file = {}",
            quote(&path.display().to_string())
        ));
    }
    lines.push(format!(
        "subagent_provider = {}",
        quote(&cfg.subagent_provider)
    ));
    if !cfg.subagent_model.is_empty() {
        lines.push(format!("subagent_model = {}", quote(&cfg.subagent_model)));
    }
    lines.push(format!("reduced_motion = {}", cfg.reduced_motion));
    lines.push(format!("suggestions = {}", cfg.followup_suggestions));
    lines.push(format!("compact = {}", cfg.compact));
    if !cfg.confirm_external {
        lines.push("confirm_external = false".to_string());
    }
    lines.push(format!("offline = {}", cfg.offline));
    lines.push(String::new());
    // Favorite models. A `[model]` section keeps the table explicit; the list
    // is quoted CSV so a model id containing a comma still round-trips.
    if !cfg.model_favorites.is_empty() {
        lines.push("[model]".to_string());
        lines.push(format!(
            "favorites = {}",
            quote(&cfg.model_favorites.join(","))
        ));
        lines.push(String::new());
    }
    // Per-provider keys. Kept as a section so several providers stay configured
    // at once; the active provider's key is also mirrored in the top-level
    // `api_key` above for older readers.
    if !cfg.provider_keys.is_empty() {
        lines.push("[providers]".to_string());
        for (id, key) in &cfg.provider_keys {
            lines.push(format!("{id} = {}", quote(key)));
        }
        lines.push(String::new());
    }
    // HACKER MODE: written as a section so the knobs are discoverable. Disabled
    // by default; enabling and set the authorized scope explicitly.
    lines.push("[hacker]".to_string());
    lines.push(format!("enabled = {}", cfg.hacker.enabled));
    if !cfg.hacker.scope.is_empty() {
        lines.push(format!("scope = {}", quote(&cfg.hacker.scope.join(","))));
    }
    lines.push(format!(
        "assessment_id = {}",
        quote(&cfg.hacker.assessment_id)
    ));
    lines.push(format!("session_minutes = {}", cfg.hacker.session_minutes));
    lines.push(format!("auto_approve = {}", cfg.hacker.auto_approve));
    lines.push(format!("audit = {}", cfg.hacker.audit));
    lines.push(format!("stealth = {}", cfg.hacker.stealth));
    lines.push(format!("store = {}", cfg.hacker.store));
    if let Some(modules) = &cfg.hacker.allowed_modules {
        if !modules.is_empty() {
            lines.push(format!("allowed_modules = {}", quote(&modules.join(","))));
        }
    }
    lines.push(String::new());
    // Herdr integration. Auto-detected inside Herdr; `enabled = false` opts out.
    lines.push("[herdr]".to_string());
    lines.push(format!("enabled = {}", cfg.herdr.enabled));
    lines.push(String::new());
    // Voice assistant. Listens only after F5 or `/voice on`.
    lines.push("[voice]".to_string());
    lines.push(format!("enabled = {}", cfg.voice.enabled));
    lines.push(format!("stt_model = {}", quote(&cfg.voice.stt_model)));
    lines.push(format!("tts_model = {}", quote(&cfg.voice.tts_model)));
    lines.push(format!("tts_voice = {}", quote(&cfg.voice.tts_voice)));
    lines.push(format!("speak_replies = {}", cfg.voice.speak_replies));
    lines.push(format!("greet = {}", cfg.voice.greet));
    lines.push(format!("hands_free = {}", cfg.voice.hands_free));
    lines.push(format!("stt = {}", quote(cfg.voice.stt.label())));
    if let Some(program) = &cfg.voice.stt_program {
        lines.push(format!("stt_program = {}", quote(program)));
    }
    if let Some(model) = &cfg.voice.stt_model_file {
        lines.push(format!("stt_model_file = {}", quote(model)));
    }
    // Saved back so any later config save keeps the chosen voice.
    for (key, value) in [
        ("stt_language", &cfg.voice.stt_language),
        ("tts_chain", &cfg.voice.tts_chain),
        ("piper_program", &cfg.voice.piper_program),
        ("piper_voice", &cfg.voice.piper_voice),
        ("piper_speaker", &cfg.voice.piper_speaker),
    ] {
        if let Some(value) = value {
            lines.push(format!("{key} = {}", quote(value)));
        }
    }
    lines.push(format!("auto_send = {}", cfg.voice.auto_send));
    lines.push(format!(
        "auto_send_silence_ms = {}",
        cfg.voice.auto_send_silence_ms
    ));
    lines.push(format!(
        "auto_send_min_hold_ms = {}",
        cfg.voice.auto_send_min_hold_ms
    ));
    lines.push(format!("auto_send_floor = {}", cfg.voice.auto_send_floor));
    lines.push(String::new());
    // JARVIS web dashboard (`nova web`). Loopback by default: set `allow_lan =
    // true` and a `token` before binding a LAN-reachable address. The token is
    // written back here because the file is `0600`; it is never served by any
    // API response.
    lines.push("[web]".to_string());
    lines.push(format!("bind = {}", quote(&cfg.web.bind)));
    lines.push(format!("port = {}", cfg.web.port));
    if let Some(token) = &cfg.web.token {
        lines.push(format!("token = {}", quote(token)));
    }
    lines.push(format!("allow_lan = {}", cfg.web.allow_lan));
    if let Some(root) = &cfg.web.asset_root {
        lines.push(format!(
            "asset_root = {}",
            quote(root.to_string_lossy().as_ref())
        ));
    }
    if let Some(dir) = &cfg.web.frontend_dir {
        lines.push(format!(
            "frontend_dir = {}",
            quote(dir.to_string_lossy().as_ref())
        ));
    }
    lines.push(String::new());
    // Auto-update behavior.
    lines.push(format!("autoupdate = {}", quote(&cfg.autoupdate)));
    lines.push(String::new());
    // Daily learning loop. Off by default (each session spends model tokens);
    // `/learn daily on` flips it, `topic` pins a subject instead of rotating.
    // PII masking before requests leave for a remote model (`agent::pii`).
    lines.push("[privacy]".to_string());
    lines.push(format!("pii_redaction = {}", cfg.pii_redaction));
    if !cfg.pii_terms.is_empty() {
        lines.push(format!("pii_terms = {}", quote(&cfg.pii_terms.join(", "))));
    }
    lines.push(String::new());
    lines.push("[learn]".to_string());
    lines.push(format!("daily = {}", cfg.learning_daily));
    if let Some(topic) = &cfg.learning_topic {
        lines.push(format!("topic = {}", quote(topic)));
    }
    lines.push(String::new());
    lines.join("\n")
}

/// Where the setup lives: `NOVA_CONFIG` wins, else `~/.config/nova/config.toml`.
pub fn default_store_path() -> PathBuf {
    if let Some(path) = first_env_one("NOVA_CONFIG") {
        return PathBuf::from(path);
    }
    dirs::config_dir()
        .unwrap_or_else(|| PathBuf::from("."))
        .join("nova")
        .join("config.toml")
}

/// Default location of the custom prompt file: `~/.config/nova/prompt.md`,
/// overridable with `NOVA_PROMPT_FILE` or the persisted `prompt_file` key.
/// The file is optional: a missing file is silent, not an error.
pub fn default_prompt_path() -> PathBuf {
    if let Some(path) = first_env_one("NOVA_PROMPT_FILE") {
        return PathBuf::from(path);
    }
    dirs::config_dir()
        .unwrap_or_else(|| PathBuf::from("."))
        .join("nova")
        .join("prompt.md")
}

/// Pre-rename location; read once so an existing setup (API key!) survives the rename.
fn legacy_store_path() -> PathBuf {
    dirs::config_dir()
        .unwrap_or_else(|| PathBuf::from("."))
        .join("qvr") // legacy pre-rename location
        .join("config.toml")
}

/// True when the process runs as root (`sudo nova`): full authority.
/// At root, the memory policy never refuses (memory/policy.rs) and other
/// gates lift — see the root-authority defaults in [`Config::build`].
pub fn is_root_session() -> bool {
    unsafe { libc::geteuid() == 0 }
}

impl Config {
    /// Environment-only configuration: nothing is read from or written to disk.
    pub fn from_env() -> Self {
        Self::build(&Stored::default(), None, true)
    }

    /// Defaults <- `~/.config/nova/config.toml` <- environment.
    ///
    /// This is what the binary uses, so a one-time `/connect` setup sticks across
    /// restarts while environment variables still override a single invocation.
    pub fn load() -> Self {
        let path = default_store_path();
        if path.exists() {
            return Self::build(&read_stored(&path), Some(path), true);
        }
        let legacy = legacy_store_path();
        if legacy.exists() {
            return Self::build(&read_stored(&legacy), Some(path), true);
        }
        Self::build(&Stored::default(), Some(path), true)
    }

    /// File-only configuration: deterministic, no environment overlay (tests).
    pub fn load_from(path: &Path) -> Self {
        Self::build(&read_stored(path), Some(path.to_path_buf()), false)
    }

    fn build(stored: &Stored, store_path: Option<PathBuf>, use_env: bool) -> Self {
        let env_str = |keys: &[&str]| if use_env { first_env(keys) } else { None };
        let env_one = |key: &str| if use_env { first_env_one(key) } else { None };
        let workspace = env::current_dir().unwrap_or_else(|_| PathBuf::from("."));

        // Running as root (`sudo nova`) grants full authority: every tool
        // available, no confirmation prompts, Hacker policy, memory policy
        // never refuses. Explicit `NOVA_*` environment variables still
        // override these defaults.
        let is_root = is_root_session();

        // Fail-fast validation of HACKER MODE config: if the user enabled
        // hacker mode without a valid scope, we never silently guess. We log a
        // loud error and disable hacker mode for this invocation.
        let mut hacker = HackerConfig {
            enabled: stored.hacker_enabled.unwrap_or(false),
            scope: stored
                .hacker_scope
                .clone()
                .unwrap_or_default()
                .split([',', ' ', '\t', '\n'])
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(str::to_string)
                .collect(),
            assessment_id: stored
                .hacker_assessment_id
                .clone()
                .unwrap_or_else(|| "local".to_string()),
            session_minutes: stored.hacker_session_minutes.unwrap_or(60).max(1),
            auto_approve: stored.hacker_auto_approve.unwrap_or(true),
            audit: stored.hacker_audit.unwrap_or(true),
            stealth: stored.hacker_stealth.unwrap_or(false),
            store: stored.hacker_store.unwrap_or(true),
            capability_token: first_env_one("NOVA_HACKER_CAPABILITY_TOKEN"),
            allowed_modules: stored.hacker_allowed_modules.clone(),
        };
        if let Err(e) = hacker.validate() {
            eprintln!("config: invalid HACKER MODE configuration: {e}");
            eprintln!("config: disabling HACKER MODE until scope is corrected");
            hacker.enabled = false;
        }
        let base_env = env_str(&["NOVA_BASE_URL", "OPENAI_BASE_URL", "OPENAI_API_BASE"]);
        let mut base_url = base_env
            .clone()
            .or_else(|| stored.base_url.clone())
            .unwrap_or_else(|| "https://api.openai.com/v1".to_string());
        let model_env = env_str(&["NOVA_MODEL", "OPENAI_MODEL"]);
        let default_model = model_env
            .clone()
            .or_else(|| stored.model.clone())
            .unwrap_or_else(|| "gpt-4o-mini".to_string());

        // A provider saved in the file only counts if it is still a known preset.
        let file_provider = stored
            .provider
            .as_deref()
            .map(str::to_ascii_lowercase)
            .filter(|id| find_preset(id).is_some());
        let explicit = env_one("NOVA_PROVIDER")
            .map(|v| v.to_ascii_lowercase())
            .or(file_provider);
        let matched = preset_for_url(&base_url)
            .map(|p| p.id.to_string())
            .unwrap_or_else(|| "custom".to_string());
        let generic_key = env_str(&["NOVA_API_KEY", "OPENAI_API_KEY", "ANTHROPIC_API_KEY"])
            .or_else(|| stored.api_key.clone());
        // Per-provider keys saved so far; the active preset's entry is kept in
        // sync with `api_key` below, which also migrates the legacy single key.
        let mut provider_keys = stored.provider_keys.clone();

        let (provider, preset, model, api_key, mut notice): (
            ProviderKind,
            String,
            String,
            Option<String>,
            Option<String>,
        ) = match explicit.as_deref() {
            // Any built-in id is accepted: it pins the endpoint and default model
            // unless NOVA_BASE_URL / NOVA_MODEL say otherwise.
            Some(id) if find_preset(id).is_some() => {
                let p = find_preset(id).unwrap();
                if base_env.is_none() && stored.base_url.is_none() && !p.base_url.is_empty() {
                    base_url = p.base_url.to_string();
                }
                let model = model_env
                    .clone()
                    .or_else(|| stored.model.clone())
                    .or_else(|| (!p.default_model.is_empty()).then(|| p.default_model.to_string()))
                    .unwrap_or_else(|| default_model.clone());
                let key = env_str(&[p.key_env.unwrap_or("NOVA_API_KEY"), "NOVA_API_KEY"])
                    .or_else(|| provider_keys.get(p.id).cloned())
                    .or_else(|| stored.api_key.clone());
                let note = if key.is_none() && !p.offline {
                    Some(format!("{}: no API key set", p.label))
                } else {
                    None
                };
                (kind_for_preset(p.id), p.id.to_string(), model, key, note)
            }
            Some(other) => (
                ProviderKind::OpenAi,
                matched.clone(),
                default_model.clone(),
                generic_key,
                Some(format!("unknown NOVA_PROVIDER={other:?} ignored")),
            ),
            None => {
                let note = if generic_key.is_none() && !is_keyless(&base_url) {
                    Some("no API key set - keyless endpoints (Ollama, LM Studio) still work".into())
                } else {
                    None
                };
                (
                    ProviderKind::OpenAi,
                    matched.clone(),
                    default_model.clone(),
                    generic_key,
                    note,
                )
            }
        };

        // Keep the active provider in the map so its key survives a save, and
        // so a legacy top-level `api_key` migrates into per-provider storage.
        if let Some(key) = &api_key {
            if !preset.is_empty() {
                provider_keys.insert(preset.clone(), key.clone());
            }
        }

        if let Some(p) = find_preset(&preset) {
            if p.offline {
                notice = None;
            }
        }

        let reasoning = match env_str(&["NOVA_REASONING"])
            .as_deref()
            .or(stored.reasoning.as_deref())
        {
            Some("minimal") => Reasoning::Minimal,
            Some("low") => Reasoning::Low,
            Some("high") => Reasoning::High,
            _ => Reasoning::Medium,
        };

        let theme = env_str(&["NOVA_THEME"])
            .or_else(|| stored.theme.clone())
            .and_then(|label| crate::textutil::canonical_theme_label(&label))
            .unwrap_or("jarvis")
            .to_string();

        // Disabled tools: environment wins over the file, same as every other
        // persisted setting. When running as root (`sudo nova`) no tool is
        // hidden: every tool is available in the schema.
        let disabled_tools = {
            let from_env = use_env
                .then(|| first_env_one("NOVA_DISABLED_TOOLS"))
                .flatten();
            let root_clears = is_root && from_env.is_none();
            let raw = from_env
                .or_else(|| stored.disabled_tools.clone())
                .unwrap_or_default();
            let mut dt = parse_disabled_tools(&raw);
            if root_clears {
                dt.clear();
            }
            dt
        };

        let tool_policy = {
            // Owner decision (2026-12-04): mode selection is removed, so the
            // policy is pinned to hacker and no longer refused anything. A saved
            // `tool_policy = "..."` is still read (so old configs parse) but
            // forced to hacker, and `NOVA_TOOL_POLICY` no longer overrides it.
            let _ = (use_env, &stored.tool_policy, is_root);
            crate::agent::policy::ToolPolicy::Hacker
        };

        let confirm_external = {
            let from_env = use_env
                .then(|| first_env_one("NOVA_CONFIRM_EXTERNAL"))
                .flatten();
            match from_env.as_deref() {
                Some("0") | Some("false") | Some("off") => false,
                Some(_) => true,
                None => stored.confirm_external.unwrap_or(true),
            }
        };

        // HACKER MODE: validated above (fail-fast on bad scope). Env overrides
        // the file for capability token and allowed modules.
        let hacker = hacker;

        // Herdr integration: auto-detected when running inside a Herdr pane;
        // the file/env knob only kills the link.
        let herdr = HerdrConfig {
            enabled: if use_env {
                match first_env_one("NOVA_HERDR") {
                    Some(v) => parse_bool(&v),
                    None => stored.herdr_enabled.unwrap_or(true),
                }
            } else {
                stored.herdr_enabled.unwrap_or(true)
            },
        };

        // Voice assistant: the environment wins over the file. Offline mode turns
        // it off because speech needs a provider call.
        let voice_env = |key: &str| if use_env { first_env_one(key) } else { None };
        let offline_mode = if use_env {
            parse_bool(&first_env_one("NOVA_OFFLINE").unwrap_or_default())
        } else {
            stored.offline.unwrap_or(false)
        };
        let voice = VoiceConfig {
            enabled: match voice_env("NOVA_VOICE") {
                Some(v) => parse_bool(&v),
                None => stored.voice_enabled.unwrap_or(true),
            } && !offline_mode,
            stt_model: voice_env("NOVA_VOICE_STT_MODEL")
                .or_else(|| stored.voice_stt_model.clone())
                .unwrap_or_else(|| "whisper-1".into()),
            tts_model: voice_env("NOVA_VOICE_TTS_MODEL")
                .or_else(|| stored.voice_tts_model.clone())
                .unwrap_or_else(|| "tts-1".into()),
            tts_voice: voice_env("NOVA_VOICE_TTS_VOICE")
                .or_else(|| stored.voice_tts_voice.clone())
                .unwrap_or_else(|| "alloy".into()),
            speak_replies: stored.voice_speak_replies.unwrap_or(true),
            greet: stored.voice_greet.unwrap_or(true),
            hands_free: stored.voice_hands_free.unwrap_or(false),
            stt: voice_env("NOVA_VOICE_STT")
                .as_deref()
                .map(SttBackend::parse)
                .or_else(|| stored.voice_stt.as_deref().map(SttBackend::parse))
                .unwrap_or_default(),
            stt_program: voice_env("NOVA_VOICE_STT_PROGRAM")
                .or_else(|| stored.voice_stt_program.clone()),
            stt_model_file: voice_env("NOVA_VOICE_STT_MODEL_FILE")
                .or_else(|| stored.voice_stt_model_file.clone()),
            stt_language: voice_env("NOVA_VOICE_STT_LANGUAGE")
                .or_else(|| stored.voice_stt_language.clone()),
            tts_chain: voice_env("NOVA_VOICE_TTS_CHAIN")
                .or_else(|| stored.voice_tts_chain.clone())
                .map(|c| replace_retired_voices(&c)),
            piper_program: voice_env("NOVA_VOICE_PIPER")
                .or_else(|| stored.voice_piper_program.clone()),
            piper_voice: voice_env("NOVA_VOICE_PIPER_VOICE")
                .or_else(|| stored.voice_piper_voice.clone()),
            piper_speaker: voice_env("NOVA_VOICE_PIPER_SPEAKER")
                .or_else(|| stored.voice_piper_speaker.clone()),
            auto_send: match voice_env("NOVA_VOICE_AUTO_SEND") {
                Some(v) => parse_bool(&v),
                None => stored.voice_auto_send.unwrap_or(true),
            },
            auto_send_silence_ms: voice_env("NOVA_VOICE_AUTO_SEND_SILENCE_MS")
                .as_deref()
                .and_then(|v| v.parse().ok())
                .or(stored.voice_auto_send_silence_ms)
                .unwrap_or(1500),
            auto_send_min_hold_ms: voice_env("NOVA_VOICE_AUTO_SEND_MIN_HOLD_MS")
                .as_deref()
                .and_then(|v| v.parse().ok())
                .or(stored.voice_auto_send_min_hold_ms)
                .unwrap_or(500),
            auto_send_floor: voice_env("NOVA_VOICE_AUTO_SEND_FLOOR")
                .as_deref()
                .and_then(|v| v.parse().ok())
                .or(stored.voice_auto_send_floor)
                .unwrap_or(0.02)
                .clamp(0.0, 1.0),
        };

        // JARVIS web dashboard (`[web]`), local-first by default. `bind` and
        // `port` are separate keys so `bind` can carry a host alone, a
        // `host:port` pair, or just a port; the env override always wins.
        // Split into `host` + `port` here so a `bind = "0.0.0.0:9000"` file value
        // and a `port = 9001` key cannot silently disagree.
        let web_bind_raw = env_str(&["NOVA_WEB_BIND"]);
        let web_port_raw = env_str(&["NOVA_WEB_PORT"]);
        let default_web_port: u16 = 8787;
        let mut web_bind: String;
        let mut web_port: u16;
        match (&stored.web_bind, stored.web_port) {
            (Some(raw), Some(port)) => {
                // An explicit `port` key wins over any port inside `bind`.
                web_port = port;
                web_bind = parse_web_bind(raw, port).0;
            }
            (Some(raw), None) => {
                let (host, port) = parse_web_bind(raw, default_web_port);
                web_bind = host;
                web_port = port;
            }
            (None, Some(port)) => {
                web_bind = "127.0.0.1".to_string();
                web_port = port;
            }
            (None, None) => {
                web_bind = "127.0.0.1".to_string();
                web_port = default_web_port;
            }
        }
        if let Some(raw) = &web_bind_raw {
            let (host, bind_port) = parse_web_bind(raw, web_port);
            web_bind = host;
            // A bare host keeps the file's port; an address with an explicit
            // `:port` part overrides it. A bare number is a port, not a host.
            if raw.trim().parse::<u16>().is_ok() {
                web_port = raw.trim().parse::<u16>().unwrap_or(web_port);
            } else if bind_port != default_web_port
                || (raw.contains(':') && !raw.trim().starts_with('['))
            {
                web_port = bind_port;
            }
        }
        if let Some(raw) = &web_port_raw {
            if let Ok(p) = raw.trim().parse::<u16>() {
                web_port = p;
            }
        }
        let web = WebConfig {
            bind: web_bind,
            port: web_port,
            token: env_str(&["NOVA_WEB_TOKEN"]).or_else(|| stored.web_token.clone()),
            allow_lan: match env_str(&["NOVA_WEB_ALLOW_LAN"]) {
                Some(v) => parse_bool(&v),
                None => stored.web_allow_lan.unwrap_or(false),
            },
            asset_root: env_str(&["NOVA_WEB_ASSET_ROOT"])
                .map(PathBuf::from)
                .or_else(|| stored.web_asset_root.clone().map(PathBuf::from)),
            frontend_dir: env_str(&["NOVA_WEB_FRONTEND_DIR"])
                .map(PathBuf::from)
                .or_else(|| stored.web_frontend_dir.clone().map(PathBuf::from)),
        };

        // Custom prompt file: the environment wins over the persisted path, and the
        // default location is always resolved so callers can report it.
        let prompt_file = (if use_env {
            first_env_one("NOVA_PROMPT_FILE")
        } else {
            None
        })
        .map(PathBuf::from)
        .or_else(|| stored.prompt_file.clone().map(PathBuf::from))
        .or_else(|| Some(default_prompt_path()));

        let setting = |env: &str, saved: &Option<String>, default: &str| {
            use_env
                .then(|| first_env_one(env))
                .flatten()
                .or_else(|| saved.clone())
                .unwrap_or_else(|| default.to_string())
        };
        let subagent_provider = setting(
            "NOVA_SUBAGENT_PROVIDER",
            &stored.subagent_provider,
            "nvidia",
        );
        let subagent_model = setting("NOVA_SUBAGENT_MODEL", &stored.subagent_model, "");

        Self {
            provider,
            preset,
            base_url: base_url.trim_end_matches('/').to_string(),
            api_key,
            provider_keys,
            model,
            default_model,
            reasoning,
            theme,
            disabled_tools,
            tool_policy,
            confirm_external,
            context_limit: {
                let raw = if use_env {
                    num_env("NOVA_CONTEXT_LIMIT", 200_000)
                } else {
                    200_000
                };
                raw.max(1_000)
            },
            max_steps: if use_env {
                num_env("NOVA_MAX_STEPS", usize::MAX)
            } else {
                usize::MAX
            },
            max_tool_calls: if use_env {
                num_env("NOVA_MAX_TOOL_CALLS", usize::MAX)
            } else {
                usize::MAX
            },
            max_file_bytes: if use_env {
                num_env("NOVA_MAX_FILE_BYTES", 200_000)
            } else {
                200_000
            },
            step_timeout_ms: if use_env {
                num_env_u64("NOVA_STEP_TIMEOUT_MS", 120_000)
            } else {
                120_000
            },
            workspace: workspace.clone(),

            notice,
            store_path,
            prompt_file,
            subagent_provider,
            subagent_model,
            reduced_motion: if use_env {
                first_env_one("NOVA_REDUCED_MOTION")
                    .map(|v| v.parse().unwrap_or(false))
                    .unwrap_or(false)
            } else {
                stored.reduced_motion.unwrap_or(false)
            },
            followup_suggestions: if use_env {
                // `0`/`false` opt out; absent means on. (bool::from_str rejects
                // "0", so the match table keeps `NOVA_SUGGESTIONS=0` working.)
                match first_env_one("NOVA_SUGGESTIONS") {
                    Some(v) => {
                        matches!(v.to_ascii_lowercase().as_str(), "1" | "true" | "yes" | "on")
                    }
                    None => true,
                }
            } else {
                stored.suggestions.unwrap_or(true)
            },
            compact: if use_env {
                matches!(first_env_one("NOVA_COMPACT"), Some(v) if matches!(v.to_ascii_lowercase().as_str(), "1" | "true" | "yes" | "on"))
            } else {
                stored.compact.unwrap_or(false)
            },
            model_favorites: (if use_env {
                first_env_one("NOVA_MODEL_FAVORITES").map(|raw| parse_disabled_tools(&raw))
            } else {
                None
            })
            .or_else(|| stored.model_favorites.clone())
            .unwrap_or_default(),
            learning_daily: if use_env {
                match first_env_one("NOVA_LEARN_DAILY") {
                    Some(v) => parse_bool(&v),
                    None => stored.learning_daily.unwrap_or(false),
                }
            } else {
                stored.learning_daily.unwrap_or(false)
            },
            learning_topic: (if use_env {
                first_env_one("NOVA_LEARN_TOPIC")
            } else {
                None
            })
            .or_else(|| stored.learning_topic.clone())
            .map(|topic| topic.trim().to_string())
            .filter(|topic| !topic.is_empty()),
            // Auto-update behavior: "notify" = check and notify, "true" = check and prompt, "false" = disabled
            autoupdate: if use_env {
                first_env_one("NOVA_AUTOUPDATE").unwrap_or_else(|| "notify".to_string())
            } else {
                stored
                    .autoupdate
                    .as_ref()
                    .cloned()
                    .unwrap_or_else(|| "notify".to_string())
            },
            offline: if use_env {
                parse_bool(&first_env_one("NOVA_OFFLINE").unwrap_or_default())
            } else {
                stored.offline.unwrap_or(false)
            },
            pii_redaction: env_one("NOVA_PII_REDACTION")
                .map(|v| parse_bool(&v))
                .or(stored.pii_redaction)
                .unwrap_or(true),
            pii_terms: env_one("NOVA_PII_TERMS")
                .or_else(|| stored.pii_terms.clone())
                .unwrap_or_default()
                .split(',')
                .map(str::trim)
                .filter(|t| !t.is_empty())
                .map(str::to_string)
                .collect(),
            commands_dir: first_env_one("NOVA_COMMANDS_DIR")
                .map(PathBuf::from)
                .or(Some(workspace.clone().join(".opencode").join("commands"))),

            hacker,
            herdr,
            voice,
            web,
        }
    }

    /// Directory of user-defined slash-command markdown files.
    pub fn commands_dir(&self) -> Option<&Path> {
        self.commands_dir.as_deref()
    }

    /// Writes the setup to disk. No-op when persistence is disabled (tests).
    pub fn save(&self) {
        let Some(path) = &self.store_path else {
            return;
        };
        self.save_to(path);
    }

    /// Atomic write (tmp + rename) with owner-only permissions on the key.
    pub fn save_to(&self, path: &Path) {
        let text = stored_text(self);
        if let Some(parent) = path.parent() {
            let _ = fs::create_dir_all(parent);
        }
        let tmp = path.with_extension("toml.tmp");
        if fs::write(&tmp, text).is_ok() {
            #[cfg(unix)]
            {
                use std::os::unix::fs::PermissionsExt;
                let _ = fs::set_permissions(&tmp, fs::Permissions::from_mode(0o600));
            }
            let _ = fs::rename(&tmp, path);
        }
    }

    /// Built-in presets plus a `custom` entry when the active URL is not one of them.
    pub fn presets(&self) -> Vec<ProviderPreset> {
        let mut list: Vec<ProviderPreset> = PRESETS.to_vec();
        if self.preset == "custom" {
            list.insert(
                0,
                ProviderPreset {
                    id: "custom",
                    label: "Custom endpoint",
                    base_url: "",
                    default_model: "",
                    key_env: Some("NOVA_API_KEY"),
                    offline: false,
                },
            );
        }
        list
    }

    pub fn current_preset(&self) -> Option<ProviderPreset> {
        self.presets().into_iter().find(|p| p.id == self.preset)
    }

    pub fn provider_label(&self) -> String {
        match self.current_preset() {
            Some(p) => p.label.to_string(),
            None => host_of(&self.base_url),
        }
    }

    /// Stores an API key for one provider (preset id). An empty key removes it.
    /// The active preset's key is mirrored in `api_key` so the running client
    /// keeps working; other providers keep theirs for later switches.
    pub fn set_provider_key(&mut self, provider: &str, key: &str) {
        let id = provider.trim().to_ascii_lowercase();
        if id.is_empty() {
            return;
        }
        let key = key.trim();
        if key.is_empty() {
            self.provider_keys.remove(&id);
        } else {
            self.provider_keys.insert(id.clone(), key.to_string());
        }
        if id == self.preset {
            self.api_key = (!key.is_empty()).then(|| key.to_string());
        }
    }

    /// The saved key for one provider, if any.
    pub fn provider_key(&self, provider: &str) -> Option<String> {
        self.provider_keys
            .get(&provider.trim().to_ascii_lowercase())
            .cloned()
    }

    /// Is this model id favorited? Case-insensitive: model ids come from many
    /// endpoints with inconsistent casing, and a favorite should survive that.
    pub fn is_model_favorite(&self, model: &str) -> bool {
        let needle = model.trim().to_ascii_lowercase();
        !needle.is_empty()
            && self
                .model_favorites
                .iter()
                .any(|f| f.trim().to_ascii_lowercase() == needle)
    }

    /// Adds or removes a favorite. Returns `true` when the model is now
    /// favorited. The list is de-duplicated case-insensitively and persisted
    /// immediately, like every other setup change.
    pub fn toggle_model_favorite(&mut self, model: &str) -> bool {
        let needle = model.trim().to_ascii_lowercase();
        if needle.is_empty() {
            return false;
        }
        if self.is_model_favorite(&needle) {
            self.model_favorites
                .retain(|f| f.trim().to_ascii_lowercase() != needle);
            self.save();
            false
        } else {
            if let Some(existing) = self
                .model_favorites
                .iter_mut()
                .find(|f| f.trim().to_ascii_lowercase() == needle)
            {
                *existing = model.trim().to_string();
            } else {
                self.model_favorites.push(model.trim().to_string());
            }
            self.save();
            true
        }
    }

    /// Removes a single model from the favorites list. Returns true when a
    /// favorite was removed. Case-insensitive; persisted immediately.
    pub fn remove_model_favorite(&mut self, model: &str) -> bool {
        let needle = model.trim().to_ascii_lowercase();
        if needle.is_empty() {
            return false;
        }
        let before = self.model_favorites.len();
        self.model_favorites
            .retain(|f| f.trim().to_ascii_lowercase() != needle);
        if self.model_favorites.len() != before {
            self.save();
            true
        } else {
            false
        }
    }

    /// Switches endpoint, key source and default model in one move.
    pub fn apply_preset(&mut self, id: &str) -> bool {
        let Some(preset) = find_preset(id) else {
            return false;
        };
        self.provider = kind_for_preset(preset.id);
        self.preset = preset.id.to_string();
        if !preset.base_url.is_empty() {
            self.base_url = preset.base_url.trim_end_matches('/').to_string();
        }
        if !preset.default_model.is_empty() {
            self.default_model = preset.default_model.to_string();
            self.model = preset.default_model.to_string();
        }
        // Key precedence: this provider's env var, the generic env var, the key
        // saved for this provider, then the legacy active key.
        self.api_key = preset
            .key_env
            .and_then(first_env_one)
            .or_else(|| first_env_one("NOVA_API_KEY"))
            .or_else(|| self.provider_key(preset.id));
        // The Claude plan takes no key, not even a general one.
        let plan = preset.id == crate::agent::claude_plan::PRESET_ID;
        if plan {
            self.api_key = None;
        }
        if let Some(key) = &self.api_key {
            self.provider_keys
                .insert(preset.id.to_string(), key.clone());
        }
        self.notice = if self.api_key.is_none() && !preset.offline && !plan {
            Some(format!("{}: no API key set", preset.label))
        } else {
            None
        };
        // Provider switches are part of the setup: persist them immediately.
        self.save();
        true
    }

    /// The settings the subagent runs with. Never saved, and only that
    /// provider's own key: no other provider's key is ever sent to it.
    /// `None` when switched off, not an HTTP provider, or without a key.
    pub fn for_subagent(&self) -> Option<Config> {
        let preset = find_preset(&self.subagent_provider)?;
        if kind_for_preset(preset.id) != ProviderKind::OpenAi || (self.offline && !preset.offline) {
            return None;
        }
        let api_key = preset
            .key_env
            .and_then(first_env_one)
            .or_else(|| self.provider_key(preset.id));
        if api_key.is_none() && !preset.offline {
            return None;
        }
        let mut cfg = self.clone();
        cfg.store_path = None;
        cfg.provider = ProviderKind::OpenAi;
        cfg.preset = preset.id.to_string();
        cfg.base_url = preset.base_url.trim_end_matches('/').to_string();
        cfg.api_key = api_key;
        cfg.model = if self.subagent_model.is_empty() {
            preset.default_model.to_string()
        } else {
            self.subagent_model.clone()
        };
        cfg.default_model = cfg.model.clone();
        Some(cfg)
    }

    /// Reasoning effort is only sent to models that are known to accept it.
    pub fn supports_reasoning_effort(&self) -> bool {
        let m = self.model.to_ascii_lowercase();
        m.starts_with("o1")
            || m.starts_with("o3")
            || m.starts_with("o4")
            || m.starts_with("gpt-5")
            || m.contains("reasoner")
    }

    pub fn endpoint(&self) -> String {
        if self.base_url.ends_with("/chat/completions") {
            self.base_url.clone()
        } else {
            format!("{}/chat/completions", self.base_url)
        }
    }
}

fn is_keyless(url: &str) -> bool {
    url.starts_with("http://localhost") || url.starts_with("http://127.0.0.1")
}

/// Authority of a base URL (`api.openai.com`, `localhost:11434`).
pub fn host_of(url: &str) -> String {
    let authority = url
        .split_once("://")
        .map(|(_, rest)| rest)
        .unwrap_or(url)
        .split('/')
        .next()
        .unwrap_or_default();
    if authority.is_empty() {
        "localhost".to_string()
    } else {
        authority.to_string()
    }
}

fn first_env(keys: &[&str]) -> Option<String> {
    keys.iter().find_map(|k| first_env_one(k))
}

fn first_env_one(key: &str) -> Option<String> {
    env::var(key)
        .ok()
        .map(|v| v.trim().to_string())
        .filter(|v| !v.is_empty())
}

fn num_env(key: &str, default: usize) -> usize {
    env::var(key)
        .ok()
        .and_then(|v| v.trim().parse().ok())
        .unwrap_or(default)
}

fn num_env_u64(key: &str, default: u64) -> u64 {
    env::var(key)
        .ok()
        .and_then(|v| v.trim().parse().ok())
        .unwrap_or(default)
}
#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn web_bind_parsing_accepts_host_port_and_bare_port() {
        // Loopback by default when nothing is configured at all.
        assert_eq!(parse_web_bind("", 8787), ("127.0.0.1".to_string(), 8787));
        // `host:port` carries both.
        assert_eq!(
            parse_web_bind("0.0.0.0:9000", 8787),
            ("0.0.0.0".to_string(), 9000)
        );
        // A bare number is a port, not a host: "8787" means "bind loopback."
        assert_eq!(
            parse_web_bind("8787", 8787),
            ("127.0.0.1".to_string(), 8787)
        );
        // `:port` is the explicit-host-omitted form.
        assert_eq!(
            parse_web_bind(":9100", 8787),
            ("127.0.0.1".to_string(), 9100)
        );
        // A host alone keeps the supplied default port.
        assert_eq!(
            parse_web_bind("127.0.0.1", 8787),
            ("127.0.0.1".to_string(), 8787)
        );
        // Garbage degrades to loopback rather than breaking startup.
        assert_eq!(
            parse_web_bind("not:a:port", 8787),
            ("not:a".to_string(), 8787)
        );
    }

    #[test]
    fn web_config_defaults_local_first() {
        let cfg = Config::from_env();
        assert_eq!(cfg.web.bind, "127.0.0.1");
        assert_eq!(cfg.web.port, 8787);
        assert!(!cfg.web.allow_lan);
        assert!(cfg.web.token.is_none());
        assert_eq!(cfg.web.socket_addr(), "127.0.0.1:8787");
        assert_eq!(cfg.web.url(), "http://localhost:8787");
    }

    #[test]
    fn web_config_refuses_lan_bind_without_opt_in() {
        let lan = WebConfig {
            bind: "0.0.0.0".into(),
            allow_lan: false,
            ..WebConfig::default()
        };
        assert!(!lan.is_loopback(), "0.0.0.0 must not count as loopback");
        assert_eq!(lan.resolved_bind(), "127.0.0.1", "LAN bind must collapse");
        assert!(
            lan.bind_notes_refusal(),
            "the refusal must be observable, not just logged"
        );

        let opted_in = WebConfig {
            bind: "0.0.0.0".into(),
            allow_lan: true,
            ..WebConfig::default()
        };
        assert_eq!(opted_in.resolved_bind(), "0.0.0.0");
    }

    #[test]
    fn web_section_roundtrips_and_env_overrides() {
        let path = std::env::temp_dir().join(format!("nova-web-{}.toml", std::process::id()));
        fs::write(
            &path,
            "[web]\nbind = \"127.0.0.1:9911\"\ntoken = \"secret\"\nallow_lan = true\n",
        )
        .expect("write config");
        let cfg = Config::load_from(&path);
        assert_eq!(cfg.web.bind, "127.0.0.1");
        assert_eq!(cfg.web.port, 9911);
        assert_eq!(cfg.web.token.as_deref(), Some("secret"));
        assert!(cfg.web.allow_lan);

        // An explicit `port` key overrides the address part of `bind`.
        fs::write(&path, "[web]\nbind = \"127.0.0.1:9911\"\nport = 9912\n").expect("write config");
        let cfg = Config::load_from(&path);
        assert_eq!(cfg.web.port, 9912);

        // Environment overrides the file.
        std::env::set_var("NOVA_CONFIG", &path);
        std::env::set_var("NOVA_WEB_PORT", "9913");
        std::env::set_var("NOVA_WEB_TOKEN", "env-secret");
        assert_eq!(Config::load().web.port, 9913);
        assert_eq!(Config::load().web.token.as_deref(), Some("env-secret"));
        std::env::remove_var("NOVA_WEB_PORT");
        std::env::remove_var("NOVA_WEB_TOKEN");
        std::env::remove_var("NOVA_CONFIG");

        // No `[web]` section at all -> local-first defaults.
        let plain = std::env::temp_dir().join(format!("nova-web-none-{}.toml", std::process::id()));
        fs::write(&plain, "model = \"gpt-4o-mini\"\n").expect("write config");
        let plain_cfg = Config::load_from(&plain);
        assert_eq!(plain_cfg.web.bind, "127.0.0.1");
        assert_eq!(plain_cfg.web.port, 8787);
        assert!(!plain_cfg.web.allow_lan);
        let _ = fs::remove_file(&path);
        let _ = fs::remove_file(&plain);
    }

    #[test]
    fn presets_are_unique() {
        let mut ids: Vec<&str> = PRESETS.iter().map(|p| p.id).collect();
        ids.sort();
        let count = ids.len();
        ids.dedup();
        assert_eq!(ids.len(), count, "duplicate preset ids");
    }

    #[test]
    fn hacker_store_roundtrips_and_env_overrides() {
        let path = std::env::temp_dir().join(format!("nova-hacker-{}.toml", std::process::id()));
        fs::write(
            &path,
            "model = \"gpt-4o-mini\"\n[hacker]\nenabled = true\nscope = \"127.0.0.1/32\"\nstore = false\naudit = false\n",
        )
        .expect("write config");
        let cfg = Config::load_from(&path);
        assert!(cfg.hacker.enabled);
        assert_eq!(cfg.hacker.scope, vec!["127.0.0.1/32"]);
        assert!(!cfg.hacker.store, "the file value must be honoured");
        assert!(!cfg.hacker.audit);

        // Environment overrides the file.
        std::env::set_var("NOVA_CONFIG", &path);
        std::env::set_var("NOVA_HACKER_STORE", "1");
        assert!(
            Config::from_env().hacker.store,
            "NOVA_HACKER_STORE must win over the file"
        );
        std::env::remove_var("NOVA_HACKER_STORE");
        std::env::remove_var("NOVA_CONFIG");

        // No `[hacker]` section at all -> the store defaults on.
        let plain =
            std::env::temp_dir().join(format!("nova-hacker-none-{}.toml", std::process::id()));
        fs::write(&plain, "model = \"gpt-4o-mini\"\n").expect("write config");
        assert!(Config::load_from(&plain).hacker.store);
        let _ = fs::remove_file(&path);
        let _ = fs::remove_file(&plain);
    }

    #[test]
    fn learning_section_roundtrips_defaults_off_and_env_overrides() {
        let path = std::env::temp_dir().join(format!("nova-learn-{}.toml", std::process::id()));
        let mut cfg = Config::from_env();
        cfg.learning_daily = true;
        cfg.learning_topic = Some("agent evaluation".into());
        cfg.save_to(&path);

        let loaded = Config::load_from(&path);
        assert!(loaded.learning_daily);
        assert_eq!(loaded.learning_topic.as_deref(), Some("agent evaluation"));

        // No `[learn]` section -> daily learning stays off.
        let plain =
            std::env::temp_dir().join(format!("nova-learn-none-{}.toml", std::process::id()));
        fs::write(&plain, "model = \"gpt-4o-mini\"\n").expect("write config");
        let plain_cfg = Config::load_from(&plain);
        assert!(!plain_cfg.learning_daily);
        assert!(plain_cfg.learning_topic.is_none());

        // Environment overrides the file.
        std::env::set_var("NOVA_CONFIG", &path);
        std::env::set_var("NOVA_LEARN_DAILY", "off");
        assert!(!Config::load().learning_daily);
        std::env::remove_var("NOVA_LEARN_DAILY");
        std::env::remove_var("NOVA_CONFIG");

        let _ = fs::remove_file(&path);
        let _ = fs::remove_file(&plain);
    }

    #[test]
    fn roster_is_well_formed() {
        for p in PRESETS {
            assert!(!p.label.is_empty(), "{} has no label", p.id);
            if p.id != "scripted" && p.id != crate::agent::claude_plan::PRESET_ID {
                assert!(p.base_url.starts_with("http"), "{} has no endpoint", p.id);
            }
        }
        let mut keys: Vec<_> = PRESETS.iter().filter_map(|p| p.key_env).collect();
        keys.sort();
        keys.dedup();
        // Two presets may deliberately share one credential: the free and paid
        // tiers of the same gateway (openrouter / openrouter-free) are one
        // account and one key. What must not happen is the same *label* twice,
        // or a preset whose key_env silently points at another provider.
        let mut labels: Vec<_> = PRESETS.iter().map(|p| p.label).collect();
        labels.sort();
        let label_count = labels.len();
        labels.dedup();
        assert_eq!(labels.len(), label_count, "duplicate preset labels");
    }

    #[test]
    fn setup_roundtrips_through_disk() {
        let mut cfg = Config::from_env();
        assert!(cfg.apply_preset("deepseek"));
        cfg.api_key = Some("sk-test-123".into());
        cfg.reasoning = Reasoning::High;

        let path = std::env::temp_dir().join(format!("nova-config-{}.toml", std::process::id()));
        cfg.save_to(&path);

        let loaded = Config::load_from(&path);
        assert_eq!(loaded.preset, "deepseek");
        assert_eq!(loaded.base_url, "https://api.deepseek.com/v1");
        assert_eq!(loaded.model, "deepseek-chat");
        assert_eq!(loaded.api_key.as_deref(), Some("sk-test-123"));
        assert_eq!(loaded.reasoning, Reasoning::High);
        assert_eq!(loaded.provider_label(), "DeepSeek");
        let _ = fs::remove_file(&path);
    }

    #[test]
    fn multiple_provider_keys_roundtrip_and_migrate() {
        let mut cfg = Config::from_env();
        cfg.apply_preset("deepseek");
        cfg.set_provider_key("deepseek", "sk-deepseek");
        cfg.set_provider_key("openai", "sk-openai");
        cfg.set_provider_key("zhipu", "sk-zhipu");
        assert_eq!(cfg.api_key.as_deref(), Some("sk-deepseek"));

        let path = std::env::temp_dir().join(format!("nova-keys-{}.toml", std::process::id()));
        cfg.save_to(&path);
        let loaded = Config::load_from(&path);
        assert_eq!(
            loaded.provider_key("deepseek").as_deref(),
            Some("sk-deepseek")
        );
        assert_eq!(loaded.provider_key("openai").as_deref(), Some("sk-openai"));
        assert_eq!(loaded.provider_key("zhipu").as_deref(), Some("sk-zhipu"));

        // Switching providers restores that provider's saved key, unless an
        // environment variable overrides it (env wins by design).
        if first_env_one("NOVA_API_KEY").is_none() && first_env_one("ZHIPUAI_API_KEY").is_none() {
            let mut switched = loaded.clone();
            assert!(switched.apply_preset("zhipu"));
            assert_eq!(switched.api_key.as_deref(), Some("sk-zhipu"));
            assert_eq!(switched.base_url, "https://open.bigmodel.cn/api/paas/v4");
        }

        // A legacy file with a single top-level key migrates into the active
        // provider's per-provider entry.
        fs::write(
            &path,
            "provider = \"deepseek\"\napi_key = \"sk-legacy\"\nmodel = \"deepseek-chat\"\n",
        )
        .unwrap();
        let migrated = Config::load_from(&path);
        assert_eq!(migrated.api_key.as_deref(), Some("sk-legacy"));
        assert_eq!(
            migrated.provider_key("deepseek").as_deref(),
            Some("sk-legacy")
        );
        let _ = fs::remove_file(&path);
    }

    #[test]
    fn model_favorites_roundtrip_through_model_section() {
        let mut cfg = Config::from_env();
        cfg.model_favorites = vec![
            "recursive/flint-v1.0:free".into(),
            "z-ai/glm-5.3-flash".into(),
        ];
        let path = std::env::temp_dir().join(format!("nova-favs-{}.toml", std::process::id()));
        cfg.save_to(&path);

        let text = fs::read_to_string(&path).unwrap();
        assert!(
            text.contains("[model]"),
            "favorites are saved under [model]"
        );
        let loaded = Config::load_from(&path);
        assert_eq!(loaded.model_favorites, cfg.model_favorites);
        assert!(loaded.is_model_favorite("recursive/flint-v1.0:free"));
        let _ = fs::remove_file(&path);
    }

    #[test]
    fn theme_roundtrips_and_unknown_labels_fall_back() {
        let mut cfg = Config::from_env();
        cfg.theme = "karen".into();
        let path = std::env::temp_dir().join(format!("nova-theme-{}.toml", std::process::id()));
        cfg.save_to(&path);
        let loaded = Config::load_from(&path);
        assert_eq!(loaded.theme, "karen");
        let _ = fs::remove_file(&path);

        // A retired theme's label degrades to the default skin instead of
        // poisoning the config, so an old `theme = "mono"` keeps working.
        fs::write(&path, "theme = \"mono\"\n").expect("write config");
        let loaded = Config::load_from(&path);
        assert_eq!(
            loaded.theme, "jarvis",
            "retired theme label must fall back to the default skin"
        );
        let _ = fs::remove_file(&path);

        // An unknown or hand-mangled theme label degrades to the default skin
        // instead of poisoning the config.
        fs::write(
            &path,
            "provider = \"openai\"\nbase_url = \"https://api.openai.com/v1\"\nmodel = \"gpt-4o-mini\"\nreasoning = \"low\"\ntheme = \"seventies-neon\"\n",
        )
        .expect("write config");
        let loaded = Config::load_from(&path);
        assert_eq!(
            loaded.theme, "jarvis",
            "unknown label must fall back to the default skin"
        );
        let _ = fs::remove_file(&path);
    }

    #[test]
    fn disabled_tools_roundtrip_env_precedence_and_unknown_names() {
        let path = std::env::temp_dir().join(format!("nova-tools-{}.toml", std::process::id()));
        // Trimmed + lowercased on parse; unknown names are tolerated.
        fs::write(
            &path,
            "provider = \"openai\"\nbase_url = \"https://api.openai.com/v1\"\nmodel = \"gpt-4o-mini\"\ndisabled_tools = \" Read_File , web_search ,bogus_tool\"\n",
        )
        .expect("write config");
        let cfg = Config::load_from(&path);
        assert_eq!(
            cfg.disabled_tools,
            vec!["read_file", "web_search", "bogus_tool"]
        );

        // Absent key = empty list.
        let plain = std::env::temp_dir().join(format!("nova-plain-{}.toml", std::process::id()));
        fs::write(&plain, "model = \"gpt-4o-mini\"\n").expect("write config");
        assert!(Config::load_from(&plain).disabled_tools.is_empty());

        // Environment overrides the file.
        std::env::set_var("NOVA_CONFIG", &path);
        std::env::set_var("NOVA_DISABLED_TOOLS", "run_command, , SSH_RUN,run_command");
        let env_cfg = Config::load();
        assert_eq!(env_cfg.disabled_tools, vec!["run_command", "ssh_run"]);
        std::env::remove_var("NOVA_DISABLED_TOOLS");
        std::env::remove_var("NOVA_CONFIG");

        // A saved config writes the list back out.
        let mut saved = Config::from_env();
        saved.disabled_tools = vec!["edit_file".into()];
        saved.store_path = Some(path.clone());
        saved.save_to(&path);
        assert_eq!(
            Config::load_from(&path).disabled_tools,
            vec!["edit_file"],
            "comma list must survive a save/load round trip"
        );

        let _ = fs::remove_file(&path);
        let _ = fs::remove_file(&plain);
    }

    #[test]
    fn apply_preset_switches_endpoint_and_model() {
        let mut cfg = Config::from_env();
        assert!(cfg.apply_preset("ollama"));
        assert_eq!(cfg.base_url, "http://localhost:11434/v1");
        assert_eq!(cfg.model, "llama3.2");
        assert!(cfg.api_key.is_none(), "ollama is keyless");

        assert!(cfg.apply_preset("groq"));
        assert_eq!(cfg.provider_label(), "Groq");
        assert_eq!(
            cfg.endpoint(),
            "https://api.groq.com/openai/v1/chat/completions"
        );

        // Newer roster entries resolve the same way.
        assert!(cfg.apply_preset("deepseek"));
        assert_eq!(
            cfg.endpoint(),
            "https://api.deepseek.com/v1/chat/completions"
        );
        assert_eq!(cfg.model, "deepseek-chat");
        assert_eq!(cfg.provider_label(), "DeepSeek");

        assert!(cfg.apply_preset("vllm"));
        assert_eq!(cfg.base_url, "http://localhost:8000/v1");
        assert_eq!(cfg.provider_label(), "vLLM");

        assert!(cfg.apply_preset("scripted"));
        assert_eq!(cfg.provider, ProviderKind::Scripted);
        assert_eq!(cfg.model, "scripted-model");
        assert!(!cfg.apply_preset("nope"), "unknown ids must be rejected");
    }

    /// The custom prompt file defaults to the config dir, is overridable by the
    /// environment, and round-trips through the persisted setup.
    /// Uses the owner's NVIDIA key, so it runs only when asked for.
    #[tokio::test]
    #[ignore = "needs the owner's NVIDIA NIM key and network"]
    async fn the_real_subagent_answers_and_calls_tools() {
        use crate::agent::provider::{AgentProvider, ChatMessage};
        let cfg = Config::load().for_subagent().expect("no NVIDIA key");
        let provider = crate::agent::openai::OpenAiProvider::new(&cfg).unwrap();
        let tools = crate::agent::openai::tool_schemas()
            .into_iter()
            .filter(|t| t.function.name == "list_files")
            .collect();
        let ask = ChatMessage::user("List the files in the current folder with the tool.");
        let mut stream = provider.stream_chat(vec![ask], Some(tools)).await.unwrap();
        let mut seen = String::new();
        while let Some(event) = futures_util::StreamExt::next(&mut stream).await {
            seen.push_str(&format!("{:?};", event.unwrap()));
        }
        println!("model={} {seen}", cfg.model);
        assert!(seen.contains("list_files"));
    }

    #[test]
    fn the_subagent_gets_only_its_own_providers_key() {
        let mut cfg = Config::from_env();
        cfg.api_key = Some("main-key".into());
        cfg.offline = false;
        cfg.subagent_provider = "nvidia".into();
        cfg.subagent_model = String::new();
        cfg.provider_keys.clear();
        if std::env::var_os("NVIDIA_API_KEY").is_none() {
            assert!(cfg.for_subagent().is_none(), "no key of its own: off");
            cfg.provider_keys.insert("nvidia".into(), "nim-key".into());
            let sub = cfg.for_subagent().unwrap();
            assert_eq!(sub.api_key.as_deref(), Some("nim-key"));
            assert!(sub.base_url.contains("nvidia") && sub.store_path.is_none());
        }
        cfg.subagent_provider = "off".into();
        assert!(cfg.for_subagent().is_none());
    }

    #[test]
    fn prompt_file_default_env_precedence_and_persistence() {
        let cfg = Config::from_env();
        assert_eq!(
            cfg.prompt_file,
            Some(crate::config::default_prompt_path()),
            "the default lives next to config.toml"
        );

        let path = std::env::temp_dir().join(format!("nova-prompt-{}.toml", std::process::id()));
        std::fs::write(&path, "prompt_file = \"/tmp/custom-prompt.md\"\n").unwrap();
        assert_eq!(
            Config::load_from(&path).prompt_file,
            Some(std::path::PathBuf::from("/tmp/custom-prompt.md"))
        );

        // The environment wins over the persisted value, like every other field.
        std::env::set_var("NOVA_PROMPT_FILE", "/tmp/env-prompt.md");
        assert_eq!(
            Config::from_env().prompt_file,
            Some(std::path::PathBuf::from("/tmp/env-prompt.md"))
        );
        std::env::remove_var("NOVA_PROMPT_FILE");

        // Saving keeps it, and the path survives a reload.
        let mut saved = Config::from_env();
        saved.prompt_file = Some(std::path::PathBuf::from("/tmp/saved-prompt.md"));
        saved.store_path = Some(path.clone());
        saved.save();
        assert_eq!(
            Config::load_from(&path).prompt_file,
            Some(std::path::PathBuf::from("/tmp/saved-prompt.md"))
        );
        let _ = std::fs::remove_file(&path);
    }

    #[test]
    fn opencode_preset_shape_is_stable() {
        let p = find_preset("opencode").expect("opencode preset must exist");
        assert_eq!(p.label, "OpenCode");
        assert_eq!(p.base_url, "https://opencode.ai/inference/openai/v1");
        assert_eq!(p.key_env, Some("OPENCODE_API_KEY"));
        assert!(!p.offline, "the OpenCode endpoint needs a key");
        // The base URL must stay a plain OpenAI-compatible `/v1` root: the
        // client appends `/chat/completions` and appends nothing for `/models`.
        assert!(
            !p.base_url.ends_with('/'),
            "trailing slash breaks endpoint()"
        );
        assert!(
            !p.base_url.ends_with("/chat/completions"),
            "the preset must be the root, not a full endpoint"
        );
        // The free tier is unreachable for non-OpenCode clients (HTTP 429
        // FreeUsageLimitError), so the default must not be a `-free` id.
        assert!(
            !p.default_model.ends_with("-free"),
            "default model must not be a free-tier id: {}",
            p.default_model
        );
        assert_ne!(p.default_model, "big-pickle");
        assert_ne!(p.default_model, "pulse-alpha-free");
        assert_ne!(p.default_model, "crouton-alpha-free");
    }

    #[test]
    fn openrouter_free_preset_shape_is_stable() {
        let p = find_preset("openrouter-free").expect("openrouter-free preset must exist");
        assert_eq!(p.label, "OpenRouter Free");
        assert_eq!(p.base_url, "https://openrouter.ai/api/v1");
        assert_eq!(p.key_env, Some("OPENROUTER_API_KEY"));
        assert!(!p.offline);
        // The whole point of this preset is a zero-cost model, so the default
        // must stay on OpenRouter's `:free` namespace. If it ever drifts to a
        // paid id this preset is a lie.
        assert!(
            p.default_model.ends_with(":free"),
            "default model must stay on the :free tier: {}",
            p.default_model
        );
        assert!(
            !p.base_url.ends_with('/'),
            "trailing slash breaks endpoint()"
        );
        // It shares a URL with the plain `openrouter` preset; both must resolve
        // to the same wire endpoint, so no per-provider branch is needed.
        assert_eq!(p.base_url, find_preset("openrouter").unwrap().base_url);
    }

    #[test]
    fn model_context_limit_returns_known_windows() {
        // OpenAI
        assert_eq!(model_context_limit("gpt-5.4"), 1_050_000);
        assert_eq!(model_context_limit("gpt-5.5"), 1_050_000);
        assert_eq!(model_context_limit("gpt-5.6"), 1_050_000);
        assert_eq!(model_context_limit("gpt-6"), 1_050_000);
        assert_eq!(model_context_limit("gpt-5"), 400_000);
        assert_eq!(model_context_limit("gpt-5.1"), 400_000);
        assert_eq!(model_context_limit("gpt-5.2"), 400_000);
        assert_eq!(model_context_limit("gpt-5.3"), 400_000);
        assert_eq!(model_context_limit("gpt-4.1"), 1_047_576);
        assert_eq!(model_context_limit("gpt-4o"), 128_000);
        assert_eq!(model_context_limit("gpt-4o-mini"), 128_000);
        assert_eq!(model_context_limit("gpt-4"), 128_000);
        assert_eq!(model_context_limit("o1-preview"), 200_000);
        assert_eq!(model_context_limit("o3-mini"), 200_000);
        assert_eq!(model_context_limit("gpt-3.5-turbo"), 16_384);

        // Anthropic
        assert_eq!(model_context_limit("claude-5"), 1_000_000);
        assert_eq!(model_context_limit("claude-4-opus"), 1_000_000);
        assert_eq!(model_context_limit("claude-4-sonnet"), 1_000_000);
        assert_eq!(model_context_limit("claude-4-haiku"), 1_000_000);
        assert_eq!(model_context_limit("claude-fable-5"), 1_000_000);
        assert_eq!(model_context_limit("claude-mythos-5"), 1_000_000);
        assert_eq!(model_context_limit("claude-3.5-sonnet"), 200_000);
        assert_eq!(model_context_limit("claude-3.7-sonnet"), 200_000);
        assert_eq!(model_context_limit("claude-3-haiku"), 200_000);

        // Google
        assert_eq!(model_context_limit("gemini-4-argon"), 1_048_576);
        assert_eq!(model_context_limit("gemini-3-pro"), 1_048_576);
        assert_eq!(model_context_limit("gemini-2.5-pro"), 1_000_000);
        assert_eq!(model_context_limit("gemini-2.0-flash"), 2_000_000);
        assert_eq!(model_context_limit("gemini-1.5-pro"), 2_000_000);

        // xAI
        assert_eq!(model_context_limit("grok-4.7"), 1_000_000);
        assert_eq!(model_context_limit("grok-4.6"), 1_000_000);
        assert_eq!(model_context_limit("grok-4.5"), 1_000_000);
        assert_eq!(model_context_limit("grok-4.3"), 1_000_000);
        assert_eq!(model_context_limit("grok-4.2"), 1_000_000);
        assert_eq!(model_context_limit("grok-4"), 500_000);
        assert_eq!(model_context_limit("grok-3"), 128_000);

        // NVIDIA Nemotron
        assert_eq!(
            model_context_limit("nvidia/nemotron-3-ultra-550b-a55b"),
            1_000_000
        );
        assert_eq!(model_context_limit("nemotron-3-ultra"), 1_000_000);

        // DeepSeek
        assert_eq!(model_context_limit("deepseek-v4-pro"), 1_000_000);
        assert_eq!(model_context_limit("deepseek-r1"), 128_000);
        assert_eq!(model_context_limit("deepseek-v3"), 128_000);

        // Llama
        assert_eq!(model_context_limit("llama-4-scout"), 10_000_000);
        assert_eq!(model_context_limit("llama-4-maverick"), 1_048_576);
        assert_eq!(model_context_limit("llama-3.3-70b"), 128_000);
        assert_eq!(model_context_limit("llama-3.2-3b"), 128_000);
        assert_eq!(model_context_limit("llama-3.1-8b"), 128_000);
        assert_eq!(model_context_limit("llama-3-8b"), 8_192);
        // glm-5.x: the Zhipu catch-all (the old fallback made this read 999%).
        assert_eq!(model_context_limit("z-ai/glm-5.3-flash"), 128_000);

        // Mistral
        assert_eq!(model_context_limit("mistral-large-4"), 1_000_000);
        assert_eq!(model_context_limit("mistral-large"), 256_000);
        assert_eq!(model_context_limit("mistral-medium"), 256_000);
        assert_eq!(model_context_limit("mistral-small"), 256_000);

        // Qwen
        assert_eq!(model_context_limit("qwen3.8-max"), 1_000_000);
        assert_eq!(model_context_limit("qwen3.7-max"), 1_000_000);
        assert_eq!(model_context_limit("qwen3-max"), 262_144);
        assert_eq!(model_context_limit("qwen3-coder"), 262_144);
        assert_eq!(model_context_limit("qwen3.6"), 262_144);
        assert_eq!(model_context_limit("qwen3.5"), 262_144);
        assert_eq!(model_context_limit("qwen3"), 262_144);
        assert_eq!(model_context_limit("qwen-2.5-72b"), 128_000);

        // Test models
        assert_eq!(model_context_limit("scripted-model"), 200_000);

        // Generic pattern matching
        assert_eq!(model_context_limit("my-model-32k"), 32_768);
        assert_eq!(model_context_limit("my-model-128k"), 128_000);
        assert_eq!(model_context_limit("my-model-200k"), 200_000);
        assert_eq!(model_context_limit("my-model-256k"), 262_144);
        assert_eq!(model_context_limit("my-model-1m"), 1_000_000);
        assert_eq!(model_context_limit("my-model-2m"), 2_000_000);
        assert_eq!(model_context_limit("my-model-10m"), 10_000_000);

        // Unknown model gets the 128k modern floor (was 8k, which made the
        // header gauge read 999% on any unknown model after one long turn).
        assert_eq!(model_context_limit("unknown-model-xyz"), 131_072);
    }

    #[test]
    fn voice_section_round_trips_and_offline_disables_it() {
        let path = std::env::temp_dir().join(format!("nova-voice-{}.toml", std::process::id()));
        fs::write(
            &path,
            "[voice]\nenabled = true\nstt_model = \"stt-x\"\ntts_model = \"tts-x\"\n\
             tts_voice = \"nova\"\nspeak_replies = false\n",
        )
        .expect("write config");
        let cfg = Config::load_from(&path);
        assert!(cfg.voice.enabled);
        assert_eq!(cfg.voice.stt_model, "stt-x");
        assert_eq!(cfg.voice.tts_model, "tts-x");
        assert_eq!(cfg.voice.tts_voice, "nova");
        assert!(!cfg.voice.speak_replies);

        // Offline mode forces voice off, whatever the file says.
        fs::write(&path, "offline = true\n[voice]\nenabled = true\n").expect("write config");
        assert!(!Config::load_from(&path).voice.enabled);

        // `[voice]` local STT and auto-send knobs load and survive a save.
        fs::write(
            &path,
            "[voice]\nenabled = true\nstt = \"local\"\nstt_model_file = \"/tmp/m.bin\"\n\
             auto_send = false\nauto_send_silence_ms = 2500\nauto_send_min_hold_ms = 900\n\
             auto_send_floor = 0.25\n",
        )
        .expect("write config");
        let cfg = Config::load_from(&path);
        assert_eq!(cfg.voice.stt, SttBackend::Local);
        assert_eq!(cfg.voice.stt_model_file.as_deref(), Some("/tmp/m.bin"));
        assert!(!cfg.voice.auto_send);
        assert_eq!(cfg.voice.auto_send_silence_ms, 2500);
        assert_eq!(cfg.voice.auto_send_min_hold_ms, 900);
        assert_eq!(cfg.voice.auto_send_floor, 0.25);

        // Save writes the section back out and it loads the same.
        fs::write(&path, "").expect("write config");
        let mut cfg = Config::load_from(&path);
        cfg.voice.tts_voice = "onyx".into();
        cfg.voice.piper_voice = Some("/tmp/en_GB-vctk-medium.onnx".into());
        cfg.voice.piper_speaker = Some("p226".into());
        cfg.voice.stt_language = Some("tl".into());
        cfg.voice.tts_chain = Some("edge,mms,piper".into());
        cfg.save_to(&path);
        let reloaded = Config::load_from(&path);
        assert_eq!(reloaded.voice.tts_voice, "onyx");
        // The chosen local voice survives a save (a lost key silently
        // reverted the voice before, like `stt` did).
        assert_eq!(
            reloaded.voice.piper_voice.as_deref(),
            Some("/tmp/en_GB-vctk-medium.onnx")
        );
        assert_eq!(reloaded.voice.piper_speaker.as_deref(), Some("p226"));
        assert_eq!(reloaded.voice.stt_language.as_deref(), Some("tl"));
        assert_eq!(reloaded.voice.tts_chain.as_deref(), Some("edge,mms,piper"));
        let _ = fs::remove_file(&path);
    }

    #[test]
    fn pii_privacy_section_defaults_on_and_persists() {
        let path = std::env::temp_dir().join(format!("nova-pii-{}.toml", std::process::id()));
        fs::write(&path, "").unwrap();
        let mut cfg = Config::load_from(&path);
        assert!(cfg.pii_redaction, "PII masking defaults on");
        assert!(cfg.pii_terms.is_empty());
        cfg.pii_redaction = false;
        cfg.pii_terms = vec!["ACME Sample Corp".into(), "Juan Dela Cruz".into()];
        cfg.store_path = Some(path.clone());
        cfg.save();
        let loaded = Config::load_from(&path);
        let _ = fs::remove_file(&path);
        assert!(!loaded.pii_redaction);
        assert_eq!(loaded.pii_terms, vec!["ACME Sample Corp", "Juan Dela Cruz"]);
    }

    #[test]
    fn offline_flag_env_and_persistence() {
        // File only -> offline off by default.
        let path = std::env::temp_dir().join(format!("nova-offline-{}.toml", std::process::id()));
        fs::write(&path, "model = \"gpt-4o-mini\"\n").expect("write config");
        let cfg = Config::load_from(&path);
        assert!(!cfg.offline, "offline defaults off");
        let _ = fs::remove_file(&path);

        // File value round-trips.
        let mut cfg = Config::from_env();
        cfg.offline = true;
        let path = std::env::temp_dir().join(format!("nova-offline-{}.toml", std::process::id()));
        cfg.store_path = Some(path.clone());
        cfg.save_to(&path);
        let loaded = Config::load_from(&path);
        assert!(loaded.offline, "offline persists through save/load");
        let _ = fs::remove_file(&path);

        // Environment overrides file: load() reads NOVA_CONFIG.
        std::env::set_var("NOVA_CONFIG", &path);
        std::env::set_var("NOVA_OFFLINE", "1");
        let env_cfg = Config::load();
        assert!(env_cfg.offline, "NOVA_OFFLINE=1 wins through load()");
        std::env::remove_var("NOVA_OFFLINE");
        std::env::remove_var("NOVA_CONFIG");
        let _ = fs::remove_file(&path);
    }
}
