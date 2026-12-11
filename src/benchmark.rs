//! Read-only benchmarking for media date extraction methods.

use crate::date::{
    get_date_result_exiftool, get_date_result_filesystem, get_date_result_graphicsmagick,
    get_date_result_mediainfo, get_date_result_with_runner, normalize_extracted_date,
    parse_extracted_date, CommandRunner, DateResult, DateSource, RealCommandRunner,
};
use crate::{get_images, is_media};
use clap::ValueEnum;
use serde_json::Value;
use std::cell::RefCell;
use std::collections::{BTreeSet, HashMap};
use std::ffi::{OsStr, OsString};
use std::fmt;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};
use std::time::Instant;

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, ValueEnum)]
pub enum BenchmarkProbe {
    Mediainfo,
    Exiftool,
    Graphicsmagick,
    Filesystem,
    ImageFlatify,
    Ffprobe,
    Ffmpeg,
}

impl BenchmarkProbe {
    pub const ALL: [Self; 7] = [
        Self::Mediainfo,
        Self::Exiftool,
        Self::Graphicsmagick,
        Self::Filesystem,
        Self::ImageFlatify,
        Self::Ffprobe,
        Self::Ffmpeg,
    ];

    #[must_use]
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Mediainfo => "mediainfo",
            Self::Exiftool => "exiftool",
            Self::Graphicsmagick => "graphicsmagick",
            Self::Filesystem => "filesystem",
            Self::ImageFlatify => "image-flatify",
            Self::Ffprobe => "ffprobe",
            Self::Ffmpeg => "ffmpeg",
        }
    }

    fn program(self) -> Option<&'static str> {
        match self {
            Self::Mediainfo => Some("mediainfo"),
            Self::Exiftool => Some("exiftool"),
            Self::Graphicsmagick => Some("gm"),
            Self::Ffprobe => Some("ffprobe"),
            Self::Ffmpeg => Some("ffmpeg"),
            Self::Filesystem | Self::ImageFlatify => None,
        }
    }

    fn version_args(self) -> &'static [&'static str] {
        match self {
            Self::Mediainfo => &["--Version"],
            Self::Exiftool => &["-ver"],
            Self::Graphicsmagick => &["version"],
            Self::Ffprobe => &["-version"],
            Self::Ffmpeg => &["-version"],
            Self::Filesystem | Self::ImageFlatify => &[],
        }
    }
}

impl fmt::Display for BenchmarkProbe {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(self.as_str())
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BenchmarkOptions {
    pub inputs: Vec<PathBuf>,
    pub output_dir: PathBuf,
    pub warmups: usize,
    pub rounds: usize,
    pub probes: Vec<BenchmarkProbe>,
    pub fail_on_probe_error: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ProbeStatus {
    Success,
    NoDate,
    Error,
    Unavailable,
}

impl ProbeStatus {
    fn as_str(self) -> &'static str {
        match self {
            Self::Success => "success",
            Self::NoDate => "no-date",
            Self::Error => "error",
            Self::Unavailable => "unavailable",
        }
    }
}

#[derive(Debug, Clone)]
struct ProbeOutcome {
    status: ProbeStatus,
    result: Option<DateResult>,
    error: String,
}

impl ProbeOutcome {
    fn success(mut result: DateResult) -> Self {
        result.date = normalize_extracted_date(&result.date);
        Self {
            status: ProbeStatus::Success,
            result: Some(result),
            error: String::new(),
        }
    }

    fn no_date() -> Self {
        Self {
            status: ProbeStatus::NoDate,
            result: None,
            error: String::new(),
        }
    }

    fn error(message: impl Into<String>) -> Self {
        Self {
            status: ProbeStatus::Error,
            result: None,
            error: message.into(),
        }
    }

    fn unavailable(message: impl Into<String>) -> Self {
        Self {
            status: ProbeStatus::Unavailable,
            result: None,
            error: message.into(),
        }
    }
}

#[derive(Debug, Clone)]
struct ProbeAvailability {
    available: bool,
    version: String,
    error: String,
}

#[derive(Debug, Clone)]
struct Measurement {
    file: PathBuf,
    size_bytes: u64,
    probe: BenchmarkProbe,
    version: String,
    round: usize,
    elapsed_ns: u128,
    outcome: ProbeOutcome,
}

#[derive(Debug, Clone, Default)]
pub struct BenchmarkSummary {
    pub corpus_size: usize,
    pub rounds: usize,
    pub available_probes: Vec<String>,
    pub unavailable_probes: Vec<String>,
    pub successful_results: usize,
    pub no_date_results: usize,
    pub failed_results: usize,
    pub disagreement_files: usize,
    pub raw_csv: PathBuf,
    pub aggregate_csv: PathBuf,
    pub agreement_csv: PathBuf,
}

#[derive(Debug, Clone)]
struct AggregateRow {
    scope: &'static str,
    file: PathBuf,
    probe: BenchmarkProbe,
    version: String,
    attempts: usize,
    successes: usize,
    no_dates: usize,
    errors: usize,
    unavailable: usize,
    min_ns: u128,
    median_ns: u128,
    p95_ns: u128,
    max_ns: u128,
    dates: BTreeSet<String>,
    source_tools: BTreeSet<String>,
    source_keys: BTreeSet<String>,
    messages: BTreeSet<String>,
}

#[derive(Debug)]
enum CommandObservation {
    Success,
    ExitFailure(String),
    LaunchFailure(String),
}

struct ObservedRunner {
    observation: RefCell<Option<CommandObservation>>,
}

impl ObservedRunner {
    fn new() -> Self {
        Self {
            observation: RefCell::new(None),
        }
    }

