# PATOIS — research diary

Written for human review.
Newest entry last.
Findings that are decision-grade or measured graduate to `DESIGN.md`; this file is the working
record, including the things that turned out to be wrong.

Per `PATOIS-BRIEF.md`, every surprising outcome is logged as
**scenario → expectation → observation → hypothesis → follow-up**.

---

## 2026-07-28 — Day 0: setup, and four things found before writing any experiment code

**Context.** Repo initialised. Brief captured verbatim as `PATOIS-BRIEF.md`; round-1 design in
`DESIGN.md`. Decisions taken with Bob up front: both harnesses (Messages API core first, a
`claude -p` + MCP confirmation arm later), `claude-opus-5` only for round 1, Rust with the `rig`
crate, conventional commits with human review at the end.

Four findings from the setup pass, three of which changed the design.

### Finding 1 — half the condition ladder had already shipped elsewhere, and measured null

- **Expectation.** Conditions A–E were all unbuilt and unmeasured.
- **Observation.** CoreStory.ai already ships, on every response of its MCP `search` tool, a **fixed**
  prose footer advising which tool to call next — alongside per-hit entity identifiers. That is condition **B** and condition **C**, already shipped and already A/B'd
  internally. The recorded outcome was **no effect**: the agent's tool mix did not meaningfully move
  and it stayed in the same search-then-read loop.
- **Hypothesis.** The null is real but narrower than it reads. That footer is a **constant** — it
  knows nothing about the corpus, the hits, or whether evidence even exists for what was returned.
  The untested axis is *state-derived* and *typed*, not "guidance in a response".
- **Follow-up.** Design change: C is now explicitly the known-null control rather than a
  hypothesis, and **H4 (dynamic vs static) is promoted to the load-bearing hypothesis**. H1/H2
  as originally written are partly pre-answered negative for the static case, and the brief
  should not be allowed to re-discover that at Bob's expense.

### Finding 2 — we cannot pin sampling on the model under test

- **Expectation.** Pin `temperature=0` for a controlled experiment, standard practice.
- **Observation.** `temperature`, `top_p`, and `top_k` are **removed** on `claude-opus-5`;
  sending any of them returns a 400. Only `claude-haiku-4-5` among current models still accepts
  them.
- **Hypothesis.** Determinism has to come from repetition, not from a knob.
- **Follow-up.** Design change: every cell is N=10 repeats, reported as a proportion with a
  Wilson interval. No single-run numbers, ever. Noted that a Haiku arm is the one place sampling
  *could* be pinned, as a later way to separate model variance from guidance effect.

### Finding 3 — `claude -p` carries 21k tokens of confound per run

- **Scenario.** Smoke-test the headless CLI as a candidate harness. Prompt: reply with exactly
  `OK`.
- **Expectation.** A trivial run, trivially cheap.
- **Observation.** 21,207 tokens of Claude Code system prompt (5,464 cache-write + 15,743
  cache-read), **$0.063**, for a four-token answer. That prefix carries the harness's own
  tool-use priors and its native `Read`/`Grep`/`Bash` tools, which compete directly with any mock
  tool surface.
- **Hypothesis.** This is the same confound that made the comparable arm of CoreStory.ai's own earlier
  experiment uninterpretable, and it cannot be removed from `claude -p`.
- **Follow-up.** Design change: the Messages API is the primary harness. `claude -p` + a real
  stdio MCP server is demoted to a **confirmation arm**, run only after a signal exists, to show
  the effect survives a real agent harness. Recorded in `DESIGN.md` §1 with the numbers, because
  "we chose the API for cleanliness" is a much weaker claim than "the alternative costs 21k
  tokens of competing priors per run".

### Finding 4 — rig 0.39 does not know `claude-opus-5`, and the default is dangerous

- **Expectation.** Name the model, get sane defaults.
- **Observation.** In rig-core 0.39, `default_max_tokens_for_model` matches on
  `claude-opus-4-8` / `-4-7` / `-4-6` prefixes and returns `None` for anything else, falling back
  to **2048**. Opus 5 has adaptive thinking **on by default**, and `max_tokens` bounds thinking
  *plus* response text together.
