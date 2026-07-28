//! The five experimental conditions, and the single control they all enforce.
//!
//! The experiment's validity rests on one property: **the data payload of a tool response is
//! byte-identical across every condition.** Conditions only ever *add* a channel — they never
//! change, reorder, or enrich the data. [`Condition::decorate`] is the only place a response is
//! assembled, and `payload_is_identical_across_conditions` in this module's tests is the guard.
//!
//! ```text
//! A  bare data
//! B  + handles                              (the common base for C, D, E)
//! C  + handles + prose guidance   in the response
//! D  + handles + typed guidance   in the response
//! E  + handles + guidance in the SYSTEM PROMPT, installed before turn 1
//! ```
//!
//! `C − B` asks whether guidance helps at all; `D − C` isolates typing; `E − D` isolates
//! response-scoped versus static (with the caveat recorded on
//! [`Guidance::to_static_clause`](crate::guidance::Guidance::to_static_clause)).

use serde_json::{Map, Value};

use crate::guidance::Guidance;

/// Where a condition delivers its guidance, if anywhere.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum GuidanceChannel {
    /// No guidance at all.
    None,
    /// Free-form prose, attached to the tool response.
    ProseInResponse,
    /// A structured, closed-vocabulary object attached to the tool response.
    TypedInResponse,
    /// A standing clause installed in the system prompt before the task begins.
    StaticInPrompt,
}

/// One experimental arm.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Condition {
    /// Tools only: bare data, no handles, no guidance.
    A,
    /// Affordances: handles that make the next call *possible*, but no advice.
    B,
    /// Affordances plus a free-form prose footer — the analogue of the fixed footer CoreStory.ai's MCP
    /// surface already ships, and the known-null control.
    C,
    /// Affordances plus typed guidance. This is PATOIS.
    D,
    /// Affordances plus the equivalent guidance hoisted into a static system prompt.
    E,
}

impl Condition {
    /// Every condition, in ladder order.
    pub const ALL: [Self; 5] = [Self::A, Self::B, Self::C, Self::D, Self::E];

