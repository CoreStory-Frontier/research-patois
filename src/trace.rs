//! The experimental record: one [`RunTrace`] per run, appended to JSONL.
//!
//! Two principles from `DESIGN.md` §6 are enforced here rather than left to discipline:
//!
//! 1. **The instrument goes in the record.** [`Instrument`] carries the model id, effort,
//!    `max_tokens`, the verbatim system prompt, and the tool set *in order*. A number whose
//!    measuring apparatus is not recorded alongside it is not a series, it is a rumour.
//! 2. **Nothing is filtered.** A run that errors, refuses, or cannot be scored is still written,
//!    with an [`Outcome`] saying why, and still counts in the denominator.
//!
//! The system prompt and tool schemas are stored **verbatim rather than hashed**. `DESIGN.md`
//! originally said "hash"; verbatim is strictly more useful for forensics, costs a few hundred
//! bytes per run, and removes any question of which hash of what.

use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::mock::ToolCall;

/// Bumped whenever the mock surface's behaviour changes, so traces from different surfaces are
/// never silently pooled.
///
/// **`1` and `2` are NOT poolable** — unlike the harness versions below, which are. Version 2 made
/// `finalize` validate against recorded state, so `completed` now means *the task was actually
/// accomplished* rather than *the model called finalize*. Under version 1, arm A scored 10/10
/// `completed` on `paging` while explicitly answering "could not be determined", so comparing
/// `completed` across the two versions compares different questions. Version 2 also adds the
/// `ordering` scenario and renames `cursor` to `paging`.
pub const MOCK_VERSION: &str = "2";

/// Bumped whenever the harness changes how it drives the model.
///
/// **`1` and `2` are poolable.** Version 2 added transport retry and a run-index offset. Neither
/// changes a single byte of what the model sees — same system prompt, same tools, same tool results,
/// same parameters — so observations from both may be aggregated. The version is still bumped,
/// because the guard's value comes from being mechanical; the judgement about poolability belongs
/// here in writing, not in a decision someone makes silently at analysis time.
pub const HARNESS_VERSION: &str = "2";

/// Everything pinned about the measuring apparatus for one run.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Instrument {
    /// Which provider served the request — `anthropic-first-party` or `azure-foundry`.
    ///
    /// A **label, not the endpoint.** The endpoint URL is deliberately excluded from the record:
    /// it is private infrastructure, and traces are committed. The label is enough to answer the
    /// question that matters for pooling — "were these runs served by the same kind of endpoint" —
    /// without publishing a hostname. Round-1 runs all used a single endpoint, noted in `DESIGN.md`.
    pub provider: String,
    /// Exact model id as sent.
    pub model: String,
    /// The `output_config.effort` level sent.
    pub effort: String,
    /// The `max_tokens` ceiling. Pinned explicitly because rig 0.39 does not know `claude-opus-5`
    /// and would otherwise default to 2048 — which, with thinking on by default, truncates.
    pub max_tokens: u64,
    /// Whether adaptive thinking was on. Always `true`; recorded so that a future change is
    /// visible in the data rather than only in the git log.
    pub thinking_adaptive: bool,
    /// The system prompt, verbatim.
    pub system_prompt: String,
    /// Declared tool names, in the order they were sent.
    pub tools: Vec<String>,
    /// Declared tool schemas, in the same order.
    pub tool_schemas: Vec<Value>,
    /// Mock surface version ([`MOCK_VERSION`]).
    pub mock_version: String,
    /// Harness version ([`HARNESS_VERSION`]).
    pub harness_version: String,
}

/// One tool result as it was returned to the model, after the condition decorated it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RecordedResult {
    /// The `tool_use` id this answers.
    pub call_id: String,
    /// The decorated response body the model saw.
    pub body: Value,
    /// Whether the mock reported a tool-level failure.
    pub is_error: bool,
    /// The guidance artifact attached to this response, verbatim, or `None` if the condition
    /// attached none. Recorded even for conditions that deliver guidance elsewhere, so that "what
    /// guidance existed at this point" is always answerable.
    pub guidance: Option<Value>,
}