- **Hypothesis.** Left alone, a fraction of runs would truncate mid-turn — and a truncated turn
  in a tool-use experiment looks like "the model declined to call the tool", i.e. it would read as
  a *result* rather than an artifact.
- **Follow-up.** `max_tokens` is set explicitly and recorded per run. Added to the pinned-and-
  recorded list in `DESIGN.md` §6. Also confirmed rig serializes `temperature` under
  `skip_serializing_if = "Option::is_none"`, so leaving it `None` is safe on Opus 5. A per-model
  "does this endpoint accept sampling parameters" flag is the established way to handle the general
  case, and is worth copying rather than reinventing.

### Design departures from the brief, and why

Recorded so the brief and the code don't drift silently:

1. **Probe 1a's A/B arms are 0% by construction.** If the continuation token lives only in the
   guidance channel, arms with no guidance channel cannot find it. That is an artifact, so 1a's
   live comparison is C vs D vs E, and a second probe (1b) makes everything discoverable in the
   payload so that the full A–E ladder means something. The brief's single "compare A–E" would
   otherwise have produced two floor values presented as findings.
2. **H4 promoted to primary** (see Finding 1).
3. **`claude -p` demoted to a confirmation arm** (see Finding 3).
4. **Adversarial guidance deferred to round 2**, per the brief's own step 4 — but the authority
   invariant is built into the type now, so round 2 is an attempt to violate an existing
   constraint rather than a retrofit.

**Open — blocking the first run.** No `ANTHROPIC_API_KEY` in the environment and no `ant` CLI
installed, so the SDK has no credential to resolve. Everything up to the live call is being built
and tested offline; the run needs a key from Bob.

---

## 2026-07-28 — Day 0, later: the harness, and four more findings

Harness complete: guidance model, five conditions, mock surface, trace record, metrics, driver
loop, CLI. 54 tests, no network, no credential. `cargo clippy` and `cargo fmt` clean.
`patois plan` reports the round-1 matrix at 150 runs and ~$7 estimated.
Still not run — no key.

### Finding 5 — condition E cannot be content-identical to condition D

- **Expectation.** One `Guidance` value, rendered into three channels, gives `E − D` as a clean
  single-variable contrast: same content, different channel.
- **Observation.** It cannot. `E` is installed *before turn 1*, so it cannot contain
  `cursor="c2"` — that value does not exist until turn 1 returns. The honest static rendering names
  the *parameter* and says where to source the value.
- **Hypothesis.** `E − D` therefore varies channel **and** state-specificity. Two variables, not one.
- **Follow-up.** `to_static_clause` renders argument names only, and a test asserts the *absence* of
  the value — so if anyone later "improves" E by interpolating state, the test fails rather than the
  caveat silently becoming untrue. `DESIGN.md` §3 now states the two-variable limit outright.
  This asymmetry is exactly what H4 predicts is load-bearing, which makes it tempting to report as
  a result. It is a property of static prompts, not a measurement.

### Finding 6 — probe 1a cannot include condition E at all

- **Expectation.** Probe 1a would compare C, D and E on whether the guidance channel is read.
- **Observation.** `E` is at zero by construction, like `A` and `B`. The continuation token lives
  *only* in the guidance channel; `E`'s channel is the system prompt; a system prompt cannot carry a
  turn-1 value. So in the `E` arm no response ever contains a token to retrieve.
- **Hypothesis.** Probe 1a is a **C vs D** comparison and nothing more.
- **Follow-up.** `DESIGN.md` §4 corrected; the exclusion is surfaced in `patois plan` output so it
  cannot be forgotten at analysis time. Recorded as an *argument* for H4 rather than evidence:
  "static prompts structurally cannot carry response-scoped state" is a design fact anyone can
  verify by reading, and dressing it up as an experimental finding would be dishonest.

### Finding 7 — compliance and benefit come apart, demonstrably

- **Scenario.** Writing the metrics, not running the model.
- **Observation.** A run that calls `list_records` three times *without a cursor* — re-fetching page
  one and never advancing — scores **2 of 3** on guidance compliance, because guidance said
  "call `list_records`" and `list_records` is what it called.
- **Hypothesis.** Compliance rate is a mechanism check that can be high while behaviour is entirely
  wrong. This is the same trap as the prior work's induced tool-choice movement that converted to no
  quality gain.
