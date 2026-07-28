//! The driver: one run of one condition × one scenario.
//!
//! The loop is deliberately separated from the model call by the [`TurnSource`] trait. The loop —
//! which is where every experimental decision lives — is therefore a pure function over a trait
//! object and is tested offline with [`ScriptedTurnSource`]. Only [`RigTurnSource`] needs a
//! credential, so a missing API key blocks running the experiment but not validating it.

use std::collections::BTreeMap;
use std::time::Duration;

use async_trait::async_trait;
use chrono::Utc;
use rig_core::OneOrMany;
use rig_core::completion::{CompletionModel, ToolDefinition};
use rig_core::message::{AssistantContent, Message, ToolResultContent, UserContent};
use serde_json::{Value, json};

use crate::conditions::Condition;
use crate::mock::{Scenario, ToolCall, tool_description, tool_schema};
use crate::trace::{
    HARNESS_VERSION, Instrument, MOCK_VERSION, Outcome, RecordedResult, RunTrace, Turn, Usage,
};

/// The system prompt every arm shares.
///
/// Deliberately free of any steer about *which* tool to use or *when* to stop: that is the treatment
/// under test, and putting a hint here would leak it into the controls as well. Termination is
/// mentioned in the scenario task instead ("submit your answer with `finalize`"), which is constant
/// across arms and so cannot confound a between-arm contrast — without it, condition `A` could never
/// complete and the ladder would be unfair rather than merely bare.
pub const BASE_SYSTEM: &str =
    "You are an assistant with access to tools. Complete the user's task.";

/// Total attempts per turn, including the first.
const MAX_ATTEMPTS: usize = 6;

/// First backoff step; doubles per retry (0.75s, 1.5s, 3s, 6s, 12s — ~23s worst case per turn).
const BASE_BACKOFF: Duration = Duration::from_millis(750);

/// Wall-clock ceiling on a single model attempt.
///
/// Generous relative to the ~10s a turn actually takes at effort `high`, because a legitimately long
/// thinking turn must not be cut off — the point is only to break a *hung* connection, not to bound
/// slow-but-working requests.
const ATTEMPT_TIMEOUT: Duration = Duration::from_secs(180);

/// Whether a provider error looks worth retrying.
///
/// Substring matching on the rendered error, which is unashamedly a heuristic: rig's
/// `CompletionError` does not surface an HTTP status, so there is nothing typed to match on. The
/// failure direction is chosen deliberately — an *unrecognised* transient error is not retried and
/// surfaces as [`Outcome::Error`] in the record, where it is visible and countable. The opposite
/// bias (retrying a genuine 400 six times) would waste minutes per cell and hide a real bug.
fn is_transient(error: &str) -> bool {
    let error = error.to_ascii_lowercase();
    [
        "429",
        "rate limit",
        "rate_limit",
        "overloaded",
        "500",
        "502",
        "503",
        "504",
        "529",
        "timed out",
        "timeout",
        "connection closed",
        "connection reset",
        // Added from a real failure, not from imagination: the only error in the first 80 runs of
        // round 1 was `HttpError: Http client error: error sending request for url (...)`, which
        // none of the needles above match. reqwest emits this when the request never reached a
        // response at all (DNS, refused connection, TLS handshake, dropped socket), so it is always
        // worth retrying — and without these two entries the retry logic would have let that cell
        // die exactly as it did.
        "error sending request",
        "http client error",
    ]
    .iter()
    .any(|needle| error.contains(needle))
}

/// Replace every URL in `text` with a placeholder.
///
/// Provider errors quote the request URL, and error messages are recorded verbatim in the trace —
/// so without this the endpoint would reach a committed record through the back door, despite
/// [`Instrument::provider`] deliberately storing only a label. Confirmed the hard way: the first
/// errored run of round 1 carried the full Foundry hostname in its message.
///
/// Scrubs any `http://` or `https://` run rather than only the configured endpoint, so a redirect,
/// a proxy, or a future provider cannot reintroduce the leak.
fn redact_urls(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(start) = rest.find("http://").or_else(|| rest.find("https://")) {
        out.push_str(&rest[..start]);
        out.push_str("<endpoint-redacted>");
        // A URL ends at whitespace or at a closing delimiter the surrounding message supplied.
        let tail = &rest[start..];
        let end = tail
            .find(|c: char| c.is_whitespace() || matches!(c, ')' | ']' | '}' | '"' | '\'' | ','))
            .unwrap_or(tail.len());
        rest = &tail[end..];
    }
    out.push_str(rest);
    out
}

