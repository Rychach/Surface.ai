//! "Hey Marie" hands-free mode.
//!
//! When a rider turns hands-free on, the assistant stays asleep and silent
//! until it hears the wake phrase ("Hey Marie"), then stays awake for a
//! short conversation window and drops back to sleep when things go quiet.
//!
//! Two pieces, both pure logic so they are easy to test:
//!
//! - [`WakeGate`] decides whether the assistant is awake. It watches the
//!   live transcript of what the rider says (Gemini's input transcription)
//!   for the wake phrase, and times out after [`IDLE_TIMEOUT`] of silence.
//! - [`AudioGate`] limits what is forwarded to Gemini while asleep: only
//!   stretches that contain speech, plus a short lead-in so the first word of
//!   "Hey Marie" is not clipped. Silence and steady quiet are not sent.
//!
//! Privacy note: while asleep, speech near the microphone is still sent to
//! Gemini so the wake phrase can be recognised. An on-device wake word
//! engine would avoid that; this is the cross-platform first version.

use std::collections::VecDeque;
use std::time::{Duration, Instant};

/// How long the assistant stays awake after the last activity.
pub const IDLE_TIMEOUT: Duration = Duration::from_secs(15);

const GREETINGS: [&str; 6] = ["hey", "hay", "hi", "okay", "ok", "yo"];
const NAMES: [&str; 6] = ["marie", "mary", "maria", "mari", "maree", "marie's"];

/// True when `text` contains the wake phrase, e.g. "Hey, Marie!".
pub fn contains_wake_phrase(text: &str) -> bool {
    let normalized: String = text
        .to_lowercase()
        .chars()
        .map(|c| if c.is_alphanumeric() { c } else { ' ' })
        .collect();
    let words: Vec<&str> = normalized.split_whitespace().collect();
    if words.contains(&"heymarie") {
        return true;
    }
    words
        .windows(2)
        .any(|pair| GREETINGS.contains(&pair[0]) && NAMES.contains(&pair[1]))
}

/// Whether the assistant is allowed to answer right now.
#[derive(Debug)]
pub struct WakeGate {
    enabled: bool,
    awake_until: Option<Instant>,
    recent_text: String,
    announced: Option<bool>,
}

impl WakeGate {
    pub fn new(enabled: bool) -> Self {
        Self { enabled, awake_until: None, recent_text: String::new(), announced: None }
    }

    pub fn enabled(&self) -> bool {
        self.enabled
    }

    pub fn set_enabled(&mut self, enabled: bool) {
        self.enabled = enabled;
        self.awake_until = None;
        self.recent_text.clear();
        self.announced = None;
    }

    /// Without hands-free the assistant is always awake.
    pub fn is_awake(&self, now: Instant) -> bool {
        !self.enabled || self.awake_until.is_some_and(|until| now < until)
    }

    /// Feed a fragment of what the rider said. Returns true when this
    /// fragment woke the assistant up.
    pub fn hear(&mut self, fragment: &str, now: Instant) -> bool {
        if !self.enabled {
            return false;
        }
        if self.is_awake(now) {
            // Still talking to the assistant: keep the conversation open.
            self.awake_until = Some(now + IDLE_TIMEOUT);
            return false;
        }
        self.recent_text.push(' ');
        self.recent_text.push_str(fragment);
        // Keep only the tail; a wake phrase is a handful of words.
        if self.recent_text.len() > 160 {
            let cut = self.recent_text.len() - 160;
            let boundary = (cut..self.recent_text.len()).find(|i| self.recent_text.is_char_boundary(*i)).unwrap_or(cut);
            self.recent_text.drain(..boundary);
        }
        if contains_wake_phrase(&self.recent_text) {
            self.recent_text.clear();
            self.awake_until = Some(now + IDLE_TIMEOUT);
            return true;
        }
        false
    }

    /// The rider addressed the assistant directly (typed or tapped a phrase).
    pub fn wake(&mut self, now: Instant) {
        if self.enabled {
            self.recent_text.clear();
            self.awake_until = Some(now + IDLE_TIMEOUT);
        }
    }

    /// The assistant spoke or acted: extend the conversation window.
    pub fn note_activity(&mut self, now: Instant) {
        if self.enabled && self.is_awake(now) {
            self.awake_until = Some(now + IDLE_TIMEOUT);
        }
    }