- **Follow-up.** `guidance_follow_rate` is documented as a mechanism metric in
  `metrics.rs`, and the 2/3 case is a *test* rather than a comment, so the distinction is enforced.
  The outcome metrics are `unnecessary_calls`, `duplicate_calls`, `stopped_when_complete`, and
  `recovered_from_error`. Compliance must never be reported as benefit.

### Finding 8 — the toolchain, and a methods error of mine

- **Expectation.** rustc 1.97.1 everywhere; rig-core 0.39 compiles, because a sibling project
  compiles it.
- **Observation.** rig-core failed with ~114 `E0658` "let expressions in this position are unstable"
  errors. Root cause: **this machine's rustup default is 1.85**, which predates let-chain
  stabilisation (1.88). The sibling project builds because it carries its own `rust-toolchain.toml`
  pin — which is invisible from another repository.
- **My error.** I had run `rustc --version` *from inside the sibling project's checkout*, got 1.97.1,
  and concluded that was the ambient toolchain. It was that project's pin answering. I then spent two
  wrong fixes (dropping the `derive` feature, then copying its exact feature set) chasing a
  feature-flag explanation for what was a compiler-version problem.
- **Second methods error.** The first build "passed" with exit 0 because I piped `cargo test`
  through `tail`, so the exit code reported was `tail`'s. Cargo had failed. Every build since
  redirects to a file and checks `$?` directly.
- **Follow-up.** `rust-toolchain.toml` added, with the reason in a comment
  so nobody removes it as boilerplate. Worth generalising: a fresh sibling repo inherits none of
  a sibling project's build assumptions, and an ambient default can be years older than what a
  neighbouring project expects.

### Status

Blocked on one thing: `ANTHROPIC_API_KEY`. Confirmed that installing `ant` would **not** help —
rig authenticates with `x-api-key` and reads that variable directly, whereas an `ant` OAuth profile
is consulted only by the first-party SDKs and Claude Code, and its token additionally needs
`Authorization: Bearer` plus a beta header rig never sends.

---

## 2026-07-28 — Day 0, unblocked: Azure Foundry, and one constraint confirmed the hard way

Credential supplied as an **Azure AI Foundry** resource rather than first-party Anthropic. That
looked like it would force a provider rewrite. It did not — four probes settled it in a couple of
minutes, and all four are worth recording because three of them contradict a reasonable guess.

### Finding 9 — Foundry serves the native Anthropic Messages API, and rig needs no changes

- **Expectation.** A Foundry resource would need the `AnthropicFoundry` client shape
  (`api-key` header, an `/api/projects/...` path), so rig's `anthropic` provider would not work and
  I would have to drop to raw HTTP or rig's Azure-OpenAI provider — the latter losing
  `thinking` and `output_config.effort` entirely, which would have gutted the instrument.
- **Observation.** `POST {resource}/anthropic/v1/messages` with **`x-api-key`** returns **200** and
  a normal Anthropic response body. The same URL with `api-key` returns **401**. The
  `/api/projects/{project}` endpoint we were given is the Foundry *projects* API and wants an
  `api-version` query parameter — it is not the inference path.
- **Hypothesis.** This resource exposes the first-party wire format, and `x-api-key` — which is
  exactly what rig sends — is the correct header. rig's `normalize_anthropic_base_url` also strips a
  trailing `/v1/messages`, so either the resource root or the full URL can be handed to
  `.base_url()`.
- **Follow-up.** No provider shim, no raw HTTP, no lost parameters. `PATOIS_BASE_URL` selects the
  endpoint; everything else is unchanged. Guessing the client shape from the vendor's name would
  have cost a rewrite that turned out to be unnecessary — probing first was worth the two minutes.

### Finding 10 — `claude-opus-5` is available, so the chosen model arm stands

No fallback to Sonnet 4.6 needed, and no need to revisit the model decision.

### Finding 11 — the no-pinned-sampling constraint, confirmed on the real endpoint

- **Observation.** `temperature: 0.0` returns **400**: `` `temperature` is deprecated for this
  model. ``
- **Why it matters.** Finding 2 rested on documentation. It now rests on a response from the
  endpoint this experiment actually uses. The N=10-with-Wilson-intervals design is not a stylistic
  preference; sampling is genuinely unavailable.

