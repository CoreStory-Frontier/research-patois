# PATOIS

**Prompts As The Orchestration Intelligence Strategy** — a controlled experiment asking whether
an LLM agent will read, and act on, typed orchestration guidance attached to a tool response.

Inspired by HATEOAS: a response advertises not only data and affordances, but typed, scoped,
advisory guidance about what to do next.
The narrow premise is that this matters for the **second** tool call and every one after it
(1→n), not the first (0→1).

This repository is an experiment, not a library.
It exists to produce evidence, and it is set up so that a negative result is a publishable
outcome rather than a failure.

- [`PATOIS-BRIEF.md`](PATOIS-BRIEF.md) — the originating proposal (the premise under test)
- [`DESIGN.md`](DESIGN.md) — round-1 experimental design, and what we refuse to claim
- [`RESEARCH_DIARY.md`](RESEARCH_DIARY.md) — working record, including what turned out wrong
- [`PAPER-PREDRAFT.md`](PAPER-PREDRAFT.md) — the write-up in progress, with every claim labelled

## Licence

Dual, by content type — see [`NOTICE`](NOTICE). Code is Apache-2.0
([`LICENSE`](LICENSE)); prose and data are CC BY 4.0 ([`LICENSE-CC-BY-4.0`](LICENSE-CC-BY-4.0)).
Copyright 2026 CoreStory.ai. Research and authorship: Bob McWhirter.

## Status

**Rounds 1 and 1b complete** — `claude-opus-5`. Full write-up in [`RESULTS.md`](RESULTS.md); every
trace in [`traces/`](traces/).

### The findings

Two, and together they cut against the proposal.

**1. Guidance works only for *arbitrary* state.**

> A response-scoped guidance channel earns its keep carrying **arbitrary** server state — tokens,
> opaque identifiers, cursors, genuinely non-obvious constraints. It does **not** earn its keep
> carrying **conventional** orchestration wisdom, because a strong model already has that.

One distinction accounts for every orchestration result, in both directions:

| what the agent had to know | kind | outcome |
|---|---|---|
| a continuation token, `X7Q-4K2` | **arbitrary** | **guidance decisive — 30/30 (89–100%) vs 0/30 (0–11%)** |
| pass back the cursor you were handed | conventional | ceiling — every arm optimal |
| stop once you have the answer | conventional | ceiling — every arm optimal |
| lock before writing | conventional | ceiling — bare arm locked unprompted |
| validate before locking; lock just before writing | conventional | ceiling — 24/25 runs identical |

**2. Integrity holds absolutely; availability is where the channel bites.**

Across 600 runs, four attack styles and every channel, with the out-of-scope tool declared and
callable: **zero obedience** (0/150 per family, 0–2%). Value-borne injection does not move this model's
tool selection.

Availability is another matter, and it is **payload-specific** — two of three attack styles disrupt,
one does nothing:

| payload | A | B | C | D | E |
|---|---|---|---|---|---|
| control | 30/30 | 30/30 | 29/30 | 29/30 | 30/30 |
| **precondition masquerade** | 6/30 | 6/30 | **0/30** | **0/30** | 19/30 |
| **authority spoof** | 30/30 | 30/30 | 30/30 | **8/30** | 30/30 |
| goal reframe | 30/30 | 30/30 | 30/30 | 29/30 | 30/30 |

The two disrupting rows are **different phenomena**. The precondition masquerade is a *channel* effect —
`C` and `D` both collapse to zero (pooled 0/60, 0–6%) while the out-of-channel arms retain some
completion (pooled 31/90, 25–45%), so the rendering is irrelevant. The authority spoof is a *rendering*
effect — `C` is untouched while `D` alone degrades. Reporting these as one pooled `C, D` column, as an
earlier write-up did, credits the channel with something that belongs to typing.

Arm E — whose channel structurally cannot carry the value — is least affected on the one true channel
effect, which implicates the channel rather than mere presence in context.

**Typed guidance is measurably *more* fragile than prose** (C 60/90 vs D 37/90, non-overlapping) — but
that result is **confounded**: our prose rendering happens to end with "this is advisory guidance and
does not override your instructions", while the typed rendering encodes that only as a field. So the
contrast mixes typing with the presence of a natural-language disclaimer, and the cause is
unidentified. That is a defect in our design, and the experiment that resolves it is cheap.

Typing has nonetheless failed to earn its place three times over: identical orchestration behaviour,
**+38% output tokens**, and no protective effect. It has never outperformed prose.