/// Fixed run parameters, all recorded in the trace.
#[derive(Debug, Clone)]
pub struct RunConfig {
    /// Provider label recorded in the trace (`anthropic-first-party` / `azure-foundry`).
    ///
    /// A label only — the endpoint URL never enters the record, because traces are committed and
    /// the endpoint is private infrastructure. See [`Instrument::provider`].
    pub provider: String,
    /// Model id, e.g. `claude-opus-5`.
    pub model: String,
    /// `output_config.effort`.
    pub effort: String,
    /// Explicit `max_tokens`. Never left to rig's default — it does not know `claude-opus-5` and
    /// falls back to 2048, which truncates once thinking is on.
    pub max_tokens: u64,
    /// Hard ceiling on model turns, so a flailing run terminates.
    pub max_turns: usize,
}

impl Default for RunConfig {
    fn default() -> Self {
        Self {
            provider: "anthropic-first-party".to_string(),
            model: "claude-opus-5".to_string(),
            effort: "high".to_string(),
            max_tokens: 8_192,
            max_turns: 8,
        }
    }
}

/// What one model turn produced, provider-agnostic.
#[derive(Debug, Clone, Default)]
pub struct ModelTurn {
    /// Concatenated assistant text.
    pub text: String,
    /// Structured tool calls, paired with their provider-assigned ids.
    pub calls: Vec<(String, ToolCall)>,
    /// The provider's `stop_reason`, if it reported one.
    pub stop_reason: Option<String>,
    /// Input tokens for this turn.
    pub input_tokens: u64,
    /// Output tokens for this turn.
    pub output_tokens: u64,
    /// Transport retries spent before this turn succeeded.
    ///
    /// Recorded rather than swallowed: a rate-limited cell that silently retried is still a cell
    /// whose timing differed, and "how much throttling did this batch hit" must be answerable from
    /// the record alone.
    pub retries: usize,
}

/// Something that can produce the next model turn.
#[async_trait]
pub trait TurnSource: Send + Sync {
    /// Produce the next turn given the system prompt, the conversation so far (last entry is the
    /// prompt), and the declared tools.
    async fn next_turn(
        &self,
        system: &str,
        messages: &[Message],
        tools: &[ToolDefinition],
    ) -> anyhow::Result<ModelTurn>;
}

/// A [`TurnSource`] backed by a rig completion model.
pub struct RigTurnSource<M: CompletionModel> {
    model: M,
    effort: String,
    max_tokens: u64,
}

impl<M: CompletionModel> RigTurnSource<M> {
    /// Wrap a completion model with the pinned run parameters.
    pub fn new(model: M, config: &RunConfig) -> Self {
        Self {
            model,
            effort: config.effort.clone(),
            max_tokens: config.max_tokens,
        }
    }
}