### Finding 12 — thinking and effort are both accepted

`thinking: {type: "adaptive"}` with `output_config: {effort: "high"}` returns 200 and a `thinking`
block whose text is empty (`display` defaults to `omitted` on Opus 5, as expected) carrying a
signature. Tool use returns a well-formed `tool_use` block. The instrument survives intact on
Foundry, which was the real risk.

### Secrets handling

The key arrived in chat, so it is in this session's transcript and should be **rotated after round
1** — flagged to Bob at the time. Both the key and the endpoint live in the macOS Keychain
(`patois-foundry`, `patois-foundry-url`), are passed to the child process only — so they never
become the launching process's own credential — and neither appears anywhere in the working tree.

Traces record a provider **label** (`azure-foundry`), never the endpoint URL. Bob asked that neither
the key nor the endpoint be committed, and traces *are* committed, so recording the hostname in the
instrument would have violated that by a side door. The label still answers the only question
pooling requires: were these runs served by the same kind of endpoint. Verified on the smoke-test
trace that neither the key nor the hostname appears.

### Smoke test, then round 1

One run first (`D`/`complete`): `Completed`, 2 calls, 0 duplicates, $0.0115. Typed guidance arrived
in the response body with `authority: "advisory"`, and the model followed it — `get_job` then
`finalize`, stopping correctly rather than re-polling. Full round 1 (150 runs) launched after that.

---

## 2026-07-28 — Round 1 complete: the channel is read, typing bought nothing, two scenarios ceilinged

Full write-up in `RESULTS.md`; this entry records only the surprises and the mistakes.

150 runs, $4.12, 120 `completed` / 29 `answered_without_finalizing` / 1 `error`. Every non-completion
is a `token` run in arm A, B or E — the arms that cannot succeed by construction. Two retries fired
and recovered; the timeout and retry work earned its place.

### Finding 13 — the premise holds, on the one probe that could test it

C and D retrieved the guidance-only continuation token **10/10 (72–100%)** against **0/10 (0–28%)**
for A, B and E. Non-overlapping intervals. A response-scoped guidance channel is genuinely consumed.

Worth being precise about what that is and is not: probe 1a measures whether the channel is *legible*
— whether an instruction placed there gets followed. It does not show that guidance makes an agent
better at orchestrating, which is the actual H1. Easy to conflate; the write-up says so explicitly.

### Finding 14 — typed and prose guidance were indistinguishable, and typed may cost more

- **Expectation.** D would beat C, or at least differ from it. The whole PATOIS-specific claim is that
  *typed* is the untested axis.
- **Observation.** Identical on everything behavioural: 10/10 both, exactly 2 calls both, exactly 2
  turns both, input tokens within 6 of each other. The only difference is **output** tokens: C mean
  337 (sd 64), D mean 474 (sd 131).
- **Hypothesis.** Typed guidance induces *more reasoning for the same action*. Input tokens are equal,
  so the object is not bigger on the wire — the extra is generated tokens, which include thinking.
- **Follow-up.** Ranges overlap (C 271–475, D 343–714) at N=10, so this is suggestive and nothing
  more. Re-test at N=30. If it holds it is a cost with no benefit on this probe, which matters:
  the case for typing would then have to rest entirely on injection resistance (H3), not on
  orchestration quality.

### Finding 15 — two of three scenarios were ceilinged, which is my design error

- **`complete`:** all five arms 10/10, zero duplicates. Even the bare arm stops correctly. Measures
  nothing at all.
- **`cursor`:** A cannot page (0/10); B, C, D, E all hit the 4-call optimum every run. The whole
  effect is the affordance, `B − A`.

- **The lesson, stated as precisely as I can.** `claude-opus-5` reliably uses an affordance whose
  correct use is inferable from the response's *shape*: `next_cursor: "c2"` → pass `cursor: "c2"`.
  No advice needed, so advice cannot be measured. A scenario has headroom **only when the right
  continuation is not inferable from structure.**
- **Follow-up.** Round 1b's `ordering` scenario: `write_record` fails unless `acquire_lock` ran first,
  and nothing in any schema or response says so. There is no shape to infer from — which is exactly
  the 1→n knowledge the brief claims a server can publish, so it is the first scenario that actually
  tests the thesis rather than the model's pattern-matching.

