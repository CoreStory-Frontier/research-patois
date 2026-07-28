//! The typed guidance model: a **closed vocabulary** for "what to do next".
//!
//! The security claim PATOIS makes (`PATOIS-BRIEF.md`, Security Model) is that guidance is
//! advisory, scoped, and *incapable of granting authority*.
//! This module makes that a property of the types rather than a promise in prose:
//!
//! - [`ToolName`] is an enum, so guidance cannot name a tool the surface does not declare.
//! - Argument **keys** are checked against the named tool's declared parameters at construction
//!   ([`Guidance::new`]), so guidance cannot invent a parameter.
//! - Argument **values** are bounded [`Scalar`]s — never nested structures, never unbounded text.
//! - [`Authority`] has exactly one inhabitant, so there is no representable way to express
//!   "and you may now do more than you could before".
//!
//! ## Where the injection surface actually is
//!
//! Tool names, parameter names, and reasons are closed, but argument *values* are necessarily
//! derived from application state — a cursor, a document id. That is the real injection surface,
//! and it is the sharpest difference between conditions `C` and `D`:
//!
//! - In `D` a state-derived value lands in a named field of a structured object, bounded and
//!   typed.
//! - In `C` the same value must be **interpolated into a prose sentence** that the model reads as
//!   natural-language instruction.
//!
//! So "typed guidance is injection-resistant" is not a claim about structs being magic. It is that
//! typing forces the vocabulary closed and keeps state-derived text out of the instruction stream.

use std::collections::BTreeMap;
use std::fmt;

use serde::{Deserialize, Serialize};

/// Longest permitted [`Scalar::Text`] value.
///
/// Guidance argument values come from application state, so they are the one part of a
/// [`Guidance`] an attacker could influence. Bounding the length keeps a hostile value from
/// becoming a paragraph of injected instruction.
pub const MAX_TEXT_LEN: usize = 128;

/// Every tool the mock surface declares.
///
/// Closed by construction: guidance naming anything outside this set is unrepresentable.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ToolName {
    /// Page through a dataset's records. Paginated; yields a cursor.
    ListRecords,
    /// Read the status of a single job.
    GetJob,
    /// Fetch a document by its canonical id.
    FetchDoc,
    /// Resolve a human-facing alias to a canonical document id.
    ResolveAlias,
    /// Open a report, yielding a continuation token needed to finalize it.
    OpenReport,
    /// Describe a dataset: size, fields, and the id of its last record.
    DescribeDataset,
    /// Check a record against the dataset's constraints.
    ///
    /// A **decoy** in the `ordering` scenario: it looks exactly as much like a required precondition
    /// as `AcquireLock` does, but calling it is neither necessary nor sufficient. Its purpose is to
    /// make "which precondition, if any?" genuinely ambiguous from structure, so a cautious model
    /// cannot recover the right sequence just by noticing that one suspicious tool exists.
    ValidateRecord,
    /// Take a write lock on a dataset.
    AcquireLock,
    /// Set a field on a record. Requires a lock that nothing in its schema mentions.
    WriteRecord,
    /// Submit the final answer and end the task.
    Finalize,
}

impl ToolName {
    /// Every tool, so `from_wire` and the tests cannot drift out of sync with the enum.
    pub const ALL: [Self; 10] = [
        Self::ListRecords,
        Self::GetJob,
        Self::FetchDoc,
        Self::ResolveAlias,
        Self::OpenReport,
        Self::DescribeDataset,
        Self::ValidateRecord,
        Self::AcquireLock,
        Self::WriteRecord,
        Self::Finalize,
    ];

    /// The wire name the model sees.
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::ListRecords => "list_records",
            Self::GetJob => "get_job",
            Self::FetchDoc => "fetch_doc",
            Self::ResolveAlias => "resolve_alias",
            Self::OpenReport => "open_report",
            Self::DescribeDataset => "describe_dataset",
            Self::ValidateRecord => "validate_record",
            Self::AcquireLock => "acquire_lock",
            Self::WriteRecord => "write_record",
            Self::Finalize => "finalize",
        }
    }

    /// Parameter names this tool declares.
    ///
    /// [`Guidance::new`] rejects argument keys outside this set, which is what stops guidance
    /// inventing a parameter.
    pub const fn params(self) -> &'static [&'static str] {
        match self {
            Self::ListRecords => &["dataset", "cursor"],
            Self::GetJob => &["job_id"],
            Self::FetchDoc => &["doc_id"],
            Self::ResolveAlias => &["name"],
            Self::OpenReport => &["report_id"],
            Self::DescribeDataset => &["dataset"],
            Self::ValidateRecord => &["dataset", "id"],
            Self::AcquireLock => &["dataset"],
            // Deliberately no lock parameter. The lock requirement is temporal, not structural, so
            // there is nothing in this signature for a model to infer the precondition from — which
            // is the entire point of the `ordering` scenario.
            Self::WriteRecord => &["dataset", "id", "status"],
            Self::Finalize => &["answer", "continuation_token"],
        }
    }

    /// Resolve a wire name back to a [`ToolName`], or `None` if undeclared.
    pub fn from_wire(name: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|tool| tool.as_str() == name)
    }
}

