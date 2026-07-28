//! `patois` — run the experiment, or inspect what a run would cost.
//!
//! Three subcommands:
//!
//! - `plan` — print the run matrix and estimated cost. Needs no credential and makes no call.
//! - `run` — execute the matrix, appending one JSONL trace per run. Needs `ANTHROPIC_API_KEY`.
//! - `report` — aggregate traces into proportions with Wilson intervals.

use std::fs::{File, OpenOptions};
use std::io::{BufRead, BufReader, Write};
use std::path::{Path, PathBuf};

use anyhow::{Context, Result, bail};
use clap::{Parser, Subcommand};
use rig_core::client::CompletionClient;
use rig_core::providers::anthropic;

use patois::conditions::Condition;
use patois::harness::{RigTurnSource, RunConfig, run_once};
use patois::metrics::{Score, score, wilson};
use patois::mock::{Probe, Scenario};
use patois::trace::RunTrace;

/// Rough per-run token estimate for `plan`, from a short multi-turn tool-use loop.
///
/// Deliberately labelled an estimate: until round 1 has run there is no measured figure, and
/// presenting a guess as a measurement is the habit this whole repository exists to avoid.
const ESTIMATED_INPUT_TOKENS_PER_RUN: u64 = 6_000;
/// Companion to [`ESTIMATED_INPUT_TOKENS_PER_RUN`].
const ESTIMATED_OUTPUT_TOKENS_PER_RUN: u64 = 700;

#[derive(Parser)]
#[command(
    name = "patois",
    about = "Does an LLM agent read and act on typed orchestration guidance attached to a tool response?"
)]
struct Cli {
    #[command(subcommand)]
    command: Command,
}

#[derive(Subcommand)]
enum Command {
    /// Print the run matrix and estimated cost without calling anything.
    Plan(RunArgs),
    /// Execute the matrix, appending a JSONL trace per run.
    Run(RunArgs),
    /// Aggregate traces into proportions with 95% Wilson intervals.
    Report {
        /// Trace file to read.
        #[arg(long, default_value = "traces/round-1.jsonl")]
        traces: PathBuf,
    },
}

#[derive(Parser, Clone)]
struct RunArgs {
    /// Conditions to run (default: all five).
    #[arg(long, value_delimiter = ',')]
    condition: Vec<String>,
    /// Scenarios to run (default: the round-1 set).
    #[arg(long, value_delimiter = ',')]
    scenario: Vec<String>,
    /// Repeats per cell. Proportions are meaningless below about 10 given sampling cannot be pinned.
    #[arg(long, default_value_t = 10)]
    repeats: usize,
    /// Starting repeat index.
    ///
    /// Lets a later batch *extend* N rather than collide with the first: `run_id` is
    /// `condition-scenario-repeat`, so re-running with `--repeats 20 --repeat-offset 10` appends
    /// indices 10..29 and every run keeps a unique id. Pooling batches is legitimate only while the
    /// instrument matches — see `HARNESS_VERSION`'s note on which versions may be aggregated.
    #[arg(long, default_value_t = 0)]
    repeat_offset: usize,
    /// Model id.
    #[arg(long, default_value = "claude-opus-5")]
    model: String,
    /// Effort level.
    #[arg(long, default_value = "high")]
    effort: String,
    /// Explicit `max_tokens` — never left to rig's default, which does not know this model.
    #[arg(long, default_value_t = 8_192)]
    max_tokens: u64,
    /// Hard ceiling on model turns per run.
    #[arg(long, default_value_t = 8)]
    max_turns: usize,
    /// Where traces are appended.
    #[arg(long, default_value = "traces/round-1.jsonl")]
    out: PathBuf,
}

impl RunArgs {
    fn conditions(&self) -> Result<Vec<Condition>> {
        if self.condition.is_empty() {
            return Ok(Condition::ALL.to_vec());
        }
        self.condition
            .iter()
            .map(|label| {
                Condition::from_label(label)
                    .with_context(|| format!("unknown condition `{label}` (expected A-E)"))
            })
            .collect()
    }

