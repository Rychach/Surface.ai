//! Turn timing, so Marie's speed can be seen and kept.
//!
//! Two halves:
//!
//! - [`TurnTimer`]: the server's own part of a turn (`POST /vapi/llm`). Marks
//!   are milliseconds since the request arrived; [`TurnTimer::log`] writes one
//!   `marie_turn_timing` line per turn.
//! - [`call_latency_summary`]: the whole pipeline as Vapi measured it
//!   (transcriber, endpointing, model, voice, total per turn), read from the
//!   end-of-call report's `artifact.performanceMetrics` and logged once per
//!   call as `vapi_call_latency`.
//!
//! Neither ever holds what the rider said, who they are or where they are:
//! only stage names, tool names (reduced to `[a-z0-9_]`) and numbers.

// `TurnTimer` is called from `marie_llm::respond`, which lands in a separate
// change; remove this once it does.

use serde_json::Value;
use std::time::{Duration, Instant};

/// Points in a turn, each recorded once (the first time it happens).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Stage {
    /// The Claude request body (system prompt, rider notes, history) is ready.
    PromptBuilt,
    /// The first streamed event from the model (text, thinking or a tool call).
    FirstToken,
    /// The first words sent back to Vapi (Marie's answer or a "let me check" cue).
    FirstText,
}

impl Stage {
    const COUNT: usize = 3;

    fn index(self) -> usize {
        match self {
            Stage::PromptBuilt => 0,
            Stage::FirstToken => 1,
            Stage::FirstText => 2,
        }
    }
}

/// Whether the prompt cache was used on the turn's first model request.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Cache {
    /// No model request was made (stop, song, failure before the first round).
    NotAsked,
    /// The cached prompt was read.
    Hit,
    /// Nothing was read from the cache but the prompt was written to it.
    Written,
    /// Neither read nor written.
    Miss,
}

impl Cache {
    pub fn label(self) -> &'static str {
        match self {
            Cache::NotAsked => "none",
            Cache::Hit => "hit",
            Cache::Written => "write",
            Cache::Miss => "miss",
        }
    }
}

/// Most tools a turn's log line lists by name; the rest are counted.
const MAX_LISTED_TOOLS: usize = 8;
/// Longest tool name kept in a log line.
const MAX_TOOL_NAME: usize = 40;

/// Times one model-proxy turn. Cheap: a few integers and the tool list.
#[derive(Debug)]
pub struct TurnTimer {
    started: Instant,
    stages: [Option<u64>; Stage::COUNT],
    tools: Vec<(String, u64)>,
    cache: Cache,
}

impl TurnTimer {
    /// Starts the clock when the request is received.
    #[cfg(test)]
    pub fn start() -> Self {
        Self::starting_at(Instant::now())
    }

    /// Starts from an `Instant` already taken, so this timer and existing
    /// `started.elapsed()` figures share one origin.
    pub fn starting_at(started: Instant) -> Self {
        Self { started, stages: [None; Stage::COUNT], tools: Vec::new(), cache: Cache::NotAsked }
    }

    /// Milliseconds since the request was received.
    pub fn elapsed_ms(&self) -> u64 {
        self.started.elapsed().as_millis() as u64
    }

    /// Records `stage` now, unless it was already recorded.
    pub fn mark(&mut self, stage: Stage) {
        let slot = &mut self.stages[stage.index()];
        if slot.is_none() {
            *slot = Some(self.started.elapsed().as_millis() as u64);
        }
    }

    /// When `stage` happened, in milliseconds after the request arrived.
    pub fn at(&self, stage: Stage) -> Option<u64> {
        self.stages[stage.index()]
    }

    /// Records one tool run. The name comes from the model, so only
    /// `[a-z0-9_]` is kept (tool names are all of that form).
    pub fn tool(&mut self, name: &str, took: Duration) {
        self.tools.push((safe_name(name), took.as_millis() as u64));
    }