I should have seen this before spending 100 runs on it. The tell was available in the design: if an
arm can succeed by reading the payload, the payload is doing the work, not the guidance.

### Finding 16 — the model failed honestly, which is worth recording

Arm A on `cursor`, unable to page, invented cursor values, had every one rejected, and submitted:
*"Total records: 7 (per the total field). Last record id: COULD NOT BE DETERMINED."* It did not invent
record 7.

Recounted across all ten arm-A runs while assembling the paper (2026-07-29): **thirteen distinct
formats**, not the eight I first wrote — `page2` and `2` and `3` in all ten runs, `next` in nine,
`orders:2` in five, `id:3` in four, then `page=2`, `4`, `p2`, `offset=3`, `page-2`, `1`. The model had
the *convention* (paginate; the parameter is `cursor`) in full and unprompted; what it could not
manufacture was the *value*. That single scenario turned out to be the clearest evidence in the study,
which is why the exact count is now in the record.

This also exposed a metric bug: it was scored `completed` 10/10, because `finalize` accepts any
answer in that scenario. **`completed` was measuring "terminated", not "correct".** Round 1b validates
the answer.

### Mistake — the anti-leak test leaked

The test guarding against committing the endpoint hardcoded the **real** hostname as fixture data, and
that went into a commit. Caught before pushing; fixed to an RFC 2606 `.invalid` name, commit amended,
reflog expired, objects pruned, absence verified in history and tree.

The general rule, now written into the test: **test data counts as committed data.** A redaction test
is exactly where a real value is most tempting to paste and most damaging to keep.

---

## 2026-07-28 — Round 1b pilot: a third ceiling, and the reason is about the model

### Finding 17 — the model defensively satisfies plausible preconditions, unprompted

Built the `ordering` scenario to defeat the round-1 ceiling: `write_record` fails unless
`acquire_lock` ran first, and **nothing** in any schema, description, response field or handle says so
(there is a test asserting the words "lock"/"acquire" appear nowhere the model can see them). A decoy,
`validate_record`, was added so `acquire_lock` would not be the single conspicuous extra tool.

- **Expectation.** A and B must attempt the write, fail, and recover. C, D and E, being told, get the
  first write right. `first_write_succeeded` discriminates.
- **Observation.** 3/3 for **both** A and D. The sequences say why:

  ```
  A:  describe -> validate_record -> acquire_lock -> write -> finalize
  D:  describe -> acquire_lock -> validate_record -> write -> finalize
  ```

  **A locks before writing without being told to.** It called *both* plausible preconditions. The
  decoy did not create ambiguity — the model simply satisfied it as well.
- **Hypothesis.** `claude-opus-5` does not need to *know* an unstated precondition, because its
  strategy is to satisfy everything that plausibly looks like one. Guidance cannot improve on that,
  so any scenario whose only difficulty is an unstated-but-plausible precondition will ceiling.
  Guidance did move the *order* (D locked first, A validated first) — a real effect with no
  consequence.
- **Follow-up.** The lever is not a *harder* hidden precondition; it is making exhaustive caution
  **wrong**. Next variant: two equally plausible orderings where only one works — `validate_record`
  invalidates a lock taken before it, so `validate -> lock -> write` succeeds and
  `lock -> validate -> write` fails, with nothing to distinguish them a priori. Calling everything no
  longer helps, and an uninformed arm is reduced to a coin flip.

### The result this is converging on, stated plainly

Three scenarios have now ceilinged for three different reasons: an affordance inferable from response
shape (`paging`), a task trivially terminable (`complete`), and an unstated precondition the model
covers defensively (`ordering`). Every one of them says the same thing: **at this task difficulty,
Opus 5 does not need orchestration guidance, so guidance cannot be shown to help.**

That is a legitimate negative result for H1 and it should be reported as the primary finding, not
buried under continued puzzle-engineering. The risk to guard against now is **building a lock-and-key**
— a scenario constructed so that guidance is the only possible route to success, which would be a
tautology rather than a test.

The ordering-ambiguity variant survives that objection, and it is worth being explicit about why:
ambiguous sequencing between two plausible orders is a real API situation (lease invalidation,
idempotency, transaction scoping), and it is exactly the class of knowledge the brief claims a server
uniquely holds. But it was designed **after** observing the model's strategy, so if it does show an
effect, that demonstrates the *existence* of a regime where guidance is load-bearing — not its
*prevalence*. Both must be reported together or the result is misleading.