    /// Returns `Some(awake)` once per change, so each transition can be
    /// announced to the phone exactly once (including timing out).
    pub fn take_change(&mut self, now: Instant) -> Option<bool> {
        let awake = self.is_awake(now);
        if self.announced != Some(awake) {
            self.announced = Some(awake);
            return Some(awake);
        }
        None
    }
}

/// Decides which microphone chunks are worth sending to Gemini while asleep.
#[derive(Debug, Default)]
pub struct AudioGate {
    preroll: VecDeque<Vec<u8>>,
    preroll_bytes: usize,
    hangover_left: usize,
}

/// 16 kHz mono PCM16 is 32,000 bytes per second.
const PREROLL_BYTES: usize = 16_000; // 0.5 s lead-in
const HANGOVER_BYTES: usize = 48_000; // 1.5 s tail so Gemini sees the end of speech
const DEFAULT_SPEECH_RMS: f64 = 700.0;

/// Loudness (PCM16 RMS) a chunk needs to count as speech while asleep.
/// Raise `HUD_WAKE_SPEECH_RMS` on a noisy bike so wind doesn't keep the gate open.
fn speech_rms() -> f64 {
    static THRESHOLD: std::sync::OnceLock<f64> = std::sync::OnceLock::new();
    *THRESHOLD.get_or_init(|| {
        std::env::var("HUD_WAKE_SPEECH_RMS")
            .ok()
            .and_then(|value| value.parse::<f64>().ok())
            .filter(|value| *value > 0.0)
            .unwrap_or(DEFAULT_SPEECH_RMS)
    })
}

impl AudioGate {
    pub fn reset(&mut self) {
        self.preroll.clear();
        self.preroll_bytes = 0;
        self.hangover_left = 0;
    }

    /// Returns the chunks (possibly none) that should be forwarded now.
    pub fn process(&mut self, chunk: &[u8]) -> Vec<Vec<u8>> {
        if rms(chunk) >= speech_rms() {
            let mut out: Vec<Vec<u8>> = self.preroll.drain(..).collect();
            self.preroll_bytes = 0;
            out.push(chunk.to_vec());
            self.hangover_left = HANGOVER_BYTES;
            return out;
        }
        if self.hangover_left > 0 {
            self.hangover_left = self.hangover_left.saturating_sub(chunk.len());
            return vec![chunk.to_vec()];
        }
        self.preroll_bytes += chunk.len();
        self.preroll.push_back(chunk.to_vec());
        while self.preroll_bytes > PREROLL_BYTES {
            match self.preroll.pop_front() {
                Some(old) => self.preroll_bytes -= old.len(),
                None => break,
            }
        }
        Vec::new()
    }
}

fn rms(chunk: &[u8]) -> f64 {
    let samples = chunk.len() / 2;
    if samples == 0 {
        return 0.0;
    }
    let sum: f64 = chunk
        .chunks_exact(2)
        .map(|pair| {
            let value = i16::from_le_bytes([pair[0], pair[1]]) as f64;
            value * value
        })
        .sum();
    (sum / samples as f64).sqrt()
}

/// Everything the bridge shares between its uplink and downlink tasks.
#[derive(Debug)]
pub struct HandsFree {
    pub gate: WakeGate,
    pub audio: AudioGate,
}