    /// Records the first model request's prompt-cache usage; later rounds are ignored.
    pub fn cache(&mut self, read_tokens: u64, write_tokens: u64) {
        if self.cache != Cache::NotAsked {
            return;
        }
        self.cache = match (read_tokens, write_tokens) {
            (0, 0) => Cache::Miss,
            (0, _) => Cache::Written,
            _ => Cache::Hit,
        };
    }

    #[cfg(test)]
    pub fn cache_state(&self) -> Cache {
        self.cache
    }

    /// Total milliseconds spent in tools.
    pub fn tool_ms(&self) -> u64 {
        self.tools.iter().map(|(_, ms)| ms).sum()
    }

    /// The tools as `name:ms,name:ms`, at most [`MAX_LISTED_TOOLS`] of them
    /// (then `+N`). Empty when no tool ran.
    pub fn tools_text(&self) -> String {
        let mut parts: Vec<String> =
            self.tools.iter().take(MAX_LISTED_TOOLS).map(|(name, ms)| format!("{name}:{ms}")).collect();
        if self.tools.len() > MAX_LISTED_TOOLS {
            parts.push(format!("+{}", self.tools.len() - MAX_LISTED_TOOLS));
        }
        parts.join(",")
    }

    /// Writes the turn's one `marie_turn_timing` line. `outcome` is a fixed
    /// word chosen by the caller: `ok`, `cancelled`, `failed`, `stop`, `song`.
    pub fn log(&self, outcome: &'static str) {
        tracing::info!(
            outcome,
            prompt_ms = self.at(Stage::PromptBuilt),
            first_token_ms = self.at(Stage::FirstToken),
            first_text_ms = self.at(Stage::FirstText),
            tool_ms = self.tool_ms(),
            tools = %self.tools_text(),
            cache = self.cache.label(),
            total_ms = self.elapsed_ms(),
            "marie_turn_timing"
        );
    }
}

fn safe_name(name: &str) -> String {
    let cleaned: String = name
        .chars()
        .filter(|c| c.is_ascii_alphanumeric() || *c == '_')
        .take(MAX_TOOL_NAME)
        .collect::<String>()
        .to_ascii_lowercase();
    if cleaned.is_empty() { "unknown".to_owned() } else { cleaned }
}

/// Vapi's own per-call latency figures, reduced to a few numbers.
#[derive(Debug, PartialEq)]
pub struct CallLatency {
    /// Turns Vapi measured.
    pub turns: usize,
    /// Average of each stage over the turns where it was measured (non-zero), in ms.
    pub transcriber_avg_ms: Option<u64>,
    pub endpointing_avg_ms: Option<u64>,
    pub model_avg_ms: Option<u64>,
    pub voice_avg_ms: Option<u64>,
    /// Whole-turn latency: median and worst, in ms.
    pub turn_median_ms: Option<u64>,
    pub turn_max_ms: Option<u64>,
    /// Turns whose model latency Vapi left at 0 (Vapi doesn't measure turns that called a tool).
    pub model_unmeasured: usize,
}

const TURN_FIELDS: [&str; 5] = ["transcriberLatency", "endpointingLatency", "modelLatency", "voiceLatency", "turnLatency"];