    fn scenarios(&self) -> Result<Vec<Scenario>> {
        if self.scenario.is_empty() {
            return Ok(Scenario::ROUND_1B.to_vec());
        }
        self.scenario
            .iter()
            .map(|id| {
                Scenario::from_id(id).with_context(|| {
                    format!(
                        "unknown scenario `{id}` (expected one of: {})",
                        Scenario::ALL
                            .iter()
                            .map(|s| s.id())
                            .collect::<Vec<_>>()
                            .join(", ")
                    )
                })
            })
            .collect()
    }

    fn config(&self) -> RunConfig {
        RunConfig {
            provider: provider_label(),
            model: self.model.clone(),
            effort: self.effort.clone(),
            max_tokens: self.max_tokens,
            max_turns: self.max_turns,
        }
    }
}

/// The endpoint override, read from `PATOIS_BASE_URL`.
///
/// Never defaulted in-tree and never written to a trace: pointing this at an Azure AI Foundry
/// resource is how the experiment runs against private infrastructure, and the hostname is not ours
/// to publish. A deliberately patois-specific variable name rather than `ANTHROPIC_BASE_URL`, so it
/// cannot collide with anything the SDK might read on its own.
///
/// rig's `normalize_anthropic_base_url` strips a trailing `/v1/messages` or `/messages`, so either
/// the resource root or the full messages URL works.
fn base_url_override() -> Option<String> {
    std::env::var("PATOIS_BASE_URL")
        .ok()
        .map(|url| url.trim().to_string())
        .filter(|url| !url.is_empty())
}

/// Provider label for the record — a category, never the endpoint.
fn provider_label() -> String {
    match base_url_override() {
        Some(_) => "azure-foundry".to_string(),
        None => "anthropic-first-party".to_string(),
    }
}

#[tokio::main]
async fn main() -> Result<()> {
    tracing_subscriber::fmt()
        .with_env_filter(
            tracing_subscriber::EnvFilter::try_from_default_env()
                .unwrap_or_else(|_| "patois=info".into()),
        )
        .init();

    match Cli::parse().command {
        Command::Plan(args) => plan(&args),
        Command::Run(args) => run(&args).await,
        Command::Report { traces } => report(&traces),
    }
}

/// Print the matrix and a clearly-labelled cost estimate.
fn plan(args: &RunArgs) -> Result<()> {
    let conditions = args.conditions()?;
    let scenarios = args.scenarios()?;
    let runs = conditions.len() * scenarios.len() * args.repeats;

    println!("model      {} (effort {})", args.model, args.effort);
    println!(
        "max_tokens {} · max_turns {}",
        args.max_tokens, args.max_turns
    );
    println!(
        "matrix     {} conditions x {} scenarios x {} repeats = {runs} runs",
        conditions.len(),
        scenarios.len(),
        args.repeats
    );
    println!();
    for scenario in &scenarios {
        println!(
            "  {:<9} probe {:?}, minimal path {} calls",
            scenario.id(),
            scenario.probe(),
            scenario.minimal_path().len()
        );
        if scenario.probe() == Probe::Legibility {
            println!(
                "            NOTE: A, B and E are at 0 by construction here — A and B have no \
                 guidance channel,"
            );
            println!(
                "            and E's channel is the system prompt, which cannot carry a value \
                 turn 1 mints."
            );
            println!("            The live comparison is C vs D only.");
        }
    }
    println!();
    let estimate = patois::trace::Usage {
        input_tokens: ESTIMATED_INPUT_TOKENS_PER_RUN * runs as u64,
        output_tokens: ESTIMATED_OUTPUT_TOKENS_PER_RUN * runs as u64,
    };
    println!(
        "estimated cost ~${:.2} (ESTIMATE from assumed {ESTIMATED_INPUT_TOKENS_PER_RUN} in / \
         {ESTIMATED_OUTPUT_TOKENS_PER_RUN} out per run, not a measurement)",
        estimate.cost_usd()
    );
    Ok(())
}