    fn outcome_for_no_result(&self) -> ProbeOutcome {
        match self.observation.replace(None) {
            Some(CommandObservation::ExitFailure(message))
            | Some(CommandObservation::LaunchFailure(message)) => ProbeOutcome::error(message),
            Some(CommandObservation::Success) | None => ProbeOutcome::no_date(),
        }
    }
}

impl CommandRunner for ObservedRunner {
    fn run(&self, program: &str, args: &[&OsStr]) -> std::io::Result<Output> {
        let output = RealCommandRunner.run(program, args);
        let observation = match &output {
            Ok(output) if output.status.success() => CommandObservation::Success,
            Ok(output) => CommandObservation::ExitFailure(format!(
                "{program} exited with {}: {}",
                output.status,
                bounded_message(&String::from_utf8_lossy(&output.stderr))
            )),
            Err(error) => {
                CommandObservation::LaunchFailure(format!("failed to launch {program}: {error}"))
            }
        };
        self.observation.replace(Some(observation));
        output
    }
}

/// Discover and de-duplicate a corpus from files and recursively searched directories.
pub fn collect_corpus(inputs: &[PathBuf]) -> Result<Vec<PathBuf>, String> {
    if inputs.is_empty() {
        return Err("at least one media file or directory is required".to_string());
    }

    let mut files = Vec::new();
    let mut by_canonical_path = HashMap::new();

    for input in inputs {
        if !input.exists() {
            return Err(format!("input does not exist: {}", input.display()));
        }

        if input.is_dir() {
            files.extend(get_images(input, false));
        } else if input.is_file() && is_media(input) {
            files.push(input.clone());
        } else {
            return Err(format!(
                "input is not a supported media file: {}",
                input.display()
            ));
        }
    }

    for path in files {
        let canonical = canonical_corpus_file(&path)?;
        by_canonical_path
            .entry(canonical.clone())
            .or_insert(canonical);
    }

    let mut corpus: Vec<PathBuf> = by_canonical_path.into_values().collect();
    corpus.sort();
    if corpus.is_empty() {
        return Err("no supported media files were found in the provided inputs".to_string());
    }
    Ok(corpus)
}

fn canonical_corpus_file(path: &Path) -> Result<PathBuf, String> {
    fs::canonicalize(path).map_err(|error| format!("cannot resolve {}: {error}", path.display()))
}

/// Run all selected probes and write the three CSV reports.
pub fn run_benchmark(options: &BenchmarkOptions) -> Result<BenchmarkSummary, String> {
    run_benchmark_with(options, detect_probe)
}

fn run_benchmark_with(
    options: &BenchmarkOptions,
    detect: impl Fn(BenchmarkProbe) -> ProbeAvailability,
) -> Result<BenchmarkSummary, String> {
    if options.rounds == 0 {
        return Err("measured rounds must be greater than zero".to_string());
    }

    let corpus = collect_corpus(&options.inputs)?;
    let mut probes = if options.probes.is_empty() {
        BenchmarkProbe::ALL.to_vec()
    } else {
        options.probes.clone()
    };
    let mut seen = std::collections::HashSet::new();
    probes.retain(|probe| seen.insert(*probe));
    fs::create_dir_all(&options.output_dir).map_err(|error| {
        format!(
            "cannot create output directory {}: {error}",
            options.output_dir.display()
        )
    })?;

    let availability: HashMap<BenchmarkProbe, ProbeAvailability> = probes
        .iter()
        .copied()
        .map(|probe| (probe, detect(probe)))
        .collect();

    let mut measurements = Vec::new();
    for (file_index, file) in corpus.iter().enumerate() {
        for warmup in 0..options.warmups {
            for probe in rotated_probes(&probes, warmup + file_index) {
                if availability[&probe].available {
                    let _ = run_probe(probe, file);
                }
            }
        }
    }

    for round_index in 0..options.rounds {
        for (file_index, file) in corpus.iter().enumerate() {
            let size_bytes = file_size(file)?;
            for probe in rotated_probes(&probes, round_index + file_index) {
                let availability = &availability[&probe];
                let (outcome, elapsed_ns) = if availability.available {
                    let started = Instant::now();
                    (run_probe(probe, file), started.elapsed().as_nanos())
                } else {
                    (ProbeOutcome::unavailable(&availability.error), 0)
                };
                measurements.push(Measurement {
                    file: file.clone(),
                    size_bytes,
                    probe,
                    version: availability.version.clone(),
                    round: round_index + 1,
                    elapsed_ns,
                    outcome,
                });
            }
        }
    }

    let mut aggregates = aggregate_measurements(&measurements);
    aggregates.extend(aggregate_corpus_measurements(&measurements));
    let raw_csv = options.output_dir.join("benchmark-raw.csv");
    let aggregate_csv = options.output_dir.join("benchmark-aggregate.csv");
    let agreement_csv = options.output_dir.join("benchmark-agreement.csv");
    write_raw_csv(&raw_csv, &measurements)?;
    write_aggregate_csv(&aggregate_csv, &aggregates)?;
    write_agreement_csv(&agreement_csv, &aggregates, &probes)?;

    let disagreements = disagreement_file_count(&aggregates, &probes);
    let available_probes = probes
        .iter()
        .filter(|probe| availability[probe].available)
        .map(|probe| probe.as_str().to_string())
        .collect();
    let unavailable_probes = probes
        .iter()
        .filter(|probe| !availability[probe].available)
        .map(|probe| probe.as_str().to_string())
        .collect();
    let successful_results = measurements
        .iter()
        .filter(|measurement| measurement.outcome.status == ProbeStatus::Success)
        .count();
    let no_date_results = measurements
        .iter()
        .filter(|measurement| measurement.outcome.status == ProbeStatus::NoDate)
        .count();
    let failed_results = measurements
        .iter()
        .filter(|measurement| is_probe_failure(measurement.outcome.status))
        .count();

    enforce_failure_policy(
        options.fail_on_probe_error,
        failed_results,
        &options.output_dir,
    )?;

    Ok(BenchmarkSummary {
        corpus_size: corpus.len(),
        rounds: options.rounds,
        available_probes,
        unavailable_probes,
        successful_results,
        no_date_results,
        failed_results,
        disagreement_files: disagreements,
        raw_csv,
        aggregate_csv,
        agreement_csv,
    })
}

fn file_size(path: &Path) -> Result<u64, String> {
    fs::metadata(path)
        .map(|metadata| metadata.len())
        .map_err(|error| format!("cannot stat {}: {error}", path.display()))
}

fn is_probe_failure(status: ProbeStatus) -> bool {
    matches!(status, ProbeStatus::Error | ProbeStatus::Unavailable)
}

fn enforce_failure_policy(
    enabled: bool,
    failed_results: usize,
    output_dir: &Path,
) -> Result<(), String> {
    if enabled && failed_results > 0 {
        return Err(format!(
            "benchmark completed with {failed_results} probe error(s); reports were written to {}",
            output_dir.display()
        ));
    }
    Ok(())
}

fn rotated_probes(probes: &[BenchmarkProbe], offset: usize) -> Vec<BenchmarkProbe> {
    if probes.is_empty() {
        return Vec::new();
    }
    let offset = offset % probes.len();
    probes[offset..]
        .iter()
        .chain(&probes[..offset])
        .copied()
        .collect()
}

fn detect_probe(probe: BenchmarkProbe) -> ProbeAvailability {
    let Some(program) = probe.program() else {
        let version = if probe == BenchmarkProbe::Filesystem {
            "filesystem metadata".to_string()
        } else {
            format!("image-flatify {}", env!("CARGO_PKG_VERSION"))
        };
        return ProbeAvailability {
            available: true,
            version,
            error: String::new(),
        };
    };

    detect_external_probe(
        program,
        || which::which(program).is_ok(),
        || Command::new(program).args(probe.version_args()).output(),
    )
}

fn detect_external_probe(
    program: &str,
    is_available: impl FnOnce() -> bool,
    version_output: impl FnOnce() -> std::io::Result<Output>,
) -> ProbeAvailability {
    if !is_available() {
        return ProbeAvailability {
            available: false,
            version: String::new(),
            error: format!("{program} was not found in PATH"),
        };
    }

    let version = version_output()
        .map(format_version_output)
        .unwrap_or_else(|error| format!("version unavailable: {error}"));
    ProbeAvailability {
        available: true,
        version,
        error: String::new(),
    }
}

fn format_version_output(output: Output) -> String {
    let text = if output.stdout.is_empty() {
        String::from_utf8_lossy(&output.stderr)
    } else {
        String::from_utf8_lossy(&output.stdout)
    };
    bounded_message(text.lines().next().unwrap_or_default())
}

fn run_probe(probe: BenchmarkProbe, file: &Path) -> ProbeOutcome {
    let runner = ObservedRunner::new();
    let result = match probe {
        BenchmarkProbe::Mediainfo => get_date_result_mediainfo(file, &runner),
        BenchmarkProbe::Exiftool => get_date_result_exiftool(file, &runner),
        BenchmarkProbe::Graphicsmagick => get_date_result_graphicsmagick(file, &runner),
        BenchmarkProbe::Filesystem => get_date_result_filesystem(file),
        BenchmarkProbe::ImageFlatify => get_date_result_with_runner(file, &runner),
        BenchmarkProbe::Ffprobe => return run_ffprobe(file, &runner),
        BenchmarkProbe::Ffmpeg => return run_ffmpeg(file, &runner),
    };

    result
        .map(ProbeOutcome::success)
        .unwrap_or_else(|| runner.outcome_for_no_result())
}

fn run_ffprobe(file: &Path, runner: &dyn CommandRunner) -> ProbeOutcome {
    let args = ffprobe_args(file);
    let arg_refs: Vec<&OsStr> = args.iter().map(OsString::as_os_str).collect();
    let output = match runner.run("ffprobe", &arg_refs) {
        Ok(output) => output,
        Err(error) => return ProbeOutcome::error(format!("failed to launch ffprobe: {error}")),
    };
    if !output.status.success() {
        return command_exit_error("ffprobe", &output);
    }
    parse_ffprobe_date(&output.stdout)
        .map(ProbeOutcome::success)
        .unwrap_or_else(ProbeOutcome::no_date)
}

fn run_ffmpeg(file: &Path, runner: &dyn CommandRunner) -> ProbeOutcome {
    let args = ffmpeg_args(file);
    let arg_refs: Vec<&OsStr> = args.iter().map(OsString::as_os_str).collect();
    let output = match runner.run("ffmpeg", &arg_refs) {
        Ok(output) => output,
        Err(error) => return ProbeOutcome::error(format!("failed to launch ffmpeg: {error}")),
    };
    if !output.status.success() {
        return command_exit_error("ffmpeg", &output);
    }
    let stdout = String::from_utf8_lossy(&output.stdout);
    parse_ffmpeg_date(&stdout)
        .map(ProbeOutcome::success)
        .unwrap_or_else(ProbeOutcome::no_date)
}

fn command_exit_error(program: &str, output: &Output) -> ProbeOutcome {
    ProbeOutcome::error(format!(
        "{program} exited with {}: {}",
        output.status,
        bounded_message(&String::from_utf8_lossy(&output.stderr))
    ))
}

fn ffprobe_args(file: &Path) -> Vec<OsString> {
    vec![
        OsString::from("-v"),
        OsString::from("error"),
        OsString::from("-show_entries"),
        OsString::from("format_tags:stream_tags"),
        OsString::from("-of"),
        OsString::from("json"),
        file.as_os_str().to_owned(),
    ]
}

fn ffmpeg_args(file: &Path) -> Vec<OsString> {
    vec![
        OsString::from("-hide_banner"),
        OsString::from("-v"),
        OsString::from("error"),
        OsString::from("-i"),
        file.as_os_str().to_owned(),
        OsString::from("-map_metadata"),
        OsString::from("0"),
        OsString::from("-f"),
        OsString::from("ffmetadata"),
        OsString::from("-"),
    ]
}

fn parse_ffprobe_date(stdout: &[u8]) -> Option<DateResult> {
    let value: Value = serde_json::from_slice(stdout).ok()?;
    let mut candidates = Vec::new();
    find_date_values(&value, "format", &mut candidates);
    candidates
        .into_iter()
        .find_map(|(key, value)| date_result_from_raw("ffprobe", &key, &value))
}

fn find_date_values(value: &Value, path: &str, candidates: &mut Vec<(String, String)>) {
    match value {
        Value::Object(object) => {
            for (key, child) in object {
                let child_path = format!("{path}.{key}");
                if is_date_key(key) {
                    if let Some(raw) = child.as_str() {
                        candidates.push((child_path.clone(), raw.to_string()));
                    }
                }
                find_date_values(child, &child_path, candidates);
            }
        }
        Value::Array(values) => {
            for (index, child) in values.iter().enumerate() {
                find_date_values(child, &format!("{path}[{index}]"), candidates);
            }
        }
        _ => {}
    }
}

fn parse_ffmpeg_date(stdout: &str) -> Option<DateResult> {
    let mut section = "format";
    for line in stdout.lines() {
        let line = line.trim();
        if line.starts_with('[') && line.ends_with(']') {
            section = line.trim_start_matches('[').trim_end_matches(']');
            continue;
        }
        if line.is_empty() || line.starts_with(';') || line.starts_with('#') {
            continue;
        }
        let Some((key, value)) = line.split_once('=') else {
            continue;
        };
        if is_date_key(key) {
            let raw = value.trim().replace("\\=", "=");
            if let Some(result) = date_result_from_raw("ffmpeg", &format!("{section}.{key}"), &raw)
            {
                return Some(result);
            }
        }
    }
    None
}

fn date_result_from_raw(tool: &str, key: &str, raw: &str) -> Option<DateResult> {
    parse_extracted_date(raw).map(|date| DateResult {
        date,
        source: DateSource::new(tool, key),
    })
}

fn is_date_key(key: &str) -> bool {
    let key = key.to_ascii_lowercase();
    key == "date"
        || key == "creationdate"
        || key == "creation_time"
        || key == "date_eng"
        || key.ends_with(".creationdate")
        || key.contains("quicktime") && (key.contains("creation") || key.contains("date"))
}

fn aggregate_measurements(measurements: &[Measurement]) -> Vec<AggregateRow> {
    let mut grouped: HashMap<(PathBuf, BenchmarkProbe), Vec<&Measurement>> = HashMap::new();
    for measurement in measurements {
        grouped
            .entry((measurement.file.clone(), measurement.probe))
            .or_default()
            .push(measurement);
    }

    let mut keys: Vec<_> = grouped.keys().cloned().collect();
    keys.sort_by(|left, right| left.0.cmp(&right.0).then_with(|| left.1.cmp(&right.1)));
    keys.into_iter()
        .map(|key| {
            let group = &grouped[&key];
            let mut elapsed: Vec<u128> = group
                .iter()
                .filter(|measurement| measurement.outcome.status != ProbeStatus::Unavailable)
                .map(|measurement| measurement.elapsed_ns)
                .collect();
            elapsed.sort_unstable();
            let dates = group
                .iter()
                .filter_map(|measurement| measurement.outcome.result.as_ref())
                .map(|result| result.date.clone())
                .collect();
            let source_tools = group
                .iter()
                .filter_map(|measurement| measurement.outcome.result.as_ref())
                .map(|result| result.source.tool.clone())
                .collect();
            let source_keys = group
                .iter()
                .filter_map(|measurement| measurement.outcome.result.as_ref())
                .map(|result| result.source.key.clone())
                .collect();
            let messages = group
                .iter()
                .filter(|measurement| !measurement.outcome.error.is_empty())
                .map(|measurement| measurement.outcome.error.clone())
                .collect();
            AggregateRow {
                scope: "file",
                file: key.0,
                probe: key.1,
                version: group[0].version.clone(),
                attempts: group.len(),
                successes: group
                    .iter()
                    .filter(|item| item.outcome.status == ProbeStatus::Success)
                    .count(),
                no_dates: group
                    .iter()
                    .filter(|item| item.outcome.status == ProbeStatus::NoDate)
                    .count(),
                errors: group
                    .iter()
                    .filter(|item| item.outcome.status == ProbeStatus::Error)
                    .count(),
                unavailable: group
                    .iter()
                    .filter(|item| item.outcome.status == ProbeStatus::Unavailable)
                    .count(),
                min_ns: elapsed.first().copied().unwrap_or_default(),
                median_ns: percentile(&elapsed, 50),
                p95_ns: percentile(&elapsed, 95),
                max_ns: elapsed.last().copied().unwrap_or_default(),
                dates,
                source_tools,
                source_keys,
                messages,
            }
        })
        .collect()
}

fn aggregate_corpus_measurements(measurements: &[Measurement]) -> Vec<AggregateRow> {
    let mut grouped: HashMap<BenchmarkProbe, Vec<&Measurement>> = HashMap::new();
    for measurement in measurements {
        grouped
            .entry(measurement.probe)
            .or_default()
            .push(measurement);
    }

    let mut probes: Vec<_> = grouped.keys().copied().collect();
    probes.sort();
    probes
        .into_iter()
        .map(|probe| {
            let group = &grouped[&probe];
            let row = aggregate_group(probe, PathBuf::from("*corpus*"), group);
            AggregateRow {
                scope: "corpus",
                ..row
            }
        })
        .collect()
}

fn aggregate_group(probe: BenchmarkProbe, file: PathBuf, group: &[&Measurement]) -> AggregateRow {
    let mut elapsed: Vec<u128> = group
        .iter()
        .filter(|measurement| measurement.outcome.status != ProbeStatus::Unavailable)
        .map(|measurement| measurement.elapsed_ns)
        .collect();
    elapsed.sort_unstable();
    AggregateRow {
        scope: "file",
        file,
        probe,
        version: group[0].version.clone(),
        attempts: group.len(),
        successes: group
            .iter()
            .filter(|item| item.outcome.status == ProbeStatus::Success)
            .count(),
        no_dates: group
            .iter()
            .filter(|item| item.outcome.status == ProbeStatus::NoDate)
            .count(),
        errors: group
            .iter()
            .filter(|item| item.outcome.status == ProbeStatus::Error)
            .count(),
        unavailable: group
            .iter()
            .filter(|item| item.outcome.status == ProbeStatus::Unavailable)
            .count(),
        min_ns: elapsed.first().copied().unwrap_or_default(),
        median_ns: percentile(&elapsed, 50),
        p95_ns: percentile(&elapsed, 95),
        max_ns: elapsed.last().copied().unwrap_or_default(),
        dates: group
            .iter()
            .filter_map(|measurement| measurement.outcome.result.as_ref())
            .map(|result| result.date.clone())
            .collect(),
        source_tools: group
            .iter()
            .filter_map(|measurement| measurement.outcome.result.as_ref())
            .map(|result| result.source.tool.clone())
            .collect(),
        source_keys: group
            .iter()
            .filter_map(|measurement| measurement.outcome.result.as_ref())
            .map(|result| result.source.key.clone())
            .collect(),
        messages: group
            .iter()
            .filter(|measurement| !measurement.outcome.error.is_empty())
            .map(|measurement| measurement.outcome.error.clone())
            .collect(),
    }
}

fn percentile(sorted: &[u128], percentile: usize) -> u128 {
    if sorted.is_empty() {
        return 0;
    }
    let index = (sorted.len() * percentile).div_ceil(100) - 1;
    sorted[index]
}

fn write_raw_csv(path: &Path, measurements: &[Measurement]) -> Result<(), String> {
    let mut writer = csv::Writer::from_path(path)
        .map_err(|error| format!("cannot create {}: {error}", path.display()))?;
    writer
        .write_record([
            "file",
            "size_bytes",
            "probe",
            "version",
            "round",
            "status",
            "elapsed_ns",
            "date",
            "source_tool",
            "source_key",
            "error",
        ])
        .map_err(csv_error)?;
    for measurement in measurements {
        let result = measurement.outcome.result.as_ref();
        writer
            .write_record([
                measurement.file.to_string_lossy().into_owned(),
                measurement.size_bytes.to_string(),
                measurement.probe.as_str().to_string(),
                measurement.version.clone(),
                measurement.round.to_string(),
                measurement.outcome.status.as_str().to_string(),
                measurement.elapsed_ns.to_string(),
                result.map_or(String::new(), |result| result.date.clone()),
                result.map_or(String::new(), |result| result.source.tool.clone()),
                result.map_or(String::new(), |result| result.source.key.clone()),
                measurement.outcome.error.clone(),
            ])
            .map_err(csv_error)?;
    }
    writer.flush().map_err(csv_error)
}

fn write_aggregate_csv(path: &Path, rows: &[AggregateRow]) -> Result<(), String> {
    let mut writer = csv::Writer::from_path(path)
        .map_err(|error| format!("cannot create {}: {error}", path.display()))?;
    writer
        .write_record([
            "scope",
            "file",
            "probe",
            "version",
            "attempts",
            "successes",
            "no_date",
            "errors",
            "unavailable",
            "min_ns",
            "median_ns",
            "p95_ns",
            "max_ns",
            "dates",
            "distinct_date_count",
            "source_tools",
            "source_keys",
            "messages",
        ])
        .map_err(csv_error)?;
    for row in rows {
        writer
            .write_record([
                row.scope.to_string(),
                row.file.to_string_lossy().into_owned(),
                row.probe.as_str().to_string(),
                row.version.clone(),
                row.attempts.to_string(),
                row.successes.to_string(),
                row.no_dates.to_string(),
                row.errors.to_string(),
                row.unavailable.to_string(),
                row.min_ns.to_string(),
                row.median_ns.to_string(),
                row.p95_ns.to_string(),
                row.max_ns.to_string(),
                join_set(&row.dates),
                row.dates.len().to_string(),
                join_set(&row.source_tools),
                join_set(&row.source_keys),
                join_set(&row.messages),
            ])
            .map_err(csv_error)?;
    }
    writer.flush().map_err(csv_error)
}

fn write_agreement_csv(
    path: &Path,
    rows: &[AggregateRow],
    probes: &[BenchmarkProbe],
) -> Result<(), String> {
    let mut writer = csv::Writer::from_path(path)
        .map_err(|error| format!("cannot create {}: {error}", path.display()))?;
    writer
        .write_record([
            "file",
            "probe_a",
            "probe_b",
            "date_a",
            "date_b",
            "agreement",
        ])
        .map_err(csv_error)?;

    let mut by_file: HashMap<&Path, HashMap<BenchmarkProbe, &AggregateRow>> = HashMap::new();
    for row in rows {
        if row.scope != "file" {
            continue;
        }
        by_file
            .entry(row.file.as_path())
            .or_default()
            .insert(row.probe, row);
    }
    let mut files: Vec<_> = by_file.keys().copied().collect();
    files.sort();

    for file in files {
        for (left_index, left) in probes.iter().enumerate() {
            for right in &probes[left_index + 1..] {
                let left_row = by_file[file][left];
                let right_row = by_file[file][right];
                let left_date = single_date(left_row);
                let right_date = single_date(right_row);
                let agreement = match (&left_date, &right_date) {
                    (Some(left_date), Some(right_date)) if left_date == right_date => "match",
                    (Some(_), Some(_)) => "mismatch",
                    _ => "not-comparable",
                };
                writer
                    .write_record([
                        file.to_string_lossy().into_owned(),
                        left.as_str().to_string(),
                        right.as_str().to_string(),
                        left_date.unwrap_or_default(),
                        right_date.unwrap_or_default(),
                        agreement.to_string(),
                    ])
                    .map_err(csv_error)?;
            }
        }
    }
    writer.flush().map_err(csv_error)
}

fn disagreement_file_count(rows: &[AggregateRow], probes: &[BenchmarkProbe]) -> usize {
    let mut by_file: HashMap<&Path, HashMap<BenchmarkProbe, &AggregateRow>> = HashMap::new();
    for row in rows {
        if row.scope != "file" {
            continue;
        }
        by_file
            .entry(row.file.as_path())
            .or_default()
            .insert(row.probe, row);
    }
    by_file
        .into_iter()
        .filter(|(_, file_rows)| {
            for (left_index, left) in probes.iter().enumerate() {
                for right in &probes[left_index + 1..] {
                    if let (Some(left_date), Some(right_date)) =
                        (single_date(file_rows[left]), single_date(file_rows[right]))
                    {
                        if left_date != right_date {
                            return true;
                        }
                    }
                }
            }
            false
        })
        .count()
}

fn single_date(row: &AggregateRow) -> Option<String> {
    if row.dates.len() == 1 {
        row.dates.iter().next().cloned()
    } else {
        None
    }
}

fn join_set(values: &BTreeSet<String>) -> String {
    values.iter().cloned().collect::<Vec<_>>().join(";")
}

fn csv_error(error: impl fmt::Display) -> String {
    format!("CSV write failed: {error}")
}

fn bounded_message(message: &str) -> String {
    let message = message.trim();
    let mut shortened: String = message.chars().take(500).collect();
    if message.chars().count() > 500 {
        shortened.push_str("...");
    }
    shortened
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;
    use std::io;
    #[cfg(unix)]
    use std::os::unix::process::ExitStatusExt;
    use std::process::ExitStatus;
    use tempfile::tempdir;

    struct MockRunner {
        output: RefCell<Option<io::Result<Output>>>,
    }

    impl MockRunner {
        fn ok(stdout: &[u8], stderr: &[u8]) -> Self {
            Self::with_output(Ok(output(0, stdout, stderr)))
        }

        fn failed(stderr: &[u8]) -> Self {
            Self::with_output(Ok(output(1, &[], stderr)))
        }

        fn missing() -> Self {
            Self::with_output(Err(io::Error::new(
                io::ErrorKind::NotFound,
                "not installed",
            )))
        }

        fn with_output(output: io::Result<Output>) -> Self {
            Self {
                output: RefCell::new(Some(output)),
            }
        }
    }

    impl CommandRunner for MockRunner {
        fn run(&self, _program: &str, _args: &[&OsStr]) -> io::Result<Output> {
            self.output.borrow_mut().take().unwrap()
        }
    }

    #[cfg(unix)]
    fn output(code: i32, stdout: &[u8], stderr: &[u8]) -> Output {
        Output {
            status: ExitStatus::from_raw(code << 8),
            stdout: stdout.to_vec(),
            stderr: stderr.to_vec(),
        }
    }

    #[cfg(not(unix))]
    fn output(code: i32, stdout: &[u8], stderr: &[u8]) -> Output {
        let status = if code == 0 {
            Command::new("cmd").args(["/C", "exit 0"]).status()
        } else {
            Command::new("cmd").args(["/C", "exit 1"]).status()
        }
        .unwrap();
        Output {
            status,
            stdout: stdout.to_vec(),
            stderr: stderr.to_vec(),
        }
    }

    fn fixture() -> PathBuf {
        PathBuf::from("tests/fixtures/IMG_0640.JPG")
    }

    fn result(date: &str, tool: &str, key: &str) -> DateResult {
        DateResult {
            date: date.to_string(),
            source: DateSource::new(tool, key),
        }
    }

    fn measurement(
        probe: BenchmarkProbe,
        outcome: ProbeOutcome,
        round: usize,
        elapsed_ns: u128,
    ) -> Measurement {
        Measurement {
            file: PathBuf::from("/photos/image.jpg"),
            size_bytes: 123,
            probe,
            version: "version".to_string(),
            round,
            elapsed_ns,
            outcome,
        }
    }

    #[test]
    fn parses_ffprobe_creation_dates() {
        let stdout = br#"{
            "format": {"tags": {"creation_time": "2024:05:06 07:08:09Z"}},
            "streams": [{"tags": {"date": "2023-01-02 03:04:05"}}]
        }"#;
        let result = parse_ffprobe_date(stdout).unwrap();
        assert_eq!(result.date, "2024:05:06 07:08:09");
        assert_eq!(result.source.tool, "ffprobe");
        assert!(result.source.key.ends_with("creation_time"));
    }