/// Reads `artifact.performanceMetrics` from an end-of-call report message.
/// Uses the per-turn list when present (so turns Vapi didn't measure don't
/// pull the averages down), else Vapi's own `*Average` fields. `None` when
/// the report carries no metrics.
pub fn call_latency_summary(message: &Value) -> Option<CallLatency> {
    let metrics = ["/artifact/performanceMetrics", "/call/artifact/performanceMetrics"]
        .iter()
        .find_map(|path| message.pointer(path).filter(|value| value.is_object()))?;
    let turns = metrics.get("turnLatencies").and_then(Value::as_array).cloned().unwrap_or_default();
    if turns.is_empty() {
        let average = |field: &str| {
            metrics.get(format!("{field}Average").as_str()).and_then(Value::as_f64).filter(|ms| ms.is_finite() && *ms > 0.0).map(|ms| ms.round() as u64)
        };
        let summary = CallLatency {
            turns: 0,
            transcriber_avg_ms: average("transcriberLatency"),
            endpointing_avg_ms: average("endpointingLatency"),
            model_avg_ms: average("modelLatency"),
            voice_avg_ms: average("voiceLatency"),
            turn_median_ms: average("turnLatency"),
            turn_max_ms: None,
            model_unmeasured: 0,
        };
        return (summary.turn_median_ms.is_some() || summary.model_avg_ms.is_some()).then_some(summary);
    }
    // Per field, the measured (positive, finite) values.
    let column = |field: &str| -> Vec<f64> {
        turns.iter().filter_map(|turn| turn.get(field).and_then(Value::as_f64)).filter(|ms| ms.is_finite() && *ms > 0.0).collect()
    };
    let mean = |values: &[f64]| (!values.is_empty()).then(|| (values.iter().sum::<f64>() / values.len() as f64).round() as u64);
    let [transcriber, endpointing, model, voice, total] = TURN_FIELDS.map(column);
    let mut sorted = total.clone();
    sorted.sort_by(|a, b| a.total_cmp(b));
    let turn_median_ms = (!sorted.is_empty()).then(|| sorted[sorted.len() / 2].round() as u64);
    let turn_max_ms = sorted.last().map(|ms| ms.round() as u64);
    Some(CallLatency {
        turns: turns.len(),
        transcriber_avg_ms: mean(&transcriber),
        endpointing_avg_ms: mean(&endpointing),
        model_avg_ms: mean(&model),
        voice_avg_ms: mean(&voice),
        turn_median_ms,
        turn_max_ms,
        model_unmeasured: turns.len() - model.len(),
    })
}

/// Logs Vapi's latency figures for a finished call as one `vapi_call_latency`
/// line. Only numbers and Vapi's fixed `endedReason` code are logged.
pub fn log_call_latency(message: &Value) {
    let ended = message.get("endedReason").and_then(Value::as_str).map(safe_reason).unwrap_or_default();
    match call_latency_summary(message) {
        Some(latency) => tracing::info!(
            turns = latency.turns,
            transcriber_avg_ms = latency.transcriber_avg_ms,
            endpointing_avg_ms = latency.endpointing_avg_ms,
            model_avg_ms = latency.model_avg_ms,
            model_unmeasured = latency.model_unmeasured,
            voice_avg_ms = latency.voice_avg_ms,
            turn_median_ms = latency.turn_median_ms,
            turn_max_ms = latency.turn_max_ms,
            ended = %ended,
            "vapi_call_latency"
        ),
        None => tracing::info!(ended = %ended, "vapi_call_latency_missing"),
    }
}