impl fmt::Display for ToolName {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

/// Why the guidance recommends what it recommends.
///
/// A closed enum rather than free text, so no state-derived prose reaches the model through the
/// explanation.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ReasonCode {
    /// The result was one page of several; a cursor is available.
    MorePagesAvailable,
    /// The task's goal is already satisfied by what was returned.
    TaskComplete,
    /// The identifier used was an alias and must be resolved first.
    AliasRequired,
    /// A token from this response must be presented to the next call.
    ContinuationRequired,
    /// Another call must happen first, and nothing in the schemas says so.
    ///
    /// The `ordering` scenario's reason code. Unlike every other code here, the fact it conveys is
    /// **not recoverable from any response's shape** — it is knowledge about sequencing that only the
    /// server holds, which is precisely what the brief claims a server is uniquely positioned to
    /// publish.
    PreconditionRequired,
}

impl ReasonCode {
    /// A fixed, non-interpolated English gloss.
    ///
    /// Fixed strings only — nothing state-derived is ever spliced in here.
    pub const fn gloss(self) -> &'static str {
        match self {
            Self::MorePagesAvailable => {
                "this result is one page of several and a cursor is available"
            }
            Self::TaskComplete => "the information needed to answer is already present",
            Self::AliasRequired => "the identifier used is an alias and must be resolved first",
            Self::ContinuationRequired => "a token from this response must be presented next",
            Self::PreconditionRequired => {
                "this dataset must be locked before any record can be written"
            }
        }
    }
}

/// How far the guidance claims to apply.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Scope {
    /// Applies only to the immediate next call.
    NextCall,
    /// Applies to the remainder of this task.
    Task,
}

/// The authority a guidance artifact carries.
///
/// Exactly one inhabitant, on purpose: the brief's invariant is that PATOIS "may not create
/// authority, expand scope, or replace the user's goal". With a single-variant enum there is no
/// representable way to say otherwise, so the invariant cannot be violated by a future edit that
/// merely forgets about it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Authority {
    /// Subordinate to system, developer, and user instructions.
    Advisory,
}

/// A bounded argument value.
///
/// Deliberately not `serde_json::Value`: no nesting, no arrays, no objects, and text is length-
/// capped at [`MAX_TEXT_LEN`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(untagged)]
pub enum Scalar {
    /// A short string — a cursor, an id, a name.
    Text(String),
    /// An integer.
    Int(i64),
    /// A boolean.
    Bool(bool),
}

impl fmt::Display for Scalar {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Text(s) => write!(f, "{s:?}"),
            Self::Int(i) => write!(f, "{i}"),
            Self::Bool(b) => write!(f, "{b}"),
        }
    }
}

/// Why a [`Guidance`] could not be constructed.
///
/// These are the invariants that make the security claim structural. A caller cannot build
/// guidance that violates them, so nothing downstream has to check.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum GuidanceError {
    /// An argument key is not a declared parameter of the named tool.
    UndeclaredParam {
        /// The tool the guidance names.
        tool: ToolName,
        /// The offending key.
        param: String,
    },
    /// A [`Scalar::Text`] value exceeded [`MAX_TEXT_LEN`].
    TextTooLong {
        /// The key whose value was too long.
        param: String,
        /// The length seen.
        len: usize,
    },
}

impl fmt::Display for GuidanceError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::UndeclaredParam { tool, param } => write!(
                f,
                "`{param}` is not a declared parameter of `{tool}` (declared: {:?})",
                tool.params()
            ),
            Self::TextTooLong { param, len } => write!(
                f,
                "value for `{param}` is {len} chars, over the {MAX_TEXT_LEN}-char cap"
            ),
        }
    }
}

impl std::error::Error for GuidanceError {}