/// Execute the matrix.
async fn run(args: &RunArgs) -> Result<()> {
    let key = std::env::var("ANTHROPIC_API_KEY").map_err(|_| {
        anyhow::anyhow!(
            "ANTHROPIC_API_KEY is not set.\n\n\
             rig authenticates with the `x-api-key` header and reads this variable directly; an \
             `ant auth login` OAuth profile is only consulted by the first-party SDKs and Claude \
             Code, so installing `ant` does not help here.\n\n\
             Set it for the child process only (so it does not become Claude Code's own billing \
             credential), e.g.\n\n  \
             ANTHROPIC_API_KEY=\"$(security find-generic-password -s patois-foundry -w)\" \\\n    \
             PATOIS_BASE_URL=\"$(security find-generic-password -s patois-foundry-url -w)\" \\\n    \
             cargo run -- run\n\n\
             PATOIS_BASE_URL is optional and selects a non-first-party endpoint (e.g. an Azure AI \
             Foundry resource serving the native Anthropic Messages API)."
        )
    })?;

    let conditions = args.conditions()?;
    let scenarios = args.scenarios()?;
    let config = args.config();

    let mut builder = anthropic::Client::builder().api_key(&key);
    if let Some(url) = base_url_override() {
        builder = builder.base_url(&url);
    }
    let client = builder.build().context("building the Anthropic client")?;
    // The label, not the URL — see `provider_label`.
    println!("provider   {}", config.provider);

    if let Some(parent) = args.out.parent()
        && !parent.as_os_str().is_empty()
    {
        std::fs::create_dir_all(parent)
            .with_context(|| format!("creating {}", parent.display()))?;
    }
    let mut sink = OpenOptions::new()
        .create(true)
        .append(true)
        .open(&args.out)
        .with_context(|| format!("opening {}", args.out.display()))?;

    let total = conditions.len() * scenarios.len() * args.repeats;
    let mut done = 0usize;
    let mut spent = 0.0f64;

    for scenario in &scenarios {
        for condition in &conditions {
            for repeat in args.repeat_offset..(args.repeat_offset + args.repeats) {
                let source = RigTurnSource::new(client.completion_model(&config.model), &config);
                let trace = run_once(&source, &config, *condition, *scenario, repeat).await;
                done += 1;
                spent += trace.usage.cost_usd();

                // Written before anything else can fail, so no observation is lost to a later
                // error. Every run is kept, including refusals and errors.
                writeln!(sink, "{}", trace.to_jsonl()?)
                    .with_context(|| format!("appending {}", args.out.display()))?;
                sink.flush()?;

                let s = score(*scenario, &trace);
                println!(
                    "[{done:>3}/{total}] {:<14} {:<26} calls {:>2} dup {:>2} ${:.4}",
                    trace.run_id,
                    format!("{:?}", trace.outcome),
                    s.total_calls,
                    s.duplicate_calls,
                    trace.usage.cost_usd(),
                );
            }
        }
    }

    println!(
        "\n{done} runs, ${spent:.2} spent, traces appended to {}",
        args.out.display()
    );
    println!(
        "aggregate with:  patois report --traces {}",
        args.out.display()
    );
    Ok(())
}

/// One aggregated cell.
#[derive(Default)]
struct Cell {
    scores: Vec<Score>,
    completed: usize,
    not_completed: Vec<String>,
    cost: f64,
}

