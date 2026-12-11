//! Benchmark date metadata extraction across supported tools.

use clap::Parser;
use image_flatify::benchmark::{run_benchmark, BenchmarkOptions, BenchmarkProbe, BenchmarkSummary};
use std::path::PathBuf;
use std::process::ExitCode;

#[derive(Parser, Debug)]
#[command(
    name = "image-flatify-bench",
    version,
    about = "Benchmark date extraction tools over a media corpus"
)]
struct Cli {
    /// Media files or directories to search recursively
    #[arg(required = true, value_name = "INPUT")]
    inputs: Vec<PathBuf>,

    /// Directory in which to write CSV reports
    #[arg(short, long, default_value = "benchmark-results")]
    output: PathBuf,

    /// Number of unreported warm-up rounds
    #[arg(long, default_value_t = 1)]
    warmups: usize,

    /// Number of measured rounds per file and probe
    #[arg(long, default_value_t = 5)]
    rounds: usize,

    /// Comma-separated subset of probes to run
    #[arg(long, value_enum, value_delimiter = ',')]
    probes: Vec<BenchmarkProbe>,

    /// Exit unsuccessfully when a selected probe is unavailable or errors
    #[arg(long)]
    fail_on_probe_error: bool,

    /// Print the exact command (program and arguments) before each probe invocation
    #[arg(short = 'v', long)]
    verbose: bool,
}

fn print_summary(summary: &BenchmarkSummary) {
    println!(
        "Benchmarked {} media file(s) for {} measured round(s)",
        summary.corpus_size, summary.rounds
    );
    println!("Available probes: {}", summary.available_probes.join(", "));
    if !summary.unavailable_probes.is_empty() {
        println!(
            "Unavailable probes: {}",
            summary.unavailable_probes.join(", ")
        );
    }
    println!(
        "Successful results: {}; no-date results: {}; infrastructure errors: {}",
        summary.successful_results, summary.no_date_results, summary.failed_results
    );
    println!(
        "Files with comparable date disagreements: {}",
        summary.disagreement_files
    );
    println!("Raw results: {}", summary.raw_csv.display());
    println!("Aggregates: {}", summary.aggregate_csv.display());
    println!("Agreement: {}", summary.agreement_csv.display());
}

fn main() -> ExitCode {
    let cli = Cli::parse();
    let options = BenchmarkOptions {
        inputs: cli.inputs,
        output_dir: cli.output,
        warmups: cli.warmups,
        rounds: cli.rounds,
        probes: cli.probes,
        fail_on_probe_error: cli.fail_on_probe_error,
        verbose: cli.verbose,
    };
    match run_benchmark(&options) {
        Ok(summary) => {
            print_summary(&summary);
            ExitCode::SUCCESS
        }
        Err(error) => {
            eprintln!("Benchmark failed: {error}");
            ExitCode::FAILURE
        }
    }
}