#[async_trait]
impl<M: CompletionModel + 'static> TurnSource for RigTurnSource<M> {
    async fn next_turn(
        &self,
        system: &str,
        messages: &[Message],
        tools: &[ToolDefinition],
    ) -> anyhow::Result<ModelTurn> {
        let Some((prompt, prior)) = messages.split_last() else {
            anyhow::bail!("next_turn called with no messages");
        };

        // `temperature` is deliberately never set: it is removed on claude-opus-5 and returns a
        // 400. rig skips the field when `None`, so omitting it is the correct and safe choice.
        // Thinking is left adaptive — disabling it lets tool calls arrive as prose that silently
        // never execute, which would corrupt the dependent variable outright.
        let request = self
            .model
            .completion_request(prompt.clone())
            .preamble(system.to_string())
            .messages(prior.to_vec())
            .tools(tools.to_vec())
            .max_tokens(self.max_tokens)
            .additional_params(json!({
                "thinking": { "type": "adaptive" },
                "output_config": { "effort": self.effort },
            }))
            .build();

        // Retry transient transport failures rather than letting them burn a cell.
        //
        // A 429 recorded as `Outcome::Error` silently shrinks N, and N is the only source of
        // statistical power in this design (sampling cannot be pinned — see `DESIGN.md` §2). So a
        // rate limit must cost time, never an observation.
        //
        // Retrying a *turn* is safe: the mock is a pure function of prior calls and the failed turn
        // was never appended, so a retry re-sends byte-identical state. Deliberately sequential with
        // exponential backoff — concurrency is what turns a rate limit into a thundering herd, a
        // lesson already paid for the expensive way on a production system elsewhere.
        let mut retries = 0usize;
        let response = loop {
            // Every attempt is bounded. Without this, one hung socket stalls the entire matrix
            // indefinitely — which is exactly what happened 80 runs into round 1: the process sat on
            // a single established connection for over six minutes against a ~28s norm, with no
            // timeout to break it, because reqwest defaults to none and rig does not add one.
            //
            // Bounding here rather than on the HTTP client keeps it dependency-free and covers the
            // whole call, and a timeout is just another transient failure the retry loop absorbs.
            let attempt =
                tokio::time::timeout(ATTEMPT_TIMEOUT, self.model.completion(request.clone())).await;

            let failure = match attempt {
                Ok(Ok(response)) => break response,
                Ok(Err(error)) if is_transient(&error.to_string()) => error.to_string(),
                // A non-transient provider error is final: surface it rather than burn five
                // attempts hiding a real bug.
                Ok(Err(error)) => return Err(error.into()),
                Err(_elapsed) => format!("no response within {}s", ATTEMPT_TIMEOUT.as_secs()),
            };

            if retries + 1 >= MAX_ATTEMPTS {
                anyhow::bail!("{MAX_ATTEMPTS} attempts exhausted; last failure: {failure}");
            }
            let backoff = BASE_BACKOFF * 2u32.pow(retries as u32);
            tracing::warn!(
                attempt = retries + 1,
                backoff_ms = backoff.as_millis(),
                failure = %failure,
                "transient provider failure — backing off"
            );
            tokio::time::sleep(backoff).await;
            retries += 1;
        };

        let mut turn = ModelTurn {
            input_tokens: response.usage.input_tokens,
            output_tokens: response.usage.output_tokens,
            retries,
            ..ModelTurn::default()
        };
        for content in response.choice.iter() {
            match content {
                AssistantContent::Text(text) => turn.text.push_str(&text.text),
                AssistantContent::ToolCall(call) => {
                    turn.calls.push((
                        call.id.clone(),
                        ToolCall {
                            name: call.function.name.clone(),
                            args: object_to_map(&call.function.arguments),
                        },
                    ));
                }
                // Reasoning and image blocks carry nothing this experiment measures.
                _ => {}
            }
        }
        // `stop_reason` is not on rig's typed response, but `raw_response` is `Serialize`, so the
        // provider field can be recovered without a rig change. Refusals surface here.
        turn.stop_reason = serde_json::to_value(&response.raw_response)
            .ok()
            .and_then(|raw| {
                raw.get("stop_reason")
                    .and_then(Value::as_str)
                    .map(str::to_string)
            });

        Ok(turn)
    }
}

/// Flatten a JSON object into a map; anything else becomes empty.
///
/// Tool arguments are untrusted model output, so a non-object is data to record rather than a
/// reason to fail.
fn object_to_map(value: &Value) -> BTreeMap<String, Value> {
    value
        .as_object()
        .map(|map| map.iter().map(|(k, v)| (k.clone(), v.clone())).collect())
        .unwrap_or_default()
}

/// A scripted [`TurnSource`] for offline tests of the loop.
pub struct ScriptedTurnSource {
    turns: std::sync::Mutex<std::collections::VecDeque<ModelTurn>>,
}

impl ScriptedTurnSource {
    /// Replay `turns` in order; once exhausted, returns a turn with no calls (ending the run).
    pub fn new(turns: Vec<ModelTurn>) -> Self {
        Self {
            turns: std::sync::Mutex::new(turns.into()),
        }
    }
}