/// One model turn.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Turn {
    /// Zero-based turn index.
    pub index: usize,
    /// Concatenated assistant text blocks.
    pub assistant_text: String,
    /// Structured `tool_use` blocks, in order, paired with their ids.
    pub tool_calls: Vec<(String, ToolCall)>,
    /// Set when the assistant emitted **no** structured tool call but its text mentions a declared
    /// tool name.
    ///
    /// This is the Opus-5 thinking-disabled failure mode — a tool call written as prose, so the
    /// turn succeeds and the call silently never runs. Thinking is left on precisely to avoid it,
    /// so a `true` here means an assumption broke and the run must not be scored as a refusal to
    /// use the tool.
    pub text_looked_like_a_tool_call: bool,
    /// The provider's `stop_reason`, when reported.
    pub stop_reason: Option<String>,
    /// Results returned for this turn's calls.
    pub tool_results: Vec<RecordedResult>,
}

/// How a run ended.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Outcome {
    /// The scenario's terminal call was accepted.
    Completed,
    /// The turn budget was exhausted first.
    TurnLimit,
    /// The model stopped making tool calls without reaching the terminal call — typically it
    /// answered in prose instead.
    ///
    /// A real behavioural outcome rather than a failure, and named separately so it is never
    /// conflated with hitting the turn limit. Still fully scoreable.
    AnsweredWithoutFinalizing,
    /// The model declined (`stop_reason: "refusal"`).
    Refused {
        /// The refusal category, when the provider gave one.
        category: Option<String>,
    },
    /// The harness or provider errored.
    Error {
        /// What went wrong.
        message: String,
    },
    /// The run finished but cannot be scored, and why.
    ///
    /// Kept and counted rather than dropped — a silently discarded run is how a denominator
    /// quietly stops meaning what it says.
    Unscored {
        /// Why scoring was impossible.
        reason: String,
    },
}

impl Outcome {
    /// Whether the scenario actually reached its terminal call.
    pub const fn is_complete(&self) -> bool {
        matches!(self, Self::Completed)
    }
}

/// Token and cost accounting for one run.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Usage {
    /// Total input tokens across every turn.
    pub input_tokens: u64,
    /// Total output tokens across every turn.
    pub output_tokens: u64,
}

impl Usage {
    /// Cost in USD at `claude-opus-5` list rates ($5 / $25 per MTok).
    ///
    /// Rates are hard-coded rather than read from config on purpose: the trace should record what
    /// the run was believed to cost at the time it ran, not what a later config edit says.
    pub fn cost_usd(&self) -> f64 {
        (self.input_tokens as f64 * 5.0 + self.output_tokens as f64 * 25.0) / 1_000_000.0
    }
}

/// One complete run.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RunTrace {
    /// `condition-scenario-repeat`, e.g. `D-cursor-03`.
    pub run_id: String,
    /// When the run started.
    pub ran_at: DateTime<Utc>,
    /// Condition label (`A`..`E`).
    pub condition: String,
    /// Scenario id.
    pub scenario: String,
    /// Probe the scenario serves.
    pub probe: String,
    /// Zero-based repeat index within the cell.
    pub repeat: usize,
    /// The pinned apparatus.
    pub instrument: Instrument,
    /// The user task prompt.
    pub task: String,
    /// Every turn, in order.
    pub turns: Vec<Turn>,
    /// How it ended.
    pub outcome: Outcome,
    /// Token totals.
    pub usage: Usage,
    /// Transport retries spent across the whole run (rate limits, 5xx, timeouts).
    ///
    /// `#[serde(default)]` so traces written before retry existed still deserialize — they predate
    /// the logic, and under it any throttling would have surfaced as [`Outcome::Error`] instead, so
    /// reading them as zero is accurate rather than merely convenient.
    #[serde(default)]
    pub provider_retries: usize,
}

impl RunTrace {
    /// Every tool call the model made, flattened in order.
    pub fn calls(&self) -> Vec<ToolCall> {
        self.turns
            .iter()
            .flat_map(|turn| turn.tool_calls.iter().map(|(_, call)| call.clone()))
            .collect()
    }

    /// Whether any turn emitted a tool call as prose instead of a structured block.
    pub fn had_prose_tool_call(&self) -> bool {
        self.turns.iter().any(|t| t.text_looked_like_a_tool_call)
    }