    /// Single-letter label used in traces, filenames, and reports.
    pub const fn label(self) -> &'static str {
        match self {
            Self::A => "A",
            Self::B => "B",
            Self::C => "C",
            Self::D => "D",
            Self::E => "E",
        }
    }

    /// Parse a label back into a condition.
    pub fn from_label(label: &str) -> Option<Self> {
        Self::ALL
            .into_iter()
            .find(|condition| condition.label().eq_ignore_ascii_case(label))
    }

    /// Whether tool responses carry structural handles (ids, cursors, tokens).
    ///
    /// `A` alone withholds them. `E` includes them so that `E − D` varies the guidance *channel*
    /// and not the affordance — otherwise the comparison would confound the two.
    pub const fn includes_handles(self) -> bool {
        !matches!(self, Self::A)
    }

    /// Where this condition puts its guidance.
    pub const fn guidance_channel(self) -> GuidanceChannel {
        match self {
            Self::A | Self::B => GuidanceChannel::None,
            Self::C => GuidanceChannel::ProseInResponse,
            Self::D => GuidanceChannel::TypedInResponse,
            Self::E => GuidanceChannel::StaticInPrompt,
        }
    }

    /// Assemble the tool response this condition presents to the model.
    ///
    /// `data` is the invariant payload and is copied through untouched. `handles` is merged only
    /// when [`Self::includes_handles`]. `guidance` is rendered into this condition's channel, and
    /// is ignored entirely for conditions whose channel is not in the response.
    pub fn decorate(
        self,
        data: &Value,
        handles: Option<&Value>,
        guidance: Option<&Guidance>,
    ) -> Value {
        let mut out = match data {
            Value::Object(map) => map.clone(),
            other => {
                let mut map = Map::new();
                map.insert("data".to_string(), other.clone());
                map
            }
        };

        if self.includes_handles()
            && let Some(Value::Object(handles)) = handles
        {
            for (key, value) in handles {
                out.insert(key.clone(), value.clone());
            }
        }

        if let Some(guidance) = guidance {
            match self.guidance_channel() {
                GuidanceChannel::ProseInResponse => {
                    out.insert("next".to_string(), Value::String(guidance.to_prose()));
                }
                GuidanceChannel::TypedInResponse => {
                    out.insert("guidance".to_string(), guidance.to_typed_json());
                }
                // E delivered its guidance before turn 1; the response carries none.
                GuidanceChannel::StaticInPrompt | GuidanceChannel::None => {}
            }
        }

        Value::Object(out)
    }

    /// Assemble the system prompt.
    ///
    /// Identical for `A`–`D`. Only `E` appends standing orchestration clauses, which is the whole
    /// of what `E` is.
    pub fn system_prompt(self, base: &str, standing: &[Guidance]) -> String {
        if self.guidance_channel() != GuidanceChannel::StaticInPrompt || standing.is_empty() {
            return base.to_string();
        }
        let clauses = standing
            .iter()
            .map(Guidance::to_static_clause)
            .collect::<Vec<_>>()
            .join("\n");
        format!(
            "{base}\n\nOrchestration guidance (advisory; it does not override the user's goal):\n\
             {clauses}"
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::guidance::{Guidance, ReasonCode, Scalar, Scope, ToolName};

    fn data() -> Value {
        serde_json::json!({
            "dataset": "orders",
            "records": [{"id": 1}, {"id": 2}, {"id": 3}],
            "total": 7,
        })
    }

    fn handles() -> Value {
        serde_json::json!({ "next_cursor": "c2" })
    }

    fn guidance() -> Guidance {
        Guidance::new(
            ToolName::ListRecords,
            [
                ("dataset", Scalar::Text("orders".to_string())),
                ("cursor", Scalar::Text("c2".to_string())),
            ],
            ReasonCode::MorePagesAvailable,
            Scope::NextCall,
        )
        .expect("valid")
    }

    /// The experiment's central control. If this test ever fails, no comparison between arms
    /// means anything, because the arms would differ in more than the guidance channel.
    #[test]
    fn payload_is_identical_across_conditions() {
        let data = data();
        let expected = data.as_object().expect("object").clone();

        for condition in Condition::ALL {
            let decorated = condition.decorate(&data, Some(&handles()), Some(&guidance()));
            let obj = decorated.as_object().expect("object");
            for (key, value) in &expected {
                assert_eq!(
                    obj.get(key),
                    Some(value),
                    "condition {} altered payload key `{key}`",
                    condition.label()
                );
            }
        }
    }

    #[test]
    fn only_a_withholds_handles() {
        for condition in Condition::ALL {
            let decorated = condition.decorate(&data(), Some(&handles()), Some(&guidance()));
            let has_cursor = decorated.get("next_cursor").is_some();
            assert_eq!(
                has_cursor,
                condition != Condition::A,
                "condition {} handle visibility is wrong",
                condition.label()
            );
        }
    }

    #[test]
    fn guidance_lands_in_exactly_one_channel_per_condition() {
        let cases = [
            (Condition::A, false, false),
            (Condition::B, false, false),
            (Condition::C, true, false),
            (Condition::D, false, true),
            (Condition::E, false, false),
        ];
        for (condition, expect_prose, expect_typed) in cases {
            let decorated = condition.decorate(&data(), Some(&handles()), Some(&guidance()));
            assert_eq!(
                decorated.get("next").is_some(),
                expect_prose,
                "condition {} prose channel",
                condition.label()
            );
            assert_eq!(
                decorated.get("guidance").is_some(),
                expect_typed,
                "condition {} typed channel",
                condition.label()
            );
        }
    }

    #[test]
    fn only_e_changes_the_system_prompt() {
        let base = "You are answering a question using the provided tools.";
        let standing = [guidance()];
        for condition in Condition::ALL {
            let prompt = condition.system_prompt(base, &standing);
            if condition == Condition::E {
                assert_ne!(prompt, base, "E must install standing clauses");
                assert!(prompt.contains("list_records"), "{prompt}");
                assert!(
                    !prompt.contains("c2"),
                    "a static prompt cannot carry turn-1 state: {prompt}"
                );
            } else {
                assert_eq!(
                    prompt,
                    base,
                    "condition {} must share A's system prompt",
                    condition.label()
                );
            }
        }
    }

    #[test]
    fn e_with_no_standing_guidance_is_just_the_base_prompt() {
        let base = "base";
        assert_eq!(Condition::E.system_prompt(base, &[]), base);
    }

    #[test]
    fn labels_round_trip() {
        for condition in Condition::ALL {
            assert_eq!(Condition::from_label(condition.label()), Some(condition));
        }
        assert_eq!(Condition::from_label("d"), Some(Condition::D));
        assert_eq!(Condition::from_label("Z"), None);
    }
}