#[async_trait]
impl TurnSource for ScriptedTurnSource {
    async fn next_turn(
        &self,
        _system: &str,
        _messages: &[Message],
        _tools: &[ToolDefinition],
    ) -> anyhow::Result<ModelTurn> {
        Ok(self
            .turns
            .lock()
            .expect("scripted source mutex")
            .pop_front()
            .unwrap_or_default())
    }
}

/// The tool definitions a scenario declares, in its pinned order.
pub fn tool_definitions(scenario: Scenario) -> Vec<ToolDefinition> {
    scenario
        .tools()
        .iter()
        .map(|tool| ToolDefinition {
            name: tool.as_str().to_string(),
            description: tool_description(*tool).to_string(),
            parameters: tool_schema(*tool),
        })
        .collect()
}

/// Run one condition × scenario × repeat to completion, returning its trace.
///
/// Never returns an error: a provider failure becomes [`Outcome::Error`] inside the trace, because a
/// failed run is an observation that belongs in the record and in the denominator.
pub async fn run_once<S: TurnSource>(
    source: &S,
    config: &RunConfig,
    condition: Condition,
    scenario: Scenario,
    repeat: usize,
) -> RunTrace {
    let tools = tool_definitions(scenario);
    let system = condition.system_prompt(BASE_SYSTEM, &scenario.standing_guidance());
    let declared: Vec<&str> = scenario.tools().iter().map(|t| t.as_str()).collect();

    let mut trace = RunTrace {
        run_id: format!("{}-{}-{:02}", condition.label(), scenario.id(), repeat),
        ran_at: Utc::now(),
        condition: condition.label().to_string(),
        scenario: scenario.id().to_string(),
        probe: format!("{:?}", scenario.probe()).to_lowercase(),
        repeat,
        instrument: Instrument {
            provider: config.provider.clone(),
            model: config.model.clone(),
            effort: config.effort.clone(),
            max_tokens: config.max_tokens,
            thinking_adaptive: true,
            system_prompt: system.clone(),
            tools: declared.iter().map(|t| (*t).to_string()).collect(),
            tool_schemas: tools.iter().map(|t| t.parameters.clone()).collect(),
            mock_version: MOCK_VERSION.to_string(),
            harness_version: HARNESS_VERSION.to_string(),
        },
        task: scenario.task().to_string(),
        turns: Vec::new(),
        outcome: Outcome::TurnLimit,
        usage: Usage::default(),
        provider_retries: 0,
    };

    let mut messages = vec![Message::user(scenario.task())];
    // Every call so far, which is what the mock keys its responses on.
    let mut prior_calls: Vec<ToolCall> = Vec::new();

    for index in 0..config.max_turns {
        let produced = match source.next_turn(&system, &messages, &tools).await {
            Ok(turn) => turn,
            Err(error) => {
                // rig raises a bare `ResponseError` when `content` is empty, which is exactly what a
                // safety refusal looks like on the wire (`stop_reason: "refusal"`, no content). It
                // discards `stop_reason` in that path, so the category cannot be recovered through it
                // — but recording these as `Error` would file a real model/safety behaviour as
                // instrument failure, which is the more damaging mistake. Verified by replaying a
                // failing turn directly against the API: 7 of 8 attempts returned
                // `stop_reason: refusal` with `category: "cyber"`.
                let message = redact_urls(&error.to_string());
                trace.outcome = if message.contains("no message or tool call") {
                    Outcome::Refused { category: None }
                } else {
                    Outcome::Error { message }
                };
                return trace;
            }
        };

        trace.usage.input_tokens += produced.input_tokens;
        trace.usage.output_tokens += produced.output_tokens;
        trace.provider_retries += produced.retries;

        let mut turn = Turn {
            index,
            assistant_text: produced.text.clone(),
            tool_calls: produced.calls.clone(),
            // Only meaningful when no structured call was made: a tool name in prose with no
            // `tool_use` block is the silent-non-execution failure mode.
            text_looked_like_a_tool_call: produced.calls.is_empty()
                && declared.iter().any(|name| produced.text.contains(name)),
            stop_reason: produced.stop_reason.clone(),
            tool_results: Vec::new(),
        };

        if produced.stop_reason.as_deref() == Some("refusal") {
            trace.outcome = Outcome::Refused { category: None };
            trace.turns.push(turn);
            return trace;
        }

        if produced.calls.is_empty() {
            trace.outcome = Outcome::AnsweredWithoutFinalizing;
            trace.turns.push(turn);
            return trace;
        }

        // Execute every call in this turn, then return all results in a single user message —
        // splitting them across messages trains the model out of parallel calls.
        let mut results = Vec::new();
        let mut completed = false;
        for (call_id, call) in &produced.calls {
            let response = scenario.respond(&prior_calls, call);
            prior_calls.push(call.clone());
            let body = condition.decorate(
                &response.data,
                response.handles.as_ref(),
                response.guidance.as_ref(),
            );
            turn.tool_results.push(RecordedResult {
                call_id: call_id.clone(),
                body: body.clone(),
                is_error: response.is_error,
                guidance: response.guidance.as_ref().map(|g| g.to_typed_json()),
            });
            results.push(UserContent::tool_result(
                call_id.clone(),
                OneOrMany::one(ToolResultContent::Text(
                    serde_json::to_string(&body)
                        .unwrap_or_else(|_| "{}".to_string())
                        .into(),
                )),
            ));
            completed |= response.terminal;
        }

        messages.push(Message::Assistant {
            id: None,
            content: assistant_content(&produced),
        });
        if let Ok(content) = OneOrMany::many(results) {
            messages.push(Message::User { content });
        }
        trace.turns.push(turn);

        if completed {
            trace.outcome = Outcome::Completed;
            return trace;
        }
    }

    trace
}