impl HandsFree {
    pub fn new(enabled: bool) -> Self {
        Self { gate: WakeGate::new(enabled), audio: AudioGate::default() }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn loud(len: usize) -> Vec<u8> {
        (0..len / 2).flat_map(|i| (if i % 2 == 0 { 8000i16 } else { -8000 }).to_le_bytes()).collect()
    }

    fn quiet(len: usize) -> Vec<u8> {
        vec![0; len]
    }

    #[test]
    fn recognises_the_wake_phrase_in_common_spellings() {
        for text in ["Hey Marie", "hey, marie!", "Okay Marie open my garage", "hi marie", "heymarie", "Hey Marie.", "hey mary", "Hey Maria, where am I"] {
            assert!(contains_wake_phrase(text), "should wake on {text:?}");
        }
    }

    #[test]
    fn ignores_ordinary_talk_mentioning_the_name() {
        for text in ["the road surface is wet", "hey service station ahead", "marie", "hey there", "mary had a little lamb", "I met Marie at the cafe", "hey surface"] {
            assert!(!contains_wake_phrase(text), "should not wake on {text:?}");
        }
    }

    #[test]
    fn hands_free_off_means_always_awake() {
        let gate = WakeGate::new(false);
        assert!(gate.is_awake(Instant::now()));
    }

    #[test]
    fn hands_free_on_starts_asleep_and_wakes_on_the_phrase() {
        let mut gate = WakeGate::new(true);
        let now = Instant::now();
        assert!(!gate.is_awake(now));
        assert!(!gate.hear("what bikes are in my garage", now));
        assert!(!gate.is_awake(now));
        assert!(gate.hear("hey marie", now));
        assert!(gate.is_awake(now));
    }

    #[test]
    fn the_phrase_can_arrive_split_across_fragments() {
        let mut gate = WakeGate::new(true);
        let now = Instant::now();
        assert!(!gate.hear("hey", now));
        assert!(gate.hear("marie", now));
    }

    #[test]
    fn stays_awake_while_active_then_times_out() {
        let mut gate = WakeGate::new(true);
        let start = Instant::now();
        gate.hear("hey marie", start);
        let later = start + Duration::from_secs(10);
        assert!(gate.is_awake(later));
        gate.note_activity(later);
        assert!(gate.is_awake(later + Duration::from_secs(10)), "activity extends the window");
        assert!(!gate.is_awake(later + IDLE_TIMEOUT + Duration::from_secs(1)), "times out after quiet");
    }

    #[test]
    fn speech_while_awake_keeps_the_conversation_open() {
        let mut gate = WakeGate::new(true);
        let start = Instant::now();
        gate.hear("hey marie", start);
        let mid = start + Duration::from_secs(12);
        gate.hear("and what about my speed", mid);
        assert!(gate.is_awake(mid + Duration::from_secs(10)));
    }

    #[test]
    fn each_transition_is_announced_exactly_once() {
        let mut gate = WakeGate::new(true);
        let start = Instant::now();
        assert_eq!(gate.take_change(start), Some(false), "initial state is reported");
        assert_eq!(gate.take_change(start), None);
        gate.hear("hey marie", start);
        assert_eq!(gate.take_change(start), Some(true));
        assert_eq!(gate.take_change(start), None);
        assert_eq!(gate.take_change(start + IDLE_TIMEOUT + Duration::from_secs(1)), Some(false));
    }

    #[test]
    fn addressing_the_assistant_directly_wakes_it_without_the_phrase() {
        let mut gate = WakeGate::new(true);
        let now = Instant::now();
        assert!(!gate.is_awake(now));
        gate.wake(now);
        assert!(gate.is_awake(now));
    }

    #[test]
    fn turning_hands_free_off_wakes_everything_up() {
        let mut gate = WakeGate::new(true);
        let now = Instant::now();
        assert!(!gate.is_awake(now));
        gate.set_enabled(false);
        assert!(gate.is_awake(now));
    }

    #[test]
    fn silence_is_not_forwarded_while_asleep() {
        let mut audio = AudioGate::default();
        for _ in 0..40 {
            assert!(audio.process(&quiet(3200)).is_empty());
        }
    }

    #[test]
    fn speech_is_forwarded_with_a_lead_in_so_the_first_word_is_not_clipped() {
        let mut audio = AudioGate::default();
        for _ in 0..20 {
            audio.process(&quiet(3200));
        }
        let out = audio.process(&loud(3200));
        assert!(out.len() > 1, "the buffered lead-in is sent before the first loud chunk");
        assert_eq!(out.last().unwrap(), &loud(3200));
        let lead_in: usize = out[..out.len() - 1].iter().map(Vec::len).sum();
        assert!(lead_in <= PREROLL_BYTES + 3200, "lead-in is bounded");
    }

    #[test]
    fn a_short_tail_is_forwarded_after_speech_then_the_gate_closes() {
        let mut audio = AudioGate::default();
        audio.process(&loud(3200));
        let mut forwarded = 0;
        for _ in 0..40 {
            forwarded += audio.process(&quiet(3200)).len();
        }
        assert!(forwarded >= 10, "the tail lets Gemini see the end of the sentence");
        assert!(forwarded < 40, "and then the gate closes again");
        assert!(audio.process(&quiet(3200)).is_empty());
    }
}