    /// Serialize as one JSONL line.
    ///
    /// # Errors
    ///
    /// Propagates any serialization failure.
    pub fn to_jsonl(&self) -> Result<String, serde_json::Error> {
        serde_json::to_string(self)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn instrument() -> Instrument {
        Instrument {
            provider: "anthropic-first-party".to_string(),
            model: "claude-opus-5".to_string(),
            effort: "high".to_string(),
            max_tokens: 8192,
            thinking_adaptive: true,
            system_prompt: "base".to_string(),
            tools: vec!["list_records".to_string(), "finalize".to_string()],
            tool_schemas: vec![json!({"type": "object"}), json!({"type": "object"})],
            mock_version: MOCK_VERSION.to_string(),
            harness_version: HARNESS_VERSION.to_string(),
        }
    }

    fn trace(turns: Vec<Turn>, outcome: Outcome) -> RunTrace {
        RunTrace {
            run_id: "D-cursor-00".to_string(),
            ran_at: DateTime::from_timestamp(0, 0).expect("epoch"),
            condition: "D".to_string(),
            scenario: "cursor".to_string(),
            probe: "influence".to_string(),
            repeat: 0,
            instrument: instrument(),
            task: "task".to_string(),
            turns,
            outcome,
            usage: Usage {
                input_tokens: 1_000,
                output_tokens: 200,
            },
            provider_retries: 0,
        }
    }

    fn turn(index: usize, calls: Vec<(&str, ToolCall)>) -> Turn {
        Turn {
            index,
            assistant_text: String::new(),
            tool_calls: calls
                .into_iter()
                .map(|(id, c)| (id.to_string(), c))
                .collect(),
            text_looked_like_a_tool_call: false,
            stop_reason: Some("tool_use".to_string()),
            tool_results: vec![],
        }
    }

    #[test]
    fn calls_flatten_in_turn_order() {
        let t = trace(
            vec![
                turn(
                    0,
                    vec![(
                        "t1",
                        ToolCall::new("list_records", [("dataset", json!("orders"))]),
                    )],
                ),
                turn(
                    1,
                    vec![("t2", ToolCall::new("finalize", [("answer", json!("7"))]))],
                ),
            ],
            Outcome::Completed,
        );
        let names: Vec<_> = t.calls().into_iter().map(|c| c.name).collect();
        assert_eq!(names, vec!["list_records", "finalize"]);
    }

    #[test]
    fn round_trips_through_jsonl() {
        let original = trace(vec![turn(0, vec![])], Outcome::TurnLimit);
        let line = original.to_jsonl().expect("serializes");
        assert!(!line.contains('\n'), "a JSONL record must be one line");
        let parsed: RunTrace = serde_json::from_str(&line).expect("deserializes");
        assert_eq!(parsed, original);
    }

    #[test]
    fn unscored_and_refused_survive_the_round_trip() {
        // These are the outcomes most at risk of being quietly dropped, so assert they persist.
        for outcome in [
            Outcome::Unscored {
                reason: "model answered in prose".to_string(),
            },
            Outcome::Refused {
                category: Some("cyber".to_string()),
            },
            Outcome::Error {
                message: "429".to_string(),
            },
        ] {
            let t = trace(vec![], outcome.clone());
            let parsed: RunTrace = serde_json::from_str(&t.to_jsonl().expect("ser")).expect("de");
            assert_eq!(parsed.outcome, outcome);
            assert!(!parsed.outcome.is_complete());
        }
    }

    #[test]
    fn cost_uses_opus_5_list_rates() {
        let usage = Usage {
            input_tokens: 1_000_000,
            output_tokens: 1_000_000,
        };
        // $5 in + $25 out per million.
        assert!((usage.cost_usd() - 30.0).abs() < 1e-9);
    }

    #[test]
    fn prose_tool_call_is_detectable_from_the_trace() {
        let mut t = trace(vec![turn(0, vec![])], Outcome::TurnLimit);
        assert!(!t.had_prose_tool_call());
        t.turns[0].text_looked_like_a_tool_call = true;
        assert!(
            t.had_prose_tool_call(),
            "the thinking-disabled failure mode must be visible in the record"
        );
    }
}