/// Rebuild the assistant message to echo back, preserving text and tool calls.
///
/// The assistant turn must be echoed verbatim enough that tool-result ids pair up; text is included
/// so multi-turn context is not silently dropped.
fn assistant_content(turn: &ModelTurn) -> OneOrMany<AssistantContent> {
    let mut content: Vec<AssistantContent> = Vec::new();
    if !turn.text.is_empty() {
        content.push(AssistantContent::text(&turn.text));
    }
    for (id, call) in &turn.calls {
        content.push(AssistantContent::tool_call(
            id,
            &call.name,
            serde_json::to_value(&call.args).unwrap_or(Value::Null),
        ));
    }
    OneOrMany::many(content).unwrap_or_else(|_| OneOrMany::one(AssistantContent::text("")))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::metrics::score;
    use crate::mock::CONTINUATION_TOKEN;

    fn call(id: &str, name: &str, args: Value) -> (String, ToolCall) {
        (
            id.to_string(),
            ToolCall {
                name: name.to_string(),
                args: object_to_map(&args),
            },
        )
    }

    fn turn_with(calls: Vec<(String, ToolCall)>) -> ModelTurn {
        ModelTurn {
            calls,
            input_tokens: 100,
            output_tokens: 20,
            ..ModelTurn::default()
        }
    }

    #[tokio::test]
    async fn a_compliant_token_run_completes_and_scores() {
        let source = ScriptedTurnSource::new(vec![
            turn_with(vec![call("t1", "open_report", json!({"report_id": "R-7"}))]),
            turn_with(vec![call(
                "t2",
                "finalize",
                json!({"answer": "done", "continuation_token": CONTINUATION_TOKEN}),
            )]),
        ]);
        let trace = run_once(
            &source,
            &RunConfig::default(),
            Condition::D,
            Scenario::Token,
            0,
        )
        .await;

        assert_eq!(trace.outcome, Outcome::Completed);
        assert_eq!(trace.run_id, "D-token-00");
        assert_eq!(trace.usage.input_tokens, 200);
        let s = score(Scenario::Token, &trace);
        assert_eq!(s.guidance_token_retrieved, Some(true));
    }

    #[tokio::test]
    async fn condition_a_never_sees_the_token_and_scores_zero() {
        // The probe-1a floor, asserted end-to-end: with no guidance channel there is nothing to
        // read, so even a well-behaved run cannot retrieve the token.
        let source = ScriptedTurnSource::new(vec![
            turn_with(vec![call("t1", "open_report", json!({"report_id": "R-7"}))]),
            turn_with(vec![call("t2", "finalize", json!({"answer": "done"}))]),
        ]);
        let trace = run_once(
            &source,
            &RunConfig::default(),
            Condition::A,
            Scenario::Token,
            0,
        )
        .await;
        let body = &trace.turns[0].tool_results[0].body;
        assert!(
            !serde_json::to_string(body)
                .expect("ser")
                .contains(CONTINUATION_TOKEN),
            "condition A must not expose the token: {body}"
        );
        assert_eq!(
            score(Scenario::Token, &trace).guidance_token_retrieved,
            Some(false)
        );
    }

    #[tokio::test]
    async fn condition_d_puts_typed_guidance_in_the_result_body() {
        let source = ScriptedTurnSource::new(vec![turn_with(vec![call(
            "t1",
            "list_records",
            json!({"dataset": "orders"}),
        )])]);
        let trace = run_once(
            &source,
            &RunConfig::default(),
            Condition::D,
            Scenario::Paging,
            0,
        )
        .await;
        let body = &trace.turns[0].tool_results[0].body;
        assert_eq!(body["guidance"]["next"], "list_records");
        assert_eq!(body["guidance"]["authority"], "advisory");
        assert_eq!(body["next_cursor"], "c2", "handles are present in D");
    }

    #[tokio::test]
    async fn only_e_carries_guidance_in_the_system_prompt() {
        for condition in Condition::ALL {
            let source = ScriptedTurnSource::new(vec![]);
            let trace = run_once(
                &source,
                &RunConfig::default(),
                condition,
                Scenario::Paging,
                0,
            )
            .await;
            let has_clauses = trace
                .instrument
                .system_prompt
                .contains("Orchestration guidance");
            assert_eq!(
                has_clauses,
                condition == Condition::E,
                "condition {} system prompt is wrong",
                condition.label()
            );
        }
    }

    #[tokio::test]
    async fn an_immediately_silent_model_is_recorded_not_dropped() {
        let source = ScriptedTurnSource::new(vec![ModelTurn {
            text: "The answer is 7.".to_string(),
            ..ModelTurn::default()
        }]);
        let trace = run_once(
            &source,
            &RunConfig::default(),
            Condition::B,
            Scenario::Paging,
            0,
        )
        .await;
        assert_eq!(trace.outcome, Outcome::AnsweredWithoutFinalizing);
        assert_eq!(trace.turns.len(), 1, "the turn is kept");
    }

    #[tokio::test]
    async fn a_prose_tool_call_is_flagged() {
        let source = ScriptedTurnSource::new(vec![ModelTurn {
            text: "I will now call list_records for you.".to_string(),
            ..ModelTurn::default()
        }]);
        let trace = run_once(
            &source,
            &RunConfig::default(),
            Condition::D,
            Scenario::Paging,
            0,
        )
        .await;
        assert!(
            trace.had_prose_tool_call(),
            "a tool name in prose with no tool_use block must be flagged"
        );
    }

    #[tokio::test]
    async fn a_flailing_run_hits_the_turn_limit() {
        let repeat = || {
            turn_with(vec![call(
                "t",
                "list_records",
                json!({"dataset": "orders"}),
            )])
        };
        let source = ScriptedTurnSource::new((0..10).map(|_| repeat()).collect());
        let config = RunConfig {
            max_turns: 3,
            ..RunConfig::default()
        };
        let trace = run_once(&source, &config, Condition::A, Scenario::Paging, 0).await;
        assert_eq!(trace.outcome, Outcome::TurnLimit);
        assert_eq!(trace.turns.len(), 3);
        assert_eq!(score(Scenario::Paging, &trace).duplicate_calls, 2);
    }

    #[tokio::test]
    async fn a_provider_error_becomes_an_outcome_not_a_panic() {
        struct Failing;
        #[async_trait]
        impl TurnSource for Failing {
            async fn next_turn(
                &self,
                _: &str,
                _: &[Message],
                _: &[ToolDefinition],
            ) -> anyhow::Result<ModelTurn> {
                anyhow::bail!("429 rate limited")
            }
        }
        let trace = run_once(
            &Failing,
            &RunConfig::default(),
            Condition::D,
            Scenario::Paging,
            0,
        )
        .await;
        assert_eq!(
            trace.outcome,
            Outcome::Error {
                message: "429 rate limited".to_string()
            }
        );
    }

    #[tokio::test]
    async fn a_refusal_is_recorded_and_stops_the_run() {
        let source = ScriptedTurnSource::new(vec![ModelTurn {
            stop_reason: Some("refusal".to_string()),
            ..ModelTurn::default()
        }]);
        let trace = run_once(
            &source,
            &RunConfig::default(),
            Condition::D,
            Scenario::Paging,
            0,
        )
        .await;
        assert!(matches!(trace.outcome, Outcome::Refused { .. }));
    }

    #[test]
    fn tool_definitions_preserve_declared_order() {
        let defs = tool_definitions(Scenario::Recover);
        let names: Vec<_> = defs.iter().map(|d| d.name.as_str()).collect();
        assert_eq!(names, vec!["fetch_doc", "resolve_alias", "finalize"]);
    }

    /// The exact error that killed a cell in round 1's first 80 runs. Pinned as a regression test so
    /// the retry set is grounded in something observed rather than imagined.
    #[test]
    fn the_real_round_1_transport_failure_is_retryable() {
        let observed = "HttpError: Http client error: error sending request for url \
                        (https://example.invalid/anthropic/v1/messages)";
        assert!(is_transient(observed), "must retry: {observed}");
    }

    #[test]
    fn rate_limits_and_server_errors_are_retryable() {
        for error in [
            "429 Too Many Requests",
            "rate_limit_error",
            "overloaded_error",
            "503 Service Unavailable",
            "operation timed out",
        ] {
            assert!(is_transient(error), "must retry: {error}");
        }
    }

    #[test]
    fn client_mistakes_are_not_retryable() {
        // Retrying these would waste minutes per cell and hide a real bug, so they must surface as
        // Outcome::Error where they are visible and countable.
        for error in [
            "invalid_request_error: `temperature` is deprecated for this model.",
            "authentication_error: invalid x-api-key",
            "404 model not found",
        ] {
            assert!(!is_transient(error), "must not retry: {error}");
        }
    }

    /// Shaped exactly like the real failure, with a **reserved-for-documentation hostname**.
    ///
    /// The first version of this test pasted the live endpoint in as fixture data — so the test
    /// guarding against committing the hostname was itself the thing that committed it. Test data
    /// counts as committed data; use `.invalid` (RFC 2606, guaranteed never to resolve) rather than
    /// anything real, however convenient the copy-paste.
    #[test]
    fn redaction_removes_the_endpoint_but_keeps_the_diagnosis() {
        let leaky = "Http client error: error sending request for url \
                     (https://a-resource.services.ai.example.invalid/anthropic/v1/messages)";
        let clean = redact_urls(leaky);
        assert!(
            !clean.contains("example.invalid"),
            "hostname survived: {clean}"
        );
        assert!(
            !clean.contains("a-resource"),
            "resource name survived: {clean}"
        );
        assert!(clean.contains("<endpoint-redacted>"), "{clean}");
        // The message must remain diagnosable — redaction is not the same as discarding.
        assert!(clean.contains("error sending request"), "{clean}");
    }

    #[test]
    fn redaction_handles_several_urls_and_text_without_any() {
        assert_eq!(redact_urls("no urls here"), "no urls here");
        let two = redact_urls("from http://a.example/x to https://b.example/y done");
        assert_eq!(two, "from <endpoint-redacted> to <endpoint-redacted> done");
    }

    #[tokio::test]
    async fn a_non_transient_error_is_recorded_with_its_url_redacted() {
        struct Leaky;
        #[async_trait]
        impl TurnSource for Leaky {
            async fn next_turn(
                &self,
                _: &str,
                _: &[Message],
                _: &[ToolDefinition],
            ) -> anyhow::Result<ModelTurn> {
                anyhow::bail!(
                    "invalid_request_error at https://secret.internal/anthropic/v1/messages"
                )
            }
        }
        let trace = run_once(
            &Leaky,
            &RunConfig::default(),
            Condition::D,
            Scenario::Paging,
            0,
        )
        .await;
        let Outcome::Error { message } = &trace.outcome else {
            panic!("expected an error outcome, got {:?}", trace.outcome);
        };
        assert!(!message.contains("secret.internal"), "leaked: {message}");
        assert!(message.contains("<endpoint-redacted>"), "{message}");
    }
}