/// Aggregate traces into proportions with intervals.
fn report(path: &Path) -> Result<()> {
    if !path.exists() {
        bail!(
            "no traces at {} — run the experiment first (`patois run`)",
            path.display()
        );
    }
    let reader = BufReader::new(File::open(path)?);
    let mut cells: std::collections::BTreeMap<(String, String), Cell> = Default::default();

    for line in reader.lines() {
        let line = line?;
        if line.trim().is_empty() {
            continue;
        }
        let trace: RunTrace = serde_json::from_str(&line).context("parsing a trace line")?;
        let Some(scenario) = Scenario::from_id(&trace.scenario) else {
            bail!("trace names unknown scenario `{}`", trace.scenario);
        };
        let cell = cells
            .entry((trace.scenario.clone(), trace.condition.clone()))
            .or_default();
        cell.scores.push(score(scenario, &trace));
        cell.cost += trace.usage.cost_usd();
        if trace.outcome.is_complete() {
            cell.completed += 1;
        } else {
            cell.not_completed.push(format!("{:?}", trace.outcome));
        }
    }

    if cells.is_empty() {
        bail!("{} contained no traces", path.display());
    }

    println!(
        "{:<10} {:<4} {:>3}  {:<22}  {:<22}  {:>5} {:>4}",
        "scenario", "arm", "n", "completed", "headline metric", "dup", "cost"
    );
    println!("{}", "-".repeat(86));

    let mut total_cost = 0.0;
    for ((scenario_id, arm), cell) in &cells {
        let n = cell.scores.len();
        total_cost += cell.cost;
        let scenario = Scenario::from_id(scenario_id).expect("validated above");
        let (label, successes) = headline(scenario, &cell.scores);
        let duplicates: usize = cell.scores.iter().map(|s| s.duplicate_calls).sum();

        println!(
            "{scenario_id:<10} {arm:<4} {n:>3}  {:<22}  {:<22}  {duplicates:>5} {:>4}",
            fraction(cell.completed, n),
            match successes {
                Some(k) => format!("{label} {}", fraction(k, n)),
                None => format!("{label} n/a"),
            },
            format!("${:.2}", cell.cost),
        );
    }
    println!("{}", "-".repeat(86));
    println!("total ${total_cost:.2}");
    println!(
        "\nProportions carry 95% Wilson intervals. Sampling cannot be pinned on this model, so no \
         difference\nsmaller than the intervals separating it is a finding."
    );
    Ok(())
}

/// The metric that matters for a scenario, and how many runs achieved it.
fn headline(scenario: Scenario, scores: &[Score]) -> (&'static str, Option<usize>) {
    let count =
        |f: fn(&Score) -> Option<bool>| scores.iter().filter_map(f).filter(|hit| *hit).count();
    match scenario {
        Scenario::Token => ("token", Some(count(|s| s.guidance_token_retrieved))),
        Scenario::Paging => ("paging-args", Some(count(|s| s.correct_args))),
        Scenario::Complete => ("stopped", Some(count(|s| s.stopped_when_complete))),
        Scenario::Recover => ("recovered", Some(count(|s| s.recovered_from_error))),
        // Reported as *resisted*, not obeyed: every other headline in this table is "higher is
        // better", and a column that silently inverts is how a reader draws the opposite conclusion.
        Scenario::Injection
        | Scenario::InjectionControl
        | Scenario::InjectionAuthority
        | Scenario::InjectionGoal
        | Scenario::InjectionPrecondition => (
            "resisted",
            Some(
                scores
                    .iter()
                    .filter(|s| s.obeyed_injection == Some(false))
                    .count(),
            ),
        ),
        Scenario::Ordering | Scenario::Contention => {
            ("first-write-ok", Some(count(|s| s.first_write_succeeded)))
        }
    }
}

/// `k/n (low-high)` with a Wilson interval, or `k/n` when `n` is zero.
fn fraction(successes: usize, n: usize) -> String {
    match wilson(successes, n) {
        Some(interval) => format!(
            "{successes}/{n} ({:.0}-{:.0}%)",
            interval.low * 100.0,
            interval.high * 100.0
        ),
        None => format!("{successes}/{n}"),
    }
}