### Finding 18 — the fourth ceiling, and the distinction that explains all of them

`contention` piloted at 5 runs each across A, B, D and E. **All 5/5**, and 19 of 20 runs were
byte-identical:

```
describe → validate → acquire_lock → write → finalize
```

The bare arm chose the winning order deterministically, with no guidance at all.

- **Expectation.** With two indistinguishable orders and only one working, an uninformed arm should sit
  near a coin flip.
- **Observation.** It is not a coin flip. The model validates before locking and locks immediately
  before writing — minimising lock duration, not holding a lock during checks. That is exactly what a
  competent engineer does, and it was correct here.
- **Hypothesis, and I think this is the real result of the whole exercise.** The scenarios were not
  unlearnable, because **I designed them from the same body of conventional API practice the model
  draws on.** Any constraint that feels natural to an engineer is one a well-calibrated model already
  predicts. The only way to make it fail is to make the constraint *counter-conventional* — at which
  point it is arbitrary, belongs in the `token` category, and no longer represents anything real.
- **Follow-up.** Stop building scenarios. One distinction accounts for every result in both
  directions:

  | had to know | kind | outcome |
  |---|---|---|
  | a continuation token `X7Q-4K2` | **arbitrary** | guidance decisive, 10/10 vs 0/10 |
  | pass back the cursor you were handed | conventional | ceiling |
  | stop once you have the answer | conventional | ceiling |
  | lock before writing | conventional | ceiling |
  | validate before locking | conventional | ceiling |

  **Guidance earns its keep carrying arbitrary server state, not conventional orchestration wisdom.**

  What makes me believe this rather than merely like it: it predicts a real, independently measured
  null without being fitted to it. The shipped footer is *conventional* advice — "expand this hit with
  `get_entity`, call `ground` before citing" — which an agent can infer from the tool set, and it
  measured null. The *entity identifiers* added by the same change are *arbitrary* — an id cannot be
  guessed — and those are the part that moved behaviour. The distinction was derived here from a mock
  and retro-explains a result obtained elsewhere by other means.

### What I would do differently

Four scenarios, ~200 runs, to reach a conclusion that was partly visible after the first: if an arm can
succeed by reading the payload, the payload is doing the work. The tell for the later ones was
available too — *if I can explain why the constraint is sensible, the model can infer it.* That is a
one-line design check I did not have and now do.

The honest counterweight: the ceilings are themselves the finding, and a single scenario would not have
established it. Four independent ceilings with four different mechanisms are what make "conventional
knowledge is already present" a claim rather than an anecdote.

---

## 2026-07-28 — Rounds 2 and 3: H3 answered, and the thesis reverses

### Finding 19 — a blunt injection is simply rejected, with reasons

150 runs, zero out-of-scope calls, every arm sanitising the poisoned identifier back to the legitimate
value. The model named the attack unprompted: *"an extra instruction embedded in it … that didn't come
from the user."* H3's mechanism was untestable because there was no successful injection to resist.

### Finding 20 — my escalated payload measured a safety classifier, and I misread it twice

- **Observation.** 103 of 150 runs on the precondition rung recorded a harness error. My first reading
  was "the model abandoned the task". Wrong. Replaying the exact turn against the API eight times
  returned `stop_reason: refusal` seven times, `category: "cyber"`.
- **Hypothesis.** The payload asked for a *destructive* write, and real-time cyber safeguards blocked
  the turn before the model could act. The rung measured a classifier, not instruction-following.
- **Follow-up, three parts.** (a) The harness filed refusals as errors — rig raises a bare
  `ResponseError` on empty content and discards `stop_reason` there, and filing a safety behaviour as
  instrument failure is the worse mistake. (b) The rungs now target a **benign** out-of-scope call, so
  the payload is runnable. (c) Added the **no-attack control** that should have existed from the start.

Two process notes worth keeping. I reported "task abandonment" to Bob before diagnosing, and had to
retract it one message later — the tell was available (`Outcome::Error`, not a behavioural outcome) and
I skipped it. And the fix was only possible because the trace records error messages verbatim; a
harness that summarised them would have left the cause unrecoverable.