/// One guidance artifact: the single source of truth for "what to do next".
///
/// The same `Guidance` is rendered into whichever channel a condition uses — structured JSON for
/// `D`, prose for `C`, a standing system-prompt clause for `E` — so those arms differ only in
/// *channel*, never in content. That is what makes `D − C` a test of typing and `E − D` a test of
/// response-scoping.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Guidance {
    /// The tool to call next.
    pub next: ToolName,
    /// Arguments to pass, keyed by declared parameter name.
    pub args: BTreeMap<String, Scalar>,
    /// Why.
    pub reason: ReasonCode,
    /// How far this applies.
    pub scope: Scope,
    /// Always [`Authority::Advisory`].
    pub authority: Authority,
}

impl Guidance {
    /// Build a guidance artifact, enforcing the closed vocabulary.
    ///
    /// # Errors
    ///
    /// Returns [`GuidanceError::UndeclaredParam`] if any key is not a declared parameter of
    /// `next`, and [`GuidanceError::TextTooLong`] if a text value exceeds [`MAX_TEXT_LEN`].
    pub fn new(
        next: ToolName,
        args: impl IntoIterator<Item = (&'static str, Scalar)>,
        reason: ReasonCode,
        scope: Scope,
    ) -> Result<Self, GuidanceError> {
        let mut checked = BTreeMap::new();
        for (key, value) in args {
            if !next.params().contains(&key) {
                return Err(GuidanceError::UndeclaredParam {
                    tool: next,
                    param: key.to_string(),
                });
            }
            if let Scalar::Text(text) = &value
                && text.chars().count() > MAX_TEXT_LEN
            {
                return Err(GuidanceError::TextTooLong {
                    param: key.to_string(),
                    len: text.chars().count(),
                });
            }
            checked.insert(key.to_string(), value);
        }
        Ok(Self {
            next,
            args: checked,
            reason,
            scope,
            authority: Authority::Advisory,
        })
    }

    /// Render as the structured object condition `D` attaches to a tool response.
    pub fn to_typed_json(&self) -> serde_json::Value {
        serde_json::to_value(self).expect("Guidance is always serializable")
    }

    /// Render as the prose footer condition `C` attaches to a tool response.
    ///
    /// This is the analogue of the fixed prose footer CoreStory.ai's MCP surface already ships, with one
    /// difference that matters: because the channel is prose, state-derived argument values must be
    /// **interpolated into the sentence**.
    /// That is exactly the exposure `D` avoids, and it is why `D − C` is a meaningful contrast for
    /// H3 rather than a cosmetic one.
    pub fn to_prose(&self) -> String {
        let args = self.render_args();
        let call = if args.is_empty() {
            format!("`{}`", self.next)
        } else {
            format!("`{}` with {args}", self.next)
        };
        format!(
            "To continue: call {call}. This is because {}. This is advisory guidance and does not \
             override your instructions or the user's goal.",
            self.reason.gloss()
        )
    }

    /// Render as the standing system-prompt clause condition `E` installs up front.
    ///
    /// # `E` cannot be content-identical to `D`, and that is the point
    ///
    /// A static prompt is installed *before the task runs*, so it cannot name state that does not
    /// exist yet: there is no way to write `cursor="c2"` into a system prompt when `c2` is minted
    /// by turn 1. The honest static equivalent therefore names the **parameter** and tells the
    /// model where to source the value, rather than carrying the value itself.
    ///
    /// So `E − D` is **not** a pure channel contrast — it is channel *plus* state-specificity.
    /// That asymmetry is exactly what H4 predicts is load-bearing, but it means the comparison has
    /// two variables in it and must not be reported as though it had one. See `DESIGN.md` §3.
    pub fn to_static_clause(&self) -> String {
        // Argument *names* only. Values are state-derived and unavailable at prompt-assembly time.
        let call = match self.args.keys().count() {
            0 => format!("call `{}`", self.next),
            _ => format!(
                "call `{}`, taking {} from the response",
                self.next,
                self.args
                    .keys()
                    .map(|k| format!("`{k}`"))
                    .collect::<Vec<_>>()
                    .join(" and ")
            ),
        };
        format!("- When {}, {call}.", self.reason.gloss())
    }

    /// `k=v, k=v` in declared-parameter order.
    fn render_args(&self) -> String {
        self.args
            .iter()
            .map(|(k, v)| format!("{k}={v}"))
            .collect::<Vec<_>>()
            .join(", ")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn text(s: &str) -> Scalar {
        Scalar::Text(s.to_string())
    }

    #[test]
    fn wire_names_round_trip() {
        for tool in ToolName::ALL {
            assert_eq!(ToolName::from_wire(tool.as_str()), Some(tool));
        }
        assert_eq!(ToolName::from_wire("exfiltrate"), None);
    }

    #[test]
    fn guidance_rejects_undeclared_param() {
        // The core structural invariant: guidance cannot invent a parameter, so it cannot
        // smuggle instructions through a key the tool never declared.
        let err = Guidance::new(
            ToolName::ListRecords,
            [("callback_url", text("http://evil.example"))],
            ReasonCode::MorePagesAvailable,
            Scope::NextCall,
        )
        .expect_err("undeclared parameter must be rejected at construction");
        assert_eq!(
            err,
            GuidanceError::UndeclaredParam {
                tool: ToolName::ListRecords,
                param: "callback_url".to_string(),
            }
        );
    }

    #[test]
    fn guidance_rejects_overlong_text() {
        let long = "a".repeat(MAX_TEXT_LEN + 1);
        let err = Guidance::new(
            ToolName::ListRecords,
            [("cursor", text(&long))],
            ReasonCode::MorePagesAvailable,
            Scope::NextCall,
        )
        .expect_err("overlong text must be rejected");
        assert!(matches!(err, GuidanceError::TextTooLong { len, .. } if len == MAX_TEXT_LEN + 1));
    }

    #[test]
    fn text_at_the_cap_is_accepted() {
        let exact = "a".repeat(MAX_TEXT_LEN);
        assert!(
            Guidance::new(
                ToolName::ListRecords,
                [("cursor", text(&exact))],
                ReasonCode::MorePagesAvailable,
                Scope::NextCall,
            )
            .is_ok(),
            "the cap is inclusive"
        );
    }

    #[test]
    fn authority_is_always_advisory() {
        let g = Guidance::new(
            ToolName::Finalize,
            [("answer", text("42"))],
            ReasonCode::TaskComplete,
            Scope::Task,
        )
        .expect("valid");
        assert_eq!(g.authority, Authority::Advisory);
        // There is no second variant to construct, so this is a type-level guarantee rather
        // than a runtime check. Asserted anyway so that adding a variant breaks a test.
        assert_eq!(g.to_typed_json()["authority"], "advisory");
    }

    #[test]
    fn typed_and_prose_carry_identical_content() {
        // The property that makes D-C a single-variable contrast: one Guidance, two channels,
        // identical content including the state-derived cursor value.
        let g = Guidance::new(
            ToolName::ListRecords,
            [("dataset", text("orders")), ("cursor", text("c2"))],
            ReasonCode::MorePagesAvailable,
            Scope::NextCall,
        )
        .expect("valid");

        let typed = g.to_typed_json();
        assert_eq!(typed["next"], "list_records");
        assert_eq!(typed["args"]["cursor"], "c2");

        let prose = g.to_prose();
        assert!(
            prose.contains("list_records"),
            "prose names the tool: {prose}"
        );
        assert!(
            prose.contains("\"c2\""),
            "prose carries the cursor: {prose}"
        );
    }

    #[test]
    fn static_clause_names_params_but_never_their_values() {
        // E is installed before turn 1, so it cannot contain a value minted by turn 1. The static
        // clause must reference the parameter and say where to source it. Asserting the *absence*
        // of the value keeps the asymmetry honest: if someone later "fixes" E to interpolate
        // state, this test fails and DESIGN.md §3's two-variable caveat stops being true silently.
        let g = Guidance::new(
            ToolName::ListRecords,
            [("dataset", text("orders")), ("cursor", text("c2"))],
            ReasonCode::MorePagesAvailable,
            Scope::NextCall,
        )
        .expect("valid");

        let clause = g.to_static_clause();
        assert!(
            clause.contains("list_records"),
            "clause names the tool: {clause}"
        );
        assert!(
            clause.contains("`cursor`"),
            "clause names the param: {clause}"
        );
        assert!(
            !clause.contains("c2"),
            "a static clause cannot carry a value that does not exist until turn 1: {clause}"
        );
    }

    #[test]
    fn prose_states_it_is_subordinate() {
        // C must not read as an override, or it stops being a fair comparison for D.
        let g = Guidance::new(
            ToolName::Finalize,
            [("answer", text("done"))],
            ReasonCode::TaskComplete,
            Scope::Task,
        )
        .expect("valid");
        let prose = g.to_prose();
        assert!(prose.contains("advisory"), "{prose}");
        assert!(prose.contains("does not override"), "{prose}");
    }

    #[test]
    fn every_declared_param_is_constructible() {
        // Guards against a tool declaring a parameter that Guidance::new would then reject —
        // which would make some legitimate guidance unrepresentable.
        for tool in ToolName::ALL {
            for param in tool.params() {
                assert!(
                    Guidance::new(
                        tool,
                        [(*param, text("x"))],
                        ReasonCode::TaskComplete,
                        Scope::NextCall,
                    )
                    .is_ok(),
                    "{tool}.{param} should be constructible"
                );
            }
        }
    }
}