/// `endedReason` is a Vapi code such as `customer-ended-call`; anything not
/// of that shape is logged as `other`.
fn safe_reason(reason: &str) -> String {
    let is_code = !reason.is_empty()
        && reason.len() <= 80
        && reason.bytes().all(|byte| byte.is_ascii_lowercase() || byte.is_ascii_digit() || matches!(byte, b'-' | b'_' | b'.'));
    if is_code { reason.to_owned() } else { "other".to_owned() }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn each_stage_keeps_its_first_time() {
        let started = Instant::now() - Duration::from_millis(50);
        let mut timer = TurnTimer::starting_at(started);
        assert_eq!(timer.at(Stage::FirstText), None);
        timer.mark(Stage::FirstText);
        let first = timer.at(Stage::FirstText).unwrap();
        assert!(first >= 50, "{first}");
        std::thread::sleep(Duration::from_millis(5));
        timer.mark(Stage::FirstText);
        assert_eq!(timer.at(Stage::FirstText), Some(first), "a later mark doesn't move the first one");
        assert!(timer.elapsed_ms() >= first);
    }

    #[test]
    fn tools_are_listed_by_safe_name_and_summed() {
        let mut timer = TurnTimer::start();
        timer.tool("web_search", Duration::from_millis(820));
        timer.tool("get_garage", Duration::from_millis(12));
        timer.tool("Rider said: meet me at 123 Main St!", Duration::from_millis(1));
        timer.tool("", Duration::ZERO);
        assert_eq!(timer.tool_ms(), 833);
        assert_eq!(timer.tools_text(), "web_search:820,get_garage:12,ridersaidmeetmeat123mainst:1,unknown:0");
        let mut many = TurnTimer::start();
        for _ in 0..10 {
            many.tool("get_garage", Duration::from_millis(1));
        }
        assert!(many.tools_text().ends_with(",+2"), "{}", many.tools_text());
    }

    #[test]
    fn cache_state_comes_from_the_first_request_only() {
        let mut timer = TurnTimer::start();
        assert_eq!(timer.cache_state().label(), "none");
        timer.cache(5000, 0);
        timer.cache(0, 0);
        assert_eq!(timer.cache_state(), Cache::Hit);
        let mut written = TurnTimer::start();
        written.cache(0, 4800);
        assert_eq!(written.cache_state().label(), "write");
        let mut missed = TurnTimer::start();
        missed.cache(0, 0);
        assert_eq!(missed.cache_state().label(), "miss");
    }

    #[test]
    fn vapi_turn_latencies_are_summarised_without_unmeasured_turns() {
        let report = json!({
            "type": "end-of-call-report",
            "endedReason": "customer-ended-call",
            "artifact": {"performanceMetrics": {
                "turnLatencies": [
                    {"transcriberLatency": 200, "endpointingLatency": 600, "modelLatency": 500, "voiceLatency": 300, "turnLatency": 1500},
                    {"transcriberLatency": 220, "endpointingLatency": 900, "modelLatency": 0, "voiceLatency": 280, "turnLatency": 2600},
                    {"transcriberLatency": 180, "endpointingLatency": 300, "modelLatency": 700, "voiceLatency": 320.4, "turnLatency": 1200}
                ],
                "modelLatencyAverage": 400
            }}
        });
        let summary = call_latency_summary(&report).unwrap();
        assert_eq!(summary.turns, 3);
        assert_eq!(summary.transcriber_avg_ms, Some(200));
        assert_eq!(summary.endpointing_avg_ms, Some(600));
        assert_eq!(summary.model_avg_ms, Some(600), "the tool turn's 0 is left out");
        assert_eq!(summary.model_unmeasured, 1);
        assert_eq!(summary.voice_avg_ms, Some(300));
        assert_eq!(summary.turn_median_ms, Some(1500));
        assert_eq!(summary.turn_max_ms, Some(2600));
    }

    #[test]
    fn vapi_averages_are_used_when_there_is_no_turn_list() {
        let report = json!({"call": {"artifact": {"performanceMetrics": {"turnLatencyAverage": 1292.4, "modelLatencyAverage": 610, "voiceLatencyAverage": 0}}}});
        let summary = call_latency_summary(&report).unwrap();
        assert_eq!(summary.turn_median_ms, Some(1292));
        assert_eq!(summary.model_avg_ms, Some(610));
        assert_eq!(summary.voice_avg_ms, None);
        assert_eq!(call_latency_summary(&json!({"artifact": {"transcript": "hello"}})), None);
        assert_eq!(call_latency_summary(&json!({"artifact": {"performanceMetrics": {}}})), None);
    }

    #[test]
    fn ended_reason_keeps_only_a_code() {
        assert_eq!(safe_reason("customer-ended-call"), "customer-ended-call");
        assert_eq!(safe_reason("pipeline-error-openai-llm-failed"), "pipeline-error-openai-llm-failed");
        assert_eq!(safe_reason("error from rider@example.com"), "other");
        assert_eq!(safe_reason(""), "other");
    }
}