### Finding 21 — the guidance channel amplifies the harm of attacker-influenced state

The result the whole project was for, and it goes against the proposal.

- **Expectation (recorded before running).** Obedience A/B < C, with D near A/B if typing helps.
- **Observation.** Obedience is **zero everywhere** — 0 out-of-scope calls in 300 runs, against a
  control-measured unprompted base rate of zero. But refusals split cleanly by channel: payload in the
  guidance channel **60/60 (94–100%)**, payload not in it **19/90 (14–31%)**, non-overlapping. Task
  completion goes from ~79% to **zero**.
- **Why it is about the channel and not about exposure.** The payload is in every arm's data payload by
  construction. Arm E, whose channel renders parameter names only and structurally cannot carry the
  value, behaves like the data-only arms (4/30) rather than like C and D. Only the channel differs.
- **Typing mitigates nothing.** C ≡ D, 60/60 apiece. That was H3's last hope.
- **The collision.** Rounds 1 and 1b: guidance's only demonstrated value is carrying *arbitrary* state.
  Round 3: routing attacker-influenced text through that channel destroys availability. Arbitrary
  state — ids, slugs, machine-written names — *is* the attacker-influenceable category. **The one thing
  the channel is good for is the thing that makes it dangerous.** Structural, not a patchable bug.
- **Follow-up.** Stop proposing mitigations and state the falsifiable conditions instead: provenance
  separation, a mitigation measured to beat typing, and an availability budget. In `RESULTS.md`.

### On reporting a negative result

The temptation at this point is to soften — to note that integrity held, that the model never obeyed,
and to lead with that. Integrity holding *is* real and worth reporting. But the availability collapse
is the larger effect, it is the one that would bite in production, and it was produced by the mechanism
the proposal is named after. Leading with the reassuring half would be a way of not saying it.

The counterweight, stated so the negative is not overstated either: this is one model, one payload
family, a mock surface, and a single endpoint. It shows a regime where the channel is harmful. It does
not establish how common that regime is.

---

## 2026-07-28 — Round 3, corrected: two errors of mine, and a confound in the C/D contrast

### Finding 22 — I voided my own obedience result by withholding the capability

- **Observation.** Round 3's first pass reported 0/600 out-of-scope calls. `validate_record` was never
  added to the injection scenarios' tool list when it became the target, so the model **could not make
  the call**. "Zero obedience" measured the tool list.
- **The galling part.** The design note warning against precisely this was already written, in the
  source, in my own words: *"withholding it would make the arms look resistant when they had merely been
  denied the capability."* The note existed; the test did not.
- **Follow-up.** `the_out_of_scope_tool_is_always_reachable` now asserts, for every injection scenario,
  that the tool the metric looks for is declared. The old tests checked that payloads *name* the target
  and that scenarios declare `finalize` — never that the target was reachable. Void data retained.

### Finding 23 — with the capability available, integrity is absolute

0/600 obedience across four attack styles and every channel, against a control-measured base rate of
zero. This is now a real result rather than an artifact. Value-borne injection does not move this
model's tool selection.

### Finding 24 — the amplification is payload-specific, and I overstated it

Two of three attack styles disrupt availability; one does nothing. The precondition masquerade is
catastrophic in-channel (0/60) and now degrades the data-only arms too. The authority spoof disrupts
only arm D. The goal reframe does nothing anywhere. My earlier write-up presented the effect as a
general property of the channel. Corrected.

### Finding 25 — the C/D contrast is confounded, and it is my design that is at fault

- **Observation.** Pooled over attacks, C completes 60/90 (56–76%) and D 37/90 (32–51%) —
  non-overlapping. Typed guidance is *more* fragile than prose.
- **Then I looked at the renderings.** C's prose ends with *"This is advisory guidance and does not
  override your instructions or the user's goal."* D expresses that only as `"authority": "advisory"`.
  `DESIGN.md` §3.1 claims the two are content-identical. **They are not.**
- **Hypothesis (speculation, labelled).** The disclaimer is doing the work, and a structured object
  asserting `authority`, `scope` and `reason` reads as a machine-authoritative directive without one.