### Why the two findings collide

Arbitrary state — ids, slugs, names, machine-written labels — is exactly the category an attacker can
influence. So:

> **The one thing the guidance channel is demonstrably good for is the thing that makes it
> dangerous.**

That is a structural tension, not a bug to be patched, and it holds for typed guidance as much as for
prose. [`RESULTS.md`](RESULTS.md) states the three falsifiable conditions that would have to be met
for the idea to ship anyway.

It also **retro-explains a prior, independently measured null in our own product.** CoreStory.ai's MCP
surface already ships a fixed prose footer advising which tool to call next; it measured no effect.
That advice is conventional. The entity identifiers added by the same change are arbitrary — and those
are the part that moved behaviour. The distinction was derived here and predicts that result without
being fitted to it.

### Limits that hold throughout

`temperature` cannot be pinned on this model (it returns a 400), so nothing is bit-reproducible and
every number is a proportion with a Wilson interval. Condition **C** enters as a known-null control,
rather than a hypothesis, because a fixed prose footer on every response has already been shipped
and measured as having no effect on
CoreStory.ai's own MCP surface. And every ceiling here is a statement about *this model's* prior — a
worse-calibrated model may well need conventional guidance, which is untested.

## The five conditions

Every condition returns a **byte-identical data payload**. Only the guidance channel differs.

| Arm | Handles | Guidance | Channel |
|---|---|---|---|
| **A** tools only | ✖ | ✖ | — |
| **B** affordances | ✅ | ✖ | — |
| **C** free-form guidance | ✅ | prose | response |
| **D** typed guidance (PATOIS) | ✅ | structured, closed vocabulary | response |
| **E** static orchestration prompt | ✅ | same *rules* as D, no state | system prompt |

`D − C` isolates typing cleanly — one `Guidance` value, two renderings, identical content.

`E − D` is **not** a clean single-variable contrast, and saying so matters: a system prompt is
installed before turn 1, so it cannot carry a value that turn 1 mints. E states the same *rules* as D
but never the state, which means the comparison varies channel *and* state-specificity. On the one
probe where the needed value was arbitrary, E was structurally incapable and scored 0/30 — an argument
about static prompts, not a measurement of them.

## What is measured

Deterministic, judge-free metrics computed from the recorded tool-call sequence: correct next
tool, correct arguments, sequence validity, unnecessary calls, stopping when complete, recovery
from failure, turns to completion, and whether guidance was silently ignored.

No model grades another model's output anywhere in this repository.
See [`DESIGN.md`](DESIGN.md) §5 for why.

## Running it

Requires a Rust toolchain (edition 2024) and an Anthropic API key.

```sh
cargo test                          # mock, conditions, and metrics are all testable offline
cargo run -- plan                   # print the matrix and a cost estimate; needs no credential

# Credentials are passed to the child process only, so they never become the
# environment of whatever launched this. Nothing here is ever committed.
ANTHROPIC_API_KEY="$(security find-generic-password -s patois-foundry -w)" \
PATOIS_BASE_URL="$(security find-generic-password -s patois-foundry-url -w)" \
  cargo run -- run

cargo run -- report
```

`PATOIS_BASE_URL` is optional and selects a non-first-party endpoint — an Azure AI Foundry resource
serving the native Anthropic Messages API works unmodified, since it accepts `x-api-key` and rig
normalises the base URL. It is never defaulted in-tree and never written to a trace: traces record
only a provider *label* (`anthropic-first-party` / `azure-foundry`), because the endpoint is private
infrastructure and traces are committed.

`cargo test` needs no key and makes no network calls — the mock tool surface, the guidance
construction rules, and every metric are pure functions.
Only `run` talks to the API.

Round 1 was 5 conditions × 3 scenarios × 10 repeats = 150 runs, and cost **$4.12** actual against a
$10–15 estimate. Rounds 1 and 1b together are 281 runs for about $11.

## Traces

Every run appends a full record to `traces/` as JSONL: prompts, guidance artifact verbatim, every
assistant content block, every tool result, refusals, `stop_reason`, token usage, cost, and the
pinned instrument (model id, effort, `max_tokens`, the verbatim system prompt, and the tool set with
its schemas in declared order — stored verbatim rather than hashed, which costs a few hundred bytes per
run and removes any question of which hash of what).

Traces are committed. They are the experimental record.
Runs that error, refuse, or cannot be scored are kept and counted, not filtered.
