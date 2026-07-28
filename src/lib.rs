//! PATOIS — a controlled experiment asking whether an LLM agent reads, and acts on, typed
//! orchestration guidance attached to a tool response.
//!
//! The experiment holds the data payload of every tool response constant and varies only the
//! *guidance channel* across five conditions (see [`conditions`]).
//! Everything except the live model call is a pure function and is tested offline.
//!
//! See `DESIGN.md` for the round-1 design and `PATOIS-BRIEF.md` for the premise under test.

#![warn(missing_docs)]

pub mod conditions;
pub mod guidance;
pub mod harness;
pub mod metrics;
pub mod mock;
pub mod trace;