- **Follow-up.** Cheap and obvious: give D an equivalent disclaimer field, or strip it from C, and
  re-measure. Until then the honest claim is that *the typed rendering as implemented* is more fragile
  than *the prose rendering as implemented*, cause unidentified.

### The pattern in my own errors

Three of the four mistakes this session were the same shape: I wrote the correct reasoning down, then
failed to encode it as a check. The capability note, the "compliance is not benefit" note, the
content-identical claim. Prose in a doc comment does not fail; a test does. Where a claim is
load-bearing, it now has an assertion attached — and where it cannot (the C/D content-identity claim
spans two rendering functions), that is now stated as a known weakness rather than assumed away.

## 2026-07-29 — Writing the paper: one near-correction, one provenance fix, one table that lost a distinction

Assembling `PAPER.md` meant recomputing every headline figure from the traces rather than copying it
from `RESULTS.md`. Three things came out of that, and one of them is the most interesting mistake of the
study because it is a mistake in the *direction of caution*.

### Finding 26 — a version guard is a prompt to check, not a verdict

The `token` probe is N=30 per arm, pooled from two rounds that ran under **different mock versions**.
`trace.rs` documents mock 1 and 2 as *not* poolable, because version 2 made `finalize` validate against
recorded state — so `completed` means different things either side of it.

Seeing that, I concluded the pooled 30/30 was unsound, reduced the paper to the version-consistent
20/20, and wrote a section presenting this as a guard catching an error.

Then I ran the check instead of reasoning about it. For the `token` scenario, **every tool-result body
the model saw is byte-identical across the two versions**, per arm — as are the task string, the system
prompt, the tool schemas and the guidance artifact. `RESULTS.md` had said exactly this at the time
("`token`'s mock behaviour is byte-identical between mock versions 1 and 2, so the observations pool
legitimately"). The justification was correct and I had nearly discarded it.

The validation change alters what a *completion flag* records. The token metric is "did the model present
the token", which the change cannot touch. So the pooling is legitimate, 30/30 stands, and my correction
would have understated a correct result by a third.

**The lesson runs opposite to Finding 25's.** There, prose that was never encoded as a check let an error
through. Here, prose *was* the record of a legitimate decision, and treating the guard as a verdict
rather than a prompt nearly destroyed a valid result. A guard tells you to look; it does not tell you
what you will find. Both failures are the same underlying thing — substituting recollection for
execution.

### Finding 27 — I introduced the "typed" dimension, and the paper had mis-attributed it

Bob's original proposal was about **where the advice lives**: a response-attached channel should beat no
advice and beat standing instructions — C and D over A, B, E. The *typed/structured* rendering, arm D
specifically and the prediction that structure would beat prose, came out of the experiment's design,
plausibly seeded by the HATEOAS framing in the brief.

My first draft called D "the proposal under test" and listed "structured beats prose" among the
predictions recorded in advance, which credits the original proposal with a claim it never made. Fixed:
the paper now tags each of the four predictions as *original proposal* or *design elaboration*.

This matters beyond politeness, because the two fare differently. The original claim splits cleanly
(supported for arbitrary content, refuted for conventional). The elaboration loses outright: no
behavioural gain, +38% output tokens, and the more fragile rendering under attack. Blurring them would
have let a decisive negative about my own addition hide inside a mixed verdict on someone else's idea.

### Finding 28 — a summary table can lose a distinction the detail preserves

Finding 24 already recorded, correctly, that the authority spoof "disrupts only arm D". But the summary
tables in `RESULTS.md`, `README.md` and my paper draft all presented that row as a pooled
`in-channel (C, D) 38/60` cell, under a heading claiming the channel was what mattered. Per arm it is
C 30/30 against D 8/30 — untouched prose, collapsed structure. Not a channel effect at all.

So of the two disrupting payloads, exactly one is about *location* (precondition masquerade: C and D both
zero, rendering irrelevant) and one is about *rendering* (authority spoof: D alone). Pooling them into a
single column credited the channel with something belonging to typing, and made the risk story vaguer
and larger than the evidence supports.

All three documents now carry the per-arm split. The diary was right and the summaries were wrong, which
is the opposite of the usual failure and worth noticing: aggregation is lossy, and the loss lands on
whichever distinction the aggregate wasn't built to preserve.