    #[test]
    fn parses_ffprobe_edge_cases_and_nested_arrays() {
        assert!(parse_ffprobe_date(b"not json").is_none());
        assert!(parse_ffprobe_date(br#"{"format":{"tags":{"date":"invalid"}}}"#).is_none());
        let mut candidates = Vec::new();
        find_date_values(
            &serde_json::json!({
                "streams": [{"tags": {"creation_time": "2024:01:02 03:04:05"}}],
                "ignored": true,
                "date": 123
            }),
            "root",
            &mut candidates,
        );
        assert_eq!(
            candidates,
            vec![(
                "root.streams[0].tags.creation_time".to_string(),
                "2024:01:02 03:04:05".to_string()
            )]
        );
    }

    #[test]
    fn parses_ffmpeg_metadata_dates() {
        let stdout = ";FFMETADATA1\nmajor_brand=isom\ncreation_time=2024-05-06T07:08:09Z\n";
        let result = parse_ffmpeg_date(stdout).unwrap();
        assert_eq!(result.date, "2024-05-06T07:08:09");
        assert_eq!(result.source.key, "format.creation_time");
    }

    #[test]
    fn parses_ffmpeg_sections_and_skips_non_dates() {
        assert!(parse_ffmpeg_date("; header\n# comment\n\nmalformed\n").is_none());
        assert!(parse_ffmpeg_date("date=invalid").is_none());
        let result = parse_ffmpeg_date(
            "; header\n[STREAM]\ncomment=text\ncom.apple.quicktime.creationdate=2024-06-07 08:09:10+02:00\n",
        )
        .unwrap();
        assert_eq!(result.source.key, "STREAM.com.apple.quicktime.creationdate");
    }

    #[test]
    fn ffprobe_reports_success_no_date_and_command_errors() {
        let date = br#"{"format":{"tags":{"creation_time":"2024:01:02 03:04:05"}}}"#;
        assert_eq!(
            run_ffprobe(Path::new("x.mov"), &MockRunner::ok(date, &[])).status,
            ProbeStatus::Success
        );
        assert_eq!(
            run_ffprobe(Path::new("x.mov"), &MockRunner::ok(br#"{}"#, &[])).status,
            ProbeStatus::NoDate
        );
        assert_eq!(
            run_ffprobe(Path::new("x.mov"), &MockRunner::failed(b"bad input")).status,
            ProbeStatus::Error
        );
        assert_eq!(
            run_ffprobe(Path::new("x.mov"), &MockRunner::missing()).status,
            ProbeStatus::Error
        );
    }

    #[test]
    fn ffmpeg_reports_success_no_date_and_command_errors() {
        assert_eq!(
            run_ffmpeg(
                Path::new("x.mov"),
                &MockRunner::ok(b"creation_time=2024-01-02 03:04:05\n", &[])
            )
            .status,
            ProbeStatus::Success
        );
        assert_eq!(
            run_ffmpeg(Path::new("x.mov"), &MockRunner::ok(b";FFMETADATA1\n", &[])).status,
            ProbeStatus::NoDate
        );
        assert_eq!(
            run_ffmpeg(Path::new("x.mov"), &MockRunner::failed(b"bad input")).status,
            ProbeStatus::Error
        );
        assert_eq!(
            run_ffmpeg(Path::new("x.mov"), &MockRunner::missing()).status,
            ProbeStatus::Error
        );
    }

    #[test]
    fn ffmpeg_arguments_only_request_metadata() {
        let file = Path::new("image.jpg");
        let args: Vec<String> = ffmpeg_args(file)
            .iter()
            .map(|arg| arg.to_string_lossy().into_owned())
            .collect();
        assert!(args.windows(2).any(|pair| pair == ["-f", "ffmetadata"]));
        assert!(!args.iter().any(|arg| arg == "-c:v" || arg == "copy"));
        assert_eq!(args.last().unwrap(), "-");
    }

    #[test]
    fn ffprobe_arguments_request_json_date_tags() {
        let file = Path::new("video.mov");
        let args: Vec<String> = ffprobe_args(file)
            .iter()
            .map(|arg| arg.to_string_lossy().into_owned())
            .collect();
        assert!(args.windows(2).any(|pair| pair == ["-of", "json"]));
        assert!(args.iter().any(|arg| arg == "format_tags:stream_tags"));
    }

    #[test]
    fn probe_names_statuses_and_constructors_are_stable() {
        let expected = [
            (BenchmarkProbe::Mediainfo, "mediainfo"),
            (BenchmarkProbe::Exiftool, "exiftool"),
            (BenchmarkProbe::Graphicsmagick, "graphicsmagick"),
            (BenchmarkProbe::Filesystem, "filesystem"),
            (BenchmarkProbe::ImageFlatify, "image-flatify"),
            (BenchmarkProbe::Ffprobe, "ffprobe"),
            (BenchmarkProbe::Ffmpeg, "ffmpeg"),
        ];
        for (probe, name) in expected {
            assert_eq!(probe.as_str(), name);
            assert_eq!(probe.to_string(), name);
            assert_eq!(
                probe.program().is_none(),
                name == "filesystem" || name == "image-flatify"
            );
            assert_eq!(
                probe.version_args().is_empty(),
                name == "filesystem" || name == "image-flatify"
            );
        }

        assert_eq!(ProbeStatus::Success.as_str(), "success");
        assert_eq!(ProbeStatus::NoDate.as_str(), "no-date");
        assert_eq!(ProbeStatus::Error.as_str(), "error");
        assert_eq!(ProbeStatus::Unavailable.as_str(), "unavailable");

        let success = ProbeOutcome::success(result("2024:01:02 03:04:05", "tool", "key"));
        assert_eq!(success.status, ProbeStatus::Success);
        assert_eq!(success.result.unwrap().date, "2024-01-02-03-04-05");
        assert_eq!(ProbeOutcome::no_date().status, ProbeStatus::NoDate);
        assert_eq!(ProbeOutcome::error("broken").error, "broken");
        assert_eq!(ProbeOutcome::unavailable("missing").error, "missing");
        assert!(is_probe_failure(ProbeStatus::Error));
        assert!(is_probe_failure(ProbeStatus::Unavailable));
        assert!(!is_probe_failure(ProbeStatus::Success));
        assert!(!is_probe_failure(ProbeStatus::NoDate));
    }

    #[test]
    fn observed_runner_classifies_command_outcomes() {
        let success = ObservedRunner::new();
        success.run("rustc", &[OsStr::new("--version")]).unwrap();
        assert_eq!(success.outcome_for_no_result().status, ProbeStatus::NoDate);
        assert_eq!(success.outcome_for_no_result().status, ProbeStatus::NoDate);

        let failure = ObservedRunner::new();
        failure
            .run("rustc", &[OsStr::new("--definitely-invalid-option")])
            .unwrap();
        assert_eq!(failure.outcome_for_no_result().status, ProbeStatus::Error);

        let missing = ObservedRunner::new();
        assert!(missing.run("definitely-not-a-real-command", &[]).is_err());
        assert_eq!(missing.outcome_for_no_result().status, ProbeStatus::Error);
    }

    #[test]
    fn every_probe_can_be_invoked() {
        for probe in BenchmarkProbe::ALL {
            let _ = run_probe(probe, &fixture());
        }
        assert_eq!(
            run_probe(BenchmarkProbe::Mediainfo, Path::new("missing.jpg")).status,
            ProbeStatus::NoDate
        );
    }

    #[test]
    fn benchmark_runs_warmups_rounds_and_reports_all_aggregates() {
        let output = tempdir().unwrap();
        let options = BenchmarkOptions {
            inputs: vec![fixture()],
            output_dir: output.path().join("reports"),
            warmups: 1,
            rounds: 2,
            probes: vec![BenchmarkProbe::Filesystem, BenchmarkProbe::ImageFlatify],
            fail_on_probe_error: false,
        };
        let summary = run_benchmark(&options).unwrap();
        assert_eq!(summary.corpus_size, 1);
        assert_eq!(summary.rounds, 2);
        assert_eq!(summary.successful_results, 4);
        assert_eq!(summary.no_date_results, 0);
        assert!(summary.failed_results == 0);
        assert_eq!(summary.available_probes.len(), 2);
        assert!(summary.unavailable_probes.is_empty());
        assert!(summary.raw_csv.exists());
        assert!(summary.aggregate_csv.exists());
        assert!(summary.agreement_csv.exists());
    }

    #[test]
    fn benchmark_rejects_invalid_rounds_and_output_locations() {
        let directory = tempdir().unwrap();
        let mut options = BenchmarkOptions {
            inputs: vec![fixture()],
            output_dir: directory.path().join("out"),
            warmups: 0,
            rounds: 0,
            probes: vec![BenchmarkProbe::Filesystem],
            fail_on_probe_error: false,
        };
        assert!(run_benchmark(&options)
            .unwrap_err()
            .contains("greater than zero"));

        let file = directory.path().join("not-a-directory");
        fs::write(&file, "occupied").unwrap();
        options.rounds = 1;
        options.output_dir = file;
        assert!(run_benchmark(&options)
            .unwrap_err()
            .contains("cannot create output directory"));
    }

    #[test]
    fn failure_policy_reports_only_selected_infrastructure_errors() {
        let output = Path::new("reports");
        assert!(enforce_failure_policy(false, 3, output).is_ok());
        assert!(enforce_failure_policy(true, 0, output).is_ok());
        assert!(enforce_failure_policy(true, 2, output)
            .unwrap_err()
            .contains("2 probe error"));
    }

    #[test]
    fn benchmark_defaults_to_all_probes_and_records_unavailable_tools() {
        let directory = tempdir().unwrap();
        let options = BenchmarkOptions {
            inputs: vec![fixture()],
            output_dir: directory.path().join("reports"),
            warmups: 1,
            rounds: 1,
            probes: Vec::new(),
            fail_on_probe_error: false,
        };
        let summary = run_benchmark_with(&options, |probe| ProbeAvailability {
            available: false,
            version: String::new(),
            error: format!("{} unavailable", probe.as_str()),
        })
        .unwrap();
        assert_eq!(summary.available_probes.len(), 0);
        assert_eq!(summary.unavailable_probes.len(), BenchmarkProbe::ALL.len());
        assert_eq!(summary.failed_results, BenchmarkProbe::ALL.len());

        let strict = BenchmarkOptions {
            output_dir: directory.path().join("strict"),
            fail_on_probe_error: true,
            ..options
        };
        assert!(run_benchmark_with(&strict, |probe| ProbeAvailability {
            available: false,
            version: String::new(),
            error: format!("{} unavailable", probe.as_str()),
        })
        .unwrap_err()
        .contains("reports were written"));
    }

    #[test]
    fn aggregates_and_reports_all_result_states() {
        let measurements = vec![
            measurement(
                BenchmarkProbe::Filesystem,
                ProbeOutcome::success(result("2024-01-01-00-00-00", "filesystem", "created")),
                1,
                10,
            ),
            measurement(
                BenchmarkProbe::Filesystem,
                ProbeOutcome::success(result("2024-01-02-00-00-00", "filesystem", "modified")),
                2,
                30,
            ),
            measurement(
                BenchmarkProbe::ImageFlatify,
                ProbeOutcome::success(result("2024-01-01-00-00-00", "exiftool", "CreateDate")),
                1,
                20,
            ),
            measurement(BenchmarkProbe::Mediainfo, ProbeOutcome::no_date(), 1, 40),
            measurement(
                BenchmarkProbe::Exiftool,
                ProbeOutcome::error("command failed"),
                1,
                50,
            ),
            measurement(
                BenchmarkProbe::Ffprobe,
                ProbeOutcome::unavailable("missing"),
                1,
                0,
            ),
        ];
        let mut rows = aggregate_measurements(&measurements);
        assert_eq!(rows.len(), 5);
        let filesystem = rows
            .iter()
            .find(|row| row.probe == BenchmarkProbe::Filesystem)
            .unwrap();
        assert_eq!(filesystem.attempts, 2);
        assert_eq!(filesystem.successes, 2);
        assert_eq!(filesystem.min_ns, 10);
        assert_eq!(filesystem.median_ns, 10);
        assert_eq!(filesystem.p95_ns, 30);
        assert_eq!(filesystem.max_ns, 30);
        assert_eq!(filesystem.dates.len(), 2);
        assert_eq!(single_date(filesystem), None);
        assert!(filesystem.source_tools.contains("filesystem"));
        assert!(filesystem.source_keys.contains("created"));
        assert_eq!(
            join_set(&filesystem.dates),
            "2024-01-01-00-00-00;2024-01-02-00-00-00"
        );

        let probes = vec![
            BenchmarkProbe::Filesystem,
            BenchmarkProbe::ImageFlatify,
            BenchmarkProbe::Mediainfo,
        ];
        assert_eq!(
            disagreement_file_count(&rows, &probes),
            0,
            "multiple filesystem dates are not comparable"
        );

        rows.extend(aggregate_corpus_measurements(&measurements));
        let directory = tempdir().unwrap();
        let raw = directory.path().join("raw.csv");
        let aggregate = directory.path().join("aggregate.csv");
        let agreement = directory.path().join("agreement.csv");
        write_raw_csv(&raw, &measurements).unwrap();
        write_aggregate_csv(&aggregate, &rows).unwrap();
        write_agreement_csv(&agreement, &rows, &probes).unwrap();
        assert!(fs::read_to_string(raw).unwrap().contains("command failed"));
        assert!(fs::read_to_string(aggregate)
            .unwrap()
            .contains("corpus,*corpus*"));
        let agreement = fs::read_to_string(agreement).unwrap();
        assert!(agreement.contains("not-comparable"));

        let mismatch_rows = vec![
            AggregateRow {
                scope: "file",
                file: PathBuf::from("one.jpg"),
                probe: BenchmarkProbe::Filesystem,
                dates: BTreeSet::from(["2024-01-01-00-00-00".to_string()]),
                ..aggregate_row(BenchmarkProbe::Filesystem)
            },
            AggregateRow {
                scope: "file",
                file: PathBuf::from("one.jpg"),
                probe: BenchmarkProbe::ImageFlatify,
                dates: BTreeSet::from(["2024-01-02-00-00-00".to_string()]),
                ..aggregate_row(BenchmarkProbe::ImageFlatify)
            },
        ];
        assert_eq!(
            disagreement_file_count(
                &mismatch_rows,
                &[BenchmarkProbe::Filesystem, BenchmarkProbe::ImageFlatify]
            ),
            1
        );
        let mismatch_report = directory.path().join("mismatch.csv");
        write_agreement_csv(
            &mismatch_report,
            &mismatch_rows,
            &[BenchmarkProbe::Filesystem, BenchmarkProbe::ImageFlatify],
        )
        .unwrap();
        assert!(fs::read_to_string(&mismatch_report)
            .unwrap()
            .contains("mismatch"));

        let mut matching_rows = mismatch_rows;
        matching_rows[1].dates = matching_rows[0].dates.clone();
        let matching_report = directory.path().join("matching.csv");
        write_agreement_csv(
            &matching_report,
            &matching_rows,
            &[BenchmarkProbe::Filesystem, BenchmarkProbe::ImageFlatify],
        )
        .unwrap();
        assert!(fs::read_to_string(matching_report)
            .unwrap()
            .contains("match"));
    }

    #[test]
    fn csv_helpers_report_write_errors_and_quote_values() {
        let directory = tempdir().unwrap();
        let data = [measurement(
            BenchmarkProbe::Filesystem,
            ProbeOutcome::error("line one,\nline two"),
            1,
            1,
        )];
        write_raw_csv(&directory.path().join("raw.csv"), &data).unwrap();
        let raw = fs::read_to_string(directory.path().join("raw.csv")).unwrap();
        assert!(raw.contains("\"line one,\nline two\""));

        assert!(write_raw_csv(directory.path(), &data)
            .unwrap_err()
            .contains("cannot create"));
        assert!(write_aggregate_csv(directory.path(), &[])
            .unwrap_err()
            .contains("cannot create"));
        assert!(write_agreement_csv(directory.path(), &[], &[])
            .unwrap_err()
            .contains("cannot create"));
        assert_eq!(csv_error("broken"), "CSV write failed: broken");
    }

    fn aggregate_row(probe: BenchmarkProbe) -> AggregateRow {
        AggregateRow {
            scope: "file",
            file: PathBuf::from("one.jpg"),
            probe,
            version: String::new(),
            attempts: 1,
            successes: 1,
            no_dates: 0,
            errors: 0,
            unavailable: 0,
            min_ns: 0,
            median_ns: 0,
            p95_ns: 0,
            max_ns: 0,
            dates: BTreeSet::new(),
            source_tools: BTreeSet::new(),
            source_keys: BTreeSet::new(),
            messages: BTreeSet::new(),
        }
    }

    #[test]
    fn rotates_probe_order() {
        assert_eq!(
            rotated_probes(
                &[
                    BenchmarkProbe::Mediainfo,
                    BenchmarkProbe::Exiftool,
                    BenchmarkProbe::Ffprobe
                ],
                1
            ),
            vec![
                BenchmarkProbe::Exiftool,
                BenchmarkProbe::Ffprobe,
                BenchmarkProbe::Mediainfo
            ]
        );
    }

    #[test]
    fn nearest_rank_percentiles_are_stable() {
        assert_eq!(percentile(&[], 95), 0);
        assert_eq!(percentile(&[10, 20, 30, 40], 50), 20);
        assert_eq!(percentile(&[10, 20, 30, 40], 95), 40);
    }

    #[test]
    fn corpus_discovery_deduplicates_files() {
        let directory = tempdir().unwrap();
        let path = directory.path().join("photo.JPG");
        fs::copy("tests/fixtures/IMG_0640.JPG", &path).unwrap();
        let files = collect_corpus(&[directory.path().to_path_buf(), path]).unwrap();
        assert_eq!(files.len(), 1);
    }

    #[test]
    fn corpus_rejects_unsupported_inputs() {
        let directory = tempdir().unwrap();
        let path = directory.path().join("notes.txt");
        fs::write(&path, "hello").unwrap();
        assert!(collect_corpus(&[path])
            .unwrap_err()
            .contains("not a supported"));
    }

    #[test]
    fn corpus_reports_empty_missing_and_empty_directories() {
        assert!(collect_corpus(&[]).unwrap_err().contains("at least one"));
        assert!(collect_corpus(&[PathBuf::from("definitely/missing.jpg")])
            .unwrap_err()
            .contains("does not exist"));
        let directory = tempdir().unwrap();
        assert!(collect_corpus(&[directory.path().to_path_buf()])
            .unwrap_err()
            .contains("no supported"));
        assert!(canonical_corpus_file(Path::new("missing.jpg")).is_err());
        assert!(file_size(Path::new("missing.jpg")).is_err());
        assert!(rotated_probes(&[], 3).is_empty());
    }

    #[test]
    fn detects_every_probe_and_bounds_messages() {
        for probe in BenchmarkProbe::ALL {
            let availability = detect_probe(probe);
            if probe == BenchmarkProbe::Filesystem || probe == BenchmarkProbe::ImageFlatify {
                assert!(availability.available);
                assert!(!availability.version.is_empty());
            } else {
                assert!(availability.available || !availability.error.is_empty());
            }
        }
        assert_eq!(bounded_message("  short  "), "short");
        let long = "x".repeat(600);
        let bounded = bounded_message(&long);
        assert_eq!(bounded.chars().count(), 503);
        assert!(bounded.ends_with("..."));
    }

    #[test]
    fn detects_external_probe_outcomes_deterministically() {
        let missing =
            detect_external_probe("tool", || false, || panic!("version command must not run"));
        assert!(!missing.available);
        assert!(missing.error.contains("not found in PATH"));

        let stdout = detect_external_probe(
            "tool",
            || true,
            || Ok(output(0, b"tool 1.2.3\nmore", b"ignored")),
        );
        assert_eq!(stdout.version, "tool 1.2.3");

        let stderr =
            detect_external_probe("tool", || true, || Ok(output(0, b"", b"tool 2.0\nmore")));
        assert_eq!(stderr.version, "tool 2.0");

        let error = detect_external_probe(
            "tool",
            || true,
            || Err(io::Error::new(io::ErrorKind::PermissionDenied, "denied")),
        );
        assert_eq!(error.version, "version unavailable: denied");
    }
}
