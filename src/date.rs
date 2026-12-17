//! Date string extraction module using 3rd-party CLI tools (MediaInfo, ExifTool, GraphicsMagick, ffprobe) and filesystem metadata.

use jiff::civil::{Date, DateTime};
use jiff::tz::TimeZone;
use jiff::ZonedDateTime;
use regex::Regex;
use std::ffi::{OsStr, OsString};
use std::fmt;
use std::fs;
use std::path::Path;
use std::process::{Command, Output};
use std::time::SystemTime;

const EXIFTOOL_DATE_KEYS: &[(&str, &str)] = &[
    ("CreateDate", "-createdate"),
    ("XMP:CreateDate", "-xmp:createdate"),
    ("DateTimeOriginal", "-datetimeoriginal"),
    ("QuickTime:CreateDate", "-quicktime:createdate"),
    ("MediaCreateDate", "-mediacreatedate"),
    ("QuickTime:MediaCreateDate", "-quicktime:mediacreatedate"),
    ("TrackCreateDate", "-trackcreatedate"),
    ("QuickTime:TrackCreateDate", "-quicktime:trackcreatedate"),
    ("Keys:CreationDate", "-keys:creationdate"),
    ("CreationDate", "-creationdate"),
    ("RIFF:DateTimeOriginal", "-riff:datetimeoriginal"),
    ("IPTC:DateCreated", "-iptc:datecreated"),
    ("ModifyDate", "-modifydate"),
];

const GRAPHICSMAGICK_DATE_KEYS: &[&str] = &[
    "EXIF:DateTime",
    "EXIF:DateTimeOriginal",
    "EXIF:DateTimeDigitized",
    "date:create",
    "date:modify",
];

/// Tool and metadata key that supplied a detected date.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DateSource {
    pub tool: String,
    pub key: String,
}

impl fmt::Display for DateSource {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(formatter, "[{}: {}]", self.tool, self.key)
    }
}

impl DateSource {
    #[must_use]
    pub fn new(tool: &str, key: &str) -> Self {
        Self {
            tool: tool.to_string(),
            key: key.to_string(),
        }
    }
}

/// A formatted date and the exact source that supplied it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DateResult {
    pub date: String,
    pub source: DateSource,
}

/// Trait for running external commands, allowing mocking in tests.
pub trait CommandRunner {
    fn run(&self, program: &str, args: &[&OsStr]) -> std::io::Result<Output>;
}

/// Default implementation using std::process::Command.
pub struct RealCommandRunner;

impl CommandRunner for RealCommandRunner {
    fn run(&self, program: &str, args: &[&OsStr]) -> std::io::Result<Output> {
        Command::new(program).args(args).output()
    }
}

/// Format raw date string by replacing colons and whitespace with dashes.
fn format_date_dashed(raw: &str) -> String {
    let re = Regex::new(r"[:\s]").expect("valid regex");
    re.replace_all(raw.trim(), "-").to_string()
}

/// Extract date using MediaInfo CLI.
pub fn get_date_result_mediainfo<P: AsRef<Path>>(
    filepath: P,
    runner: &dyn CommandRunner,
) -> Option<DateResult> {
    let path = filepath.as_ref();
    let output = runner
        .run("mediainfo", &[OsStr::new("-f"), path.as_os_str()])
        .ok()?;

    if !output.status.success() {
        return None;
    }

    let stdout = String::from_utf8_lossy(&output.stdout);
    let date_pattern = Regex::new(r"(?i)(\d{4}[-:]\d{2}[-:]\d{2})[ T](\d{2}:\d{2}:\d{2})").ok()?;

    let mut candidates: Vec<(i64, String, String)> = Vec::new();

    for line in stdout.lines() {
        let lower = line.to_ascii_lowercase();
        // Skip filesystem-level date lines; only use media metadata dates.
        if lower.contains("date") && !lower.contains("file ") {
            if let Some(caps) = date_pattern.captures(line) {
                let date_part = caps[1].replace(':', "-");
                let time_part = &caps[2];
                let formatted = format!("{date_part} {time_part}");

                if let Ok(datetime) = DateTime::strptime("%Y-%m-%d %H:%M:%S", &formatted) {
                    let ts = datetime
                        .to_zoned_datetime(TimeZone::UTC)
                        .ok()
                        .map(|zoned| zoned.timestamp().as_millisecond())
                        .unwrap_or_default();
                    if ts > 0 {
                        let key = line
                            .split_once(':')
                            .map(|(key, _)| key.trim())
                            .unwrap_or("date")
                            .to_string();
                        candidates.push((ts, formatted, key));
                    }
                }
            }
        }
    }

    if candidates.is_empty() {
        return None;
    }

    candidates.sort_by_key(|(ts, _, _)| *ts);
    let (_, date, key) = &candidates[0];
    Some(DateResult {
        date: date.clone(),
        source: DateSource::new("mediainfo", key),
    })
}

/// Extract date using ExifTool CLI.
pub fn get_date_result_exiftool<P: AsRef<Path>>(
    filepath: P,
    runner: &dyn CommandRunner,
) -> Option<DateResult> {
    let path = filepath.as_ref();
    let args = exiftool_args(path);
    let arg_refs: Vec<&OsStr> = args.iter().map(OsString::as_os_str).collect();
    let output = runner.run("exiftool", &arg_refs).ok()?;

    output
        .status
        .success()
        .then(|| String::from_utf8_lossy(&output.stdout))
        .and_then(|stdout| parse_exiftool_date(&stdout))
}

/// Extract date using GraphicsMagick CLI.
pub fn get_date_result_graphicsmagick<P: AsRef<Path>>(
    filepath: P,
    runner: &dyn CommandRunner,
) -> Option<DateResult> {
    let path = filepath.as_ref();
    let format = graphicsmagick_format();
    let output = runner
        .run(
            "gm",
            &[
                OsStr::new("identify"),
                OsStr::new("-format"),
                OsStr::new(&format),
                path.as_os_str(),
            ],
        )
        .ok()?;

    output
        .status
        .success()
        .then(|| String::from_utf8_lossy(&output.stdout))
        .and_then(|stdout| parse_graphicsmagick_date(&stdout))
}

/// Extract date using ffprobe CLI.
pub fn get_date_result_ffprobe<P: AsRef<Path>>(
    filepath: P,
    runner: &dyn CommandRunner,
) -> Option<DateResult> {
    let path = filepath.as_ref();
    let output = runner
        .run(
            "ffprobe",
            &[
                OsStr::new("-v"),
                OsStr::new("quiet"),
                OsStr::new("-print_format"),
                OsStr::new("json"),
                OsStr::new("-show_format"),
                OsStr::new("-show_streams"),
                path.as_os_str(),
            ],
        )
        .ok()?;

    output
        .status
        .success()
        .then(|| String::from_utf8_lossy(&output.stdout))
        .and_then(|stdout| parse_ffprobe_date(&stdout))
}

pub fn get_date_string_ffprobe<P: AsRef<Path>>(
    filepath: P,
    runner: &dyn CommandRunner,
) -> Option<String> {
    get_date_result_ffprobe(filepath, runner).map(|result| result.date)
}

fn strip_subseconds(value: &str) -> String {
    // Strip fractional seconds (e.g. ".000000") that appear before an optional Z or offset.
    if !value.contains('T') && !value.contains(' ') {
        return value.to_string();
    }
    if let Some(dot_pos) = value.find('.') {
        // Everything up to the dot, then skip digits; keep whatever follows (Z, +HH:MM, etc.).
        let before = &value[..dot_pos];
        let after_dot = &value[dot_pos + 1..];
        let remainder: &str = after_dot.trim_start_matches(|c: char| c.is_ascii_digit());
        format!("{before}{remainder}")
    } else {
        value.to_string()
    }
}

pub(crate) fn parse_ffprobe_date(stdout: &str) -> Option<DateResult> {
    let json: serde_json::Value = serde_json::from_str(stdout).ok()?;

    if let Some(result) = json
        .get("format")
        .and_then(|f| f.get("tags"))
        .and_then(|tags| parse_ffprobe_tags(tags, "format.tags"))
    {
        return Some(result);
    }

    if let Some(streams) = json.get("streams").and_then(|s| s.as_array()) {
        for (i, stream) in streams.iter().enumerate() {
            if let Some(result) = stream
                .get("tags")
                .and_then(|tags| parse_ffprobe_tags(tags, &format!("streams[{i}].tags")))
            {
                return Some(result);
            }
        }
    }
    None
}

fn parse_ffprobe_tags(tags: &serde_json::Value, path: &str) -> Option<DateResult> {
    let tags = tags.as_object()?;
    let date_for = |key: &str, value: &serde_json::Value| {
        let date = clean_date_value(&strip_subseconds(value.as_str()?))?;
        Some(DateResult {
            date,
            source: DateSource::new("ffprobe", &format!("{path}.{key}")),
        })
    };

    for wanted in ["creation_time", "date"] {
        if let Some(result) = tags
            .iter()
            .filter(|(key, _)| key.eq_ignore_ascii_case(wanted))
            .find_map(|(key, value)| date_for(key, value))
        {
            return Some(result);
        }
    }

    if let Some(result) = tags
        .iter()
        .filter(|(key, _)| {
            let key = key.to_ascii_lowercase();
            key == "creationdate"
                || key == "date_eng"
                || key.ends_with(".creationdate")
                || key.contains("quicktime") && (key.contains("creation") || key.contains("date"))
        })
        .find_map(|(key, value)| date_for(key, value))
    {
        return Some(result);
    }

    for wanted in ["date_recorded", "date_encoded", "date_released"] {
        if let Some(result) = tags
            .iter()
            .filter(|(key, _)| key.eq_ignore_ascii_case(wanted))
            .find_map(|(key, value)| date_for(key, value))
        {
            return Some(result);
        }
    }
    None
}

fn exiftool_args(path: &Path) -> Vec<OsString> {
    let mut args = vec![OsString::from("-T")];
    args.extend(
        EXIFTOOL_DATE_KEYS
            .iter()
            .map(|(_, argument)| OsString::from(argument)),
    );
    args.push(path.as_os_str().to_owned());
    args
}

fn graphicsmagick_format() -> String {
    GRAPHICSMAGICK_DATE_KEYS
        .iter()
        .map(|key| format!("%[{key}]"))
        .collect::<Vec<_>>()
        .join("\u{1f}")
}

fn parse_exiftool_date(stdout: &str) -> Option<DateResult> {
    let values: Vec<_> = stdout.trim_end_matches(['\r', '\n']).split('\t').collect();

    EXIFTOOL_DATE_KEYS
        .iter()
        .zip(values)
        .find_map(|((key, _), value)| {
            clean_date_value(value).map(|date| DateResult {
                date,
                source: DateSource::new("exiftool", key),
            })
        })
}

fn parse_graphicsmagick_date(stdout: &str) -> Option<DateResult> {
    GRAPHICSMAGICK_DATE_KEYS
        .iter()
        .zip(stdout.split('\u{1f}'))
        .find_map(|(key, value)| {
            clean_date_value(value).map(|date| DateResult {
                date,
                source: DateSource::new("graphicsmagick", key),
            })
        })
}

fn clean_date_value(value: &str) -> Option<String> {
    let trimmed = value.trim();
    if trimmed.is_empty() || trimmed == "-" {
        return None;
    }

    let tz_re = Regex::new(r"[+-]\d{2}:\d{2}$").ok()?;
    let cleaned = tz_re
        .replace(trimmed.strip_suffix('Z').unwrap_or(trimmed), "")
        .trim()
        .to_string();
    let valid_datetime = [
        "%Y:%m:%d %H:%M:%S",
        "%Y-%m-%d %H:%M:%S",
        "%Y-%m-%dT%H:%M:%S",
    ]
    .iter()
    .any(|format| DateTime::strptime(format, &cleaned).is_ok());

    let valid_date = ["%Y:%m:%d", "%Y-%m-%d", "%Y%m%d"]
        .iter()
        .any(|format| Date::strptime(format, &cleaned).is_ok());

    (valid_datetime || valid_date).then_some(cleaned)
}

pub fn get_date_string_mediainfo<P: AsRef<Path>>(
    filepath: P,
    runner: &dyn CommandRunner,
) -> Option<String> {
    get_date_result_mediainfo(filepath, runner).map(|result| result.date)
}

pub fn get_date_string_exiftool<P: AsRef<Path>>(
    filepath: P,
    runner: &dyn CommandRunner,
) -> Option<String> {
    get_date_result_exiftool(filepath, runner).map(|result| result.date)
}

pub fn get_date_string_graphicsmagick<P: AsRef<Path>>(
    filepath: P,
    runner: &dyn CommandRunner,
) -> Option<String> {
    get_date_result_graphicsmagick(filepath, runner).map(|result| result.date)
}

/// Get the best guess for the date when the picture/media was taken.
/// Order of tools:
/// 1. MediaInfo
/// 2. ExifTool
/// 3. GraphicsMagick
/// 4. ffprobe
/// 5. File creation / modification time fallback
pub fn get_date_string<P: AsRef<Path>>(filepath: P) -> Option<String> {
    get_date_result(filepath).map(|result| result.date)
}

/// Get the best date and exact tool/key provenance for a media file.
pub fn get_date_result<P: AsRef<Path>>(filepath: P) -> Option<DateResult> {
    get_date_result_with_runner(filepath, &RealCommandRunner)
}

/// Convert an extracted date to the filename-safe representation used by image-flatify.
#[must_use]
pub fn normalize_extracted_date(raw: &str) -> String {
    format_date_dashed(raw)
}

/// Validate and preserve a date value while removing a supported trailing time zone.
pub fn parse_extracted_date(value: &str) -> Option<String> {
    clean_date_value(value)
}

pub fn get_date_string_with_runner<P: AsRef<Path>>(
    filepath: P,
    runner: &dyn CommandRunner,
) -> Option<String> {
    get_date_result_with_runner(filepath, runner).map(|result| result.date)
}

pub fn get_date_result_with_runner<P: AsRef<Path>>(
    filepath: P,
    runner: &dyn CommandRunner,
) -> Option<DateResult> {
    let path = filepath.as_ref();

    if !path.exists() {
        eprintln!("File {} did not exists", path.display());
        return None;
    }

    // 1. MediaInfo
    if let Some(mut result) = get_date_result_mediainfo(path, runner) {
        result.date = format_date_dashed(&result.date);
        return Some(result);
    }

    // 2. ExifTool
    if let Some(mut result) = get_date_result_exiftool(path, runner) {
        result.date = format_date_dashed(&result.date);
        return Some(result);
    }

    // 3. GraphicsMagick
    if let Some(mut result) = get_date_result_graphicsmagick(path, runner) {
        result.date = format_date_dashed(&result.date);
        return Some(result);
    }

    // 4. ffprobe
    if let Some(mut result) = get_date_result_ffprobe(path, runner) {
        result.date = format_date_dashed(&result.date);
        return Some(result);
    }

    // 5. File metadata fallback (creation / modification time)
    get_date_result_filesystem(path)
}

/// Extract the best available date from filesystem metadata.
pub fn get_date_result_filesystem<P: AsRef<Path>>(filepath: P) -> Option<DateResult> {
    let metadata = fs::metadata(filepath).ok()?;
    let created = metadata.created();
    let modified = metadata.modified();
    let (system_time, key) = resolve_file_time_with_source(created, modified, SystemTime::now());

    let zoned = ZonedDateTime::try_from(system_time).ok()?;
    Some(DateResult {
        date: zoned.strftime("%Y-%m-%d-%H-%M-%S").to_string(),
        source: DateSource::new("filesystem", key),
    })
}

/// Resolve the best available file time and its source, preferring creation time,
/// then modification, then falling back to the current time.
fn resolve_file_time_with_source(
    created: std::io::Result<std::time::SystemTime>,
    modified: std::io::Result<std::time::SystemTime>,
    now: std::time::SystemTime,
) -> (std::time::SystemTime, &'static str) {
    match created {
        Ok(created) => (created, "created"),
        Err(_) => match modified {
            Ok(modified) => (modified, "modified"),
            Err(_) => (now, "current time"),
        },
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;
    use std::io;
    use std::process::Output;

    type MockResponse = (String, Vec<String>, (Option<Output>, bool));

    struct MockRunner {
        responses: Vec<MockResponse>,
        index: std::cell::RefCell<usize>,
    }

    impl MockRunner {
        fn new(responses: Vec<MockResponse>) -> Self {
            Self {
                responses,
                index: std::cell::RefCell::new(0),
            }
        }

        fn calls(&self) -> usize {
            *self.index.borrow()
        }
    }

    impl CommandRunner for MockRunner {
        fn run(&self, program: &str, args: &[&OsStr]) -> io::Result<Output> {
            let idx = *self.index.borrow();
            if idx >= self.responses.len() {
                return Err(io::Error::other("no more mock responses"));
            }
            let (expected_program, expected_args, (output, _)) = &self.responses[idx];
            assert_eq!(program, *expected_program, "unexpected program");
            let args_strings: Vec<String> = args
                .iter()
                .map(|s| s.to_string_lossy().into_owned())
                .collect();
            assert_eq!(args_strings, *expected_args, "unexpected args");
            *self.index.borrow_mut() += 1;
            output.clone().ok_or_else(|| io::Error::other("no output"))
        }
    }

    fn make_output(success: bool, stdout: &str) -> (Option<Output>, bool) {
        #[cfg(unix)]
        let status = {
            use std::os::unix::process::ExitStatusExt;
            std::process::ExitStatus::from_raw(if success { 0 } else { 1 })
        };

        #[cfg(windows)]
        let status = {
            use std::os::windows::process::ExitStatusExt;
            std::process::ExitStatus::from_raw(if success { 0 } else { 1 })
        };

        let output = Output {
            status,
            stdout: vec![],
            stderr: vec![],
        };
        let mut out = output;
        out.stdout = stdout.as_bytes().to_vec();
        (Some(out), success)
    }

    fn mock_resp(
        program: &str,
        args: &[&str],
        success: bool,
        stdout: &str,
    ) -> (String, Vec<String>, (Option<Output>, bool)) {
        (
            program.to_string(),
            args.iter().map(|s| s.to_string()).collect(),
            make_output(success, stdout),
        )
    }

    fn mock_resp_bytes(program: &str, args: &[&str], success: bool, stdout: &[u8]) -> MockResponse {
        let mut response = mock_resp(program, args, success, "");
        response.2 .0.as_mut().unwrap().stdout = stdout.to_vec();
        response
    }

    fn mock_exiftool(path: &str, success: bool, values: &[(&str, &str)]) -> MockResponse {
        let args: Vec<String> = exiftool_args(Path::new(path))
            .iter()
            .map(|arg| arg.to_string_lossy().into_owned())
            .collect();
        let args: Vec<&str> = args.iter().map(String::as_str).collect();
        let output = EXIFTOOL_DATE_KEYS
            .iter()
            .map(|(_, argument)| {
                values
                    .iter()
                    .find(|(candidate, _)| candidate == argument)
                    .map(|(_, value)| *value)
                    .unwrap_or("-")
            })
            .collect::<Vec<_>>()
            .join("\t");
        mock_resp("exiftool", &args, success, &output)
    }

    fn exiftool_argument_strings(path: &str) -> Vec<String> {
        exiftool_args(Path::new(path))
            .iter()
            .map(|arg| arg.to_string_lossy().into_owned())
            .collect()
    }

    fn mock_exiftool_output(path: &str, success: bool, output: &str) -> MockResponse {
        let args: Vec<String> = exiftool_args(Path::new(path))
            .iter()
            .map(|arg| arg.to_string_lossy().into_owned())
            .collect();
        let args: Vec<&str> = args.iter().map(String::as_str).collect();
        mock_resp("exiftool", &args, success, output)
    }

    fn mock_graphicsmagick(path: &str, success: bool, values: &[(&str, &str)]) -> MockResponse {
        let format = graphicsmagick_format();
        let output = GRAPHICSMAGICK_DATE_KEYS
            .iter()
            .map(|key| {
                values
                    .iter()
                    .find(|(candidate, _)| candidate == key)
                    .map(|(_, value)| *value)
                    .unwrap_or("")
            })
            .collect::<Vec<_>>()
            .join("\u{1f}");
        mock_resp(
            "gm",
            &["identify", "-format", &format, path],
            success,
            &output,
        )
    }

    fn mock_missing_exiftool(path: &str) -> MockResponse {
        let mut response = mock_exiftool(path, true, &[]);
        response.2 = (None, false);
        response
    }

    fn mock_missing_graphicsmagick(path: &str) -> MockResponse {
        let mut response = mock_graphicsmagick(path, true, &[]);
        response.2 = (None, false);
        response
    }

    fn mock_ffprobe(path: &str, success: bool, json_body: &str) -> MockResponse {
        mock_resp(
            "ffprobe",
            &[
                "-v",
                "quiet",
                "-print_format",
                "json",
                "-show_format",
                "-show_streams",
                path,
            ],
            success,
            json_body,
        )
    }

    fn mock_missing_ffprobe(path: &str) -> MockResponse {
        let mut response = mock_ffprobe(path, true, "");
        response.2 = (None, false);
        response
    }

    #[test]
    fn test_format_date_dashed() {
        assert_eq!(
            format_date_dashed("2016:06:05 20:40:00"),
            "2016-06-05-20-40-00"
        );
        assert_eq!(
            format_date_dashed("2016-06-05 20:40:00"),
            "2016-06-05-20-40-00"
        );
        assert_eq!(
            format_date_dashed("  2023:12:25  08:30:45  "),
            "2023-12-25--08-30-45"
        );
        assert_eq!(
            format_date_dashed("2024-01-01T12:00:00"),
            "2024-01-01T12-00-00"
        );
    }

    #[test]
    fn test_get_date_string_fixture() {
        let date = get_date_string("tests/fixtures/IMG_0640.JPG");
        assert!(date.is_some());
        assert_eq!(date.unwrap(), "2016-06-05-20-40-00");
    }

    #[test]
    fn test_get_date_string_non_existing() {
        let date = get_date_string("tests/-/not-existing.jpg");
        assert!(date.is_none());
    }

    #[test]
    fn test_get_date_string_with_valid_fixture() {
        let date = get_date_string("tests/fixtures/IMG_0640.JPG");
        assert!(date.is_some());
        let date_str = date.unwrap();
        assert!(Regex::new(r"^\d{4}-\d{2}-\d{2}-\d{2}-\d{2}-\d{2}$")
            .unwrap()
            .is_match(&date_str));
    }

    #[test]
    fn test_file_metadata_fallback() {
        let temp_dir = std::env::temp_dir();
        let test_file = temp_dir.join("test_date_fallback.txt");

        fs::write(&test_file, "test content").unwrap();

        let metadata = fs::metadata(&test_file).unwrap();
        let created = metadata.created().unwrap();
        let zoned = ZonedDateTime::try_from(created).unwrap();
        let expected = zoned.strftime("%Y-%m-%d-%H-%M-%S").to_string();

        let date = get_date_string(&test_file);
        assert!(date.is_some());
        assert_eq!(date.unwrap(), expected);

        fs::remove_file(&test_file).unwrap();
    }

    #[test]
    fn test_format_date_dashed_edge_cases() {
        assert_eq!(format_date_dashed(""), "");
        assert_eq!(format_date_dashed("no-dates-here"), "no-dates-here");
        assert_eq!(format_date_dashed("2023:01:01"), "2023-01-01");
        assert_eq!(format_date_dashed("2023-01-01"), "2023-01-01");
    }

    // MediaInfo tests
    #[test]
    fn test_mediainfo_command_fails() {
        let runner = MockRunner::new(vec![mock_resp("mediainfo", &["-f", "test.jpg"], false, "")]);
        let result = get_date_string_mediainfo("test.jpg", &runner);
        assert!(result.is_none());
    }

    #[test]
    fn test_mediainfo_no_date_lines() {
        let runner = MockRunner::new(vec![mock_resp(
            "mediainfo",
            &["-f", "test.jpg"],
            true,
            "General\nComplete name: test.jpg",
        )]);
        let result = get_date_string_mediainfo("test.jpg", &runner);
        assert!(result.is_none());
    }

    #[test]
    fn test_mediainfo_file_date_skipped() {
        let runner = MockRunner::new(vec![mock_resp(
            "mediainfo",
            &["-f", "test.jpg"],
            true,
            "File created date: 2023:01:01 12:00:00",
        )]);
        let result = get_date_string_mediainfo("test.jpg", &runner);
        assert!(result.is_none());
    }

    #[test]
    fn test_mediainfo_valid_date_found() {
        let runner = MockRunner::new(vec![mock_resp(
            "mediainfo",
            &["-f", "test.jpg"],
            true,
            "Encoded date: 2023:01:01 12:00:00",
        )]);
        let result = get_date_string_mediainfo("test.jpg", &runner);
        assert_eq!(result, Some("2023-01-01 12:00:00".to_string()));
    }

    // ExifTool tests
    #[test]
    fn test_exiftool_command_fails() {
        let runner = MockRunner::new(vec![mock_exiftool("test.jpg", false, &[])]);
        let result = get_date_string_exiftool("test.jpg", &runner);
        assert!(result.is_none());
    }

    #[test]
    fn test_exiftool_empty_output() {
        let runner = MockRunner::new(vec![mock_exiftool_output("test.jpg", true, "")]);
        let result = get_date_string_exiftool("test.jpg", &runner);
        assert!(result.is_none());
    }

    #[test]
    fn test_exiftool_with_timezone() {
        let runner = MockRunner::new(vec![mock_exiftool(
            "test.jpg",
            true,
            &[("-createdate", "2023:01:01 12:00:00+02:00")],
        )]);
        let result = get_date_string_exiftool("test.jpg", &runner);
        assert_eq!(result, Some("2023:01:01 12:00:00".to_string()));
    }

    #[test]
    fn test_exiftool_timezone_only_result_empty() {
        let runner = MockRunner::new(vec![mock_exiftool(
            "test.jpg",
            true,
            &[("-createdate", "+02:00")],
        )]);
        let result = get_date_string_exiftool("test.jpg", &runner);
        assert!(result.is_none());
    }

    #[test]
    fn test_exiftool_valid_date() {
        let runner = MockRunner::new(vec![mock_exiftool(
            "test.jpg",
            true,
            &[("-createdate", "2023:01:01 12:00:00")],
        )]);
        let result = get_date_string_exiftool("test.jpg", &runner);
        assert_eq!(result, Some("2023:01:01 12:00:00".to_string()));
    }

    #[test]
    fn test_exiftool_xmp_create_date() {
        let runner = MockRunner::new(vec![mock_exiftool(
            "test.jpg",
            true,
            &[("-xmp:createdate", "2024:05:06 07:08:09")],
        )]);

        let result = get_date_result_exiftool("test.jpg", &runner).unwrap();

        assert_eq!(result.date, "2024:05:06 07:08:09");
        assert_eq!(result.source, DateSource::new("exiftool", "XMP:CreateDate"));
        assert_eq!(runner.calls(), 1);
    }

    #[test]
    fn test_exiftool_parser_skips_invalid_values() {
        let output = format!(
            "unknown\t2024:05:06 07:08:09{}",
            "\t-".repeat(EXIFTOOL_DATE_KEYS.len() - 2)
        );

        let result = parse_exiftool_date(&output).unwrap();

        assert_eq!(result.date, "2024:05:06 07:08:09");
        assert_eq!(result.source, DateSource::new("exiftool", "XMP:CreateDate"));
    }

    #[test]
    fn test_exiftool_parser_rejects_truncated_output() {
        assert!(parse_exiftool_date("").is_none());
        assert!(parse_exiftool_date("not-a-date").is_none());
        assert!(parse_exiftool_date("+02:00").is_none());
        assert!(parse_exiftool_date("2023:13:99 25:61:61").is_none());
        assert!(parse_exiftool_date("2023:01:01 invalid").is_none());
        assert!(parse_exiftool_date("2023:01:01\nwarning").is_none());
        assert!(parse_exiftool_date("\0").is_none());
        assert!(parse_exiftool_date("999999999999999999").is_none());
    }

    #[test]
    fn test_exiftool_parser_handles_output_framing_variants() {
        for output in [
            "-\t2024:05:06 07:08:09\r\n",
            "-\t2024:05:06 07:08:09\tunexpected\textra\tfields\n",
            "-\t  2024:05:06 07:08:09  \t-\r\n",
        ] {
            let result = parse_exiftool_date(output).unwrap();
            assert_eq!(result.date, "2024:05:06 07:08:09");
            assert_eq!(result.source, DateSource::new("exiftool", "XMP:CreateDate"));
        }
    }

    #[test]
    fn test_exiftool_parser_preserves_priority_with_duplicate_dates() {
        let result = parse_exiftool_date("2025:01:02 03:04:05\t2024:01:02 03:04:05").unwrap();

        assert_eq!(result.date, "2025:01:02 03:04:05");
        assert_eq!(result.source, DateSource::new("exiftool", "CreateDate"));
    }

    #[test]
    fn test_exiftool_invalid_utf8_falls_back_without_panicking() {
        let args = exiftool_argument_strings("test.jpg");
        let arg_refs: Vec<&str> = args.iter().map(String::as_str).collect();
        let runner = MockRunner::new(vec![mock_resp_bytes(
            "exiftool",
            &arg_refs,
            true,
            b"\xFF\xFE\t2024:05:06 07:08:09",
        )]);

        let result = get_date_result_exiftool("test.jpg", &runner).unwrap();

        assert_eq!(result.date, "2024:05:06 07:08:09");
        assert_eq!(result.source, DateSource::new("exiftool", "XMP:CreateDate"));
    }

    // GraphicsMagick tests
    #[test]
    fn test_gm_command_fails() {
        let runner = MockRunner::new(vec![mock_graphicsmagick("test.jpg", false, &[])]);
        let result = get_date_string_graphicsmagick("test.jpg", &runner);
        assert!(result.is_none());
    }

    #[test]
    fn test_gm_empty_output() {
        let runner = MockRunner::new(vec![mock_graphicsmagick("test.jpg", true, &[])]);
        let result = get_date_string_graphicsmagick("test.jpg", &runner);
        assert!(result.is_none());
    }

    #[test]
    fn test_gm_valid_date() {
        let runner = MockRunner::new(vec![mock_graphicsmagick(
            "test.jpg",
            true,
            &[("EXIF:DateTime", "2023:01:01 12:00:00")],
        )]);
        let result = get_date_string_graphicsmagick("test.jpg", &runner);
        assert_eq!(result, Some("2023:01:01 12:00:00".to_string()));
        assert_eq!(runner.calls(), 1);
    }

    #[test]
    fn test_graphicsmagick_parser_skips_invalid_values() {
        let result =
            parse_graphicsmagick_date("not-a-date\u{1f}2024:05:06 07:08:09\u{1f}\u{1f}\u{1f}")
                .unwrap();

        assert_eq!(result.date, "2024:05:06 07:08:09");
        assert_eq!(
            result.source,
            DateSource::new("graphicsmagick", "EXIF:DateTimeOriginal")
        );
    }

    #[test]
    fn test_graphicsmagick_parser_rejects_malformed_output() {
        assert!(parse_graphicsmagick_date("").is_none());
        assert!(parse_graphicsmagick_date("not-a-date").is_none());
        assert!(parse_graphicsmagick_date("+02:00").is_none());
        assert!(parse_graphicsmagick_date("2023:02:30 12:00:00").is_none());
        assert!(parse_graphicsmagick_date("20230101garbage").is_none());
        assert!(parse_graphicsmagick_date("2023:01:01\nwarning").is_none());
        assert!(parse_graphicsmagick_date("\0").is_none());
        assert!(parse_graphicsmagick_date("999999999999999999").is_none());
    }

    #[test]
    fn test_graphicsmagick_parser_handles_output_framing_variants() {
        for output in [
            "\u{1f}2024:05:06 07:08:09\n",
            "\u{1f}2024:05:06 07:08:09\u{1f}unexpected\u{1f}extra",
            "\u{1f}  2024:05:06 07:08:09  \u{1f}",
        ] {
            let result = parse_graphicsmagick_date(output).unwrap();
            assert_eq!(result.date, "2024:05:06 07:08:09");
            assert_eq!(
                result.source,
                DateSource::new("graphicsmagick", "EXIF:DateTimeOriginal")
            );
        }
    }

    #[test]
    fn test_graphicsmagick_parser_preserves_priority_with_duplicate_dates() {
        let result =
            parse_graphicsmagick_date("2025:01:02 03:04:05\u{1f}2024:01:02 03:04:05").unwrap();

        assert_eq!(result.date, "2025:01:02 03:04:05");
        assert_eq!(
            result.source,
            DateSource::new("graphicsmagick", "EXIF:DateTime")
        );
    }

    #[test]
    fn test_graphicsmagick_invalid_utf8_falls_back_without_panicking() {
        let format = graphicsmagick_format();
        let runner = MockRunner::new(vec![mock_resp_bytes(
            "gm",
            &["identify", "-format", &format, "test.jpg"],
            true,
            b"\xFF\xFE\x1F2024:05:06 07:08:09",
        )]);

        let result = get_date_result_graphicsmagick("test.jpg", &runner).unwrap();

        assert_eq!(result.date, "2024:05:06 07:08:09");
        assert_eq!(
            result.source,
            DateSource::new("graphicsmagick", "EXIF:DateTimeOriginal")
        );
    }

    // ffprobe tests
    #[test]
    fn test_ffprobe_command_fails() {
        let runner = MockRunner::new(vec![mock_ffprobe("test.mp4", false, "")]);
        let result = get_date_string_ffprobe("test.mp4", &runner);
        assert!(result.is_none());
    }

    #[test]
    fn test_ffprobe_invalid_json() {
        let runner = MockRunner::new(vec![mock_ffprobe("test.mp4", true, "not valid json")]);
        let result = get_date_string_ffprobe("test.mp4", &runner);
        assert!(result.is_none());
    }

    #[test]
    fn test_ffprobe_no_tags() {
        let runner = MockRunner::new(vec![mock_ffprobe("test.mp4", true, "{}")]);
        let result = get_date_string_ffprobe("test.mp4", &runner);
        assert!(result.is_none());
    }

    #[test]
    fn test_ffprobe_format_creation_time() {
        let json = r#"{"format":{"tags":{"creation_time":"2023-01-01T12:00:00.000000Z"}}}"#;
        let runner = MockRunner::new(vec![mock_ffprobe("test.mp4", true, json)]);
        let result = get_date_result_ffprobe("test.mp4", &runner).unwrap();
        assert_eq!(result.date, "2023-01-01T12:00:00");
        assert_eq!(
            result.source,
            DateSource::new("ffprobe", "format.tags.creation_time")
        );
    }

    #[test]
    fn test_ffprobe_format_date_fallback() {
        let json = r#"{"format":{"tags":{"date":"2022:06:15 10:30:00"}}}"#;
        let runner = MockRunner::new(vec![mock_ffprobe("test.mp4", true, json)]);
        let result = get_date_result_ffprobe("test.mp4", &runner).unwrap();
        assert_eq!(result.date, "2022:06:15 10:30:00");
        assert_eq!(
            result.source,
            DateSource::new("ffprobe", "format.tags.date")
        );
    }

    #[test]
    fn test_ffprobe_stream_creation_time() {
        let json = r#"{"format":{"tags":{}},"streams":[{"tags":{"creation_time":"2021-05-05T08:00:00.000000Z"}}]}"#;
        let runner = MockRunner::new(vec![mock_ffprobe("test.mp4", true, json)]);
        let result = get_date_result_ffprobe("test.mp4", &runner).unwrap();
        assert_eq!(result.date, "2021-05-05T08:00:00");
        assert_eq!(
            result.source,
            DateSource::new("ffprobe", "streams[0].tags.creation_time")
        );
    }

    #[test]
    fn test_ffprobe_stream_date_fallback() {
        let json = r#"{"format":{"tags":{}},"streams":[{"tags":{"date":"2020:03:03 03:03:03"}}]}"#;
        let runner = MockRunner::new(vec![mock_ffprobe("test.mp4", true, json)]);
        let result = get_date_result_ffprobe("test.mp4", &runner).unwrap();
        assert_eq!(result.date, "2020:03:03 03:03:03");
        assert_eq!(
            result.source,
            DateSource::new("ffprobe", "streams[0].tags.date")
        );
    }

    #[test]
    fn test_ffprobe_iso8601_trailing_z_stripped() {
        let json = r#"{"format":{"tags":{"creation_time":"2023-07-04T15:30:00.000000Z"}}}"#;
        let result = parse_ffprobe_date(json).unwrap();
        assert_eq!(result.date, "2023-07-04T15:30:00");
    }

    #[test]
    fn test_ffprobe_timezone_offset_stripped() {
        let json = r#"{"format":{"tags":{"creation_time":"2023-01-01T12:00:00+05:30"}}}"#;
        let result = parse_ffprobe_date(json).unwrap();
        assert_eq!(result.date, "2023-01-01T12:00:00");
    }

    #[test]
    fn test_ffprobe_invalid_date_values() {
        for bad in &["N/A", "", "0000-00-00T00:00:00.000000Z"] {
            let json = format!(r#"{{"format":{{"tags":{{"creation_time":"{}"}}}}}}"#, bad);
            assert!(
                parse_ffprobe_date(&json).is_none(),
                "expected None for {:?}",
                bad
            );
        }
    }

    #[test]
    fn test_ffprobe_priority_highest_key_wins() {
        let json = r#"{"format":{"tags":{"creation_time":"2023-01-01T12:00:00Z","date":"2022:06:15 10:30:00"}}}"#;
        let result = parse_ffprobe_date(json).unwrap();
        assert_eq!(result.date, "2023-01-01T12:00:00");
        assert_eq!(
            result.source,
            DateSource::new("ffprobe", "format.tags.creation_time")
        );
    }

    #[test]
    fn test_ffprobe_alternate_tags_and_stream_fallback() {
        let json = r#"{"format":{"tags":{"creation_time":"invalid","com.apple.quicktime.creationdate":"2023-07-04T15:30:00.123+03:00"}},"streams":[{"tags":{"date":"2020-01-02"}}]}"#;
        let result = parse_ffprobe_date(json).unwrap();
        assert_eq!(result.date, "2023-07-04T15:30:00");
        assert_eq!(
            result.source,
            DateSource::new("ffprobe", "format.tags.com.apple.quicktime.creationdate")
        );

        let json = r#"{"format":{"tags":{}},"streams":[{},{"tags":{"DATE":"2021-05-06"}}]}"#;
        let result = parse_ffprobe_date(json).unwrap();
        assert_eq!(result.date, "2021-05-06");
        assert_eq!(
            result.source,
            DateSource::new("ffprobe", "streams[1].tags.DATE")
        );
    }

    #[test]
    fn test_ffprobe_matroska_date_tags_and_priority() {
        let json = r#"{"format":{"tags":{"DATE_RELEASED":"2024-01-01","DATE_ENCODED":"2023-07-05 10:00:00","DATE_RECORDED":"2023-07-04 15:30:00.123"}}}"#;
        let result = parse_ffprobe_date(json).unwrap();
        assert_eq!(result.date, "2023-07-04 15:30:00");
        assert_eq!(
            result.source,
            DateSource::new("ffprobe", "format.tags.DATE_RECORDED")
        );

        let json =
            r#"{"format":{"tags":{"creation_time":"2022-01-01","DATE_RECORDED":"2023-07-04"}}}"#;
        assert_eq!(
            parse_ffprobe_date(json).unwrap().source.key,
            "format.tags.creation_time"
        );
    }

    #[test]
    fn test_ffprobe_matroska_date_tag_fallbacks() {
        let json = r#"{"streams":[{},{"tags":{"DATE_RECORDED":"invalid","date_encoded":"2023-07-05 10:00:00","DATE_RELEASED":"2024-01-01"}}]}"#;
        let result = parse_ffprobe_date(json).unwrap();
        assert_eq!(result.date, "2023-07-05 10:00:00");
        assert_eq!(
            result.source,
            DateSource::new("ffprobe", "streams[1].tags.date_encoded")
        );

        let json = r#"{"format":{"tags":{"DATE_ENCODED":"invalid","DATE_RELEASED":"2024-01-01"}}}"#;
        let result = parse_ffprobe_date(json).unwrap();
        assert_eq!(result.date, "2024-01-01");
        assert_eq!(result.source.key, "format.tags.DATE_RELEASED");
        assert!(parse_ffprobe_date(r#"{"format":{"tags":{"DATE_RELEASED":"2024"}}}"#).is_none());
    }

    #[test]
    fn test_get_date_result_uses_ffprobe() {
        let (file, p) = temp_file("test_uses_ffprobe.mp4");
        let json = r#"{"format":{"tags":{"creation_time":"2024-08-08T08:08:08.000000Z"}}}"#;
        let runner = MockRunner::new(vec![
            mock_missing("mediainfo", &["-f", &p]),
            mock_missing_exiftool(&p),
            mock_missing_graphicsmagick(&p),
            mock_ffprobe(&p, true, json),
        ]);
        let result = get_date_result_with_runner(&file, &runner).unwrap();
        assert_eq!(result.date, "2024-08-08T08-08-08");
        assert_eq!(
            result.source,
            DateSource::new("ffprobe", "format.tags.creation_time")
        );
        fs::remove_file(&file).unwrap();
    }

    // Integration tests for get_date_string_with_runner
    #[test]
    fn test_get_date_string_mediainfo_priority() {
        let temp_dir = std::env::temp_dir();
        let test_file = temp_dir.join("test_mediainfo_priority.jpg");
        fs::write(&test_file, "test").unwrap();
        let path_str = test_file.to_string_lossy().to_string();

        let runner = MockRunner::new(vec![mock_resp(
            "mediainfo",
            &["-f", &path_str],
            true,
            "Encoded date: 2023:01:01 12:00:00",
        )]);
        let result = get_date_string_with_runner(&test_file, &runner);
        assert_eq!(result, Some("2023-01-01-12-00-00".to_string()));

        fs::remove_file(&test_file).unwrap();
    }

    #[test]
    fn test_get_date_result_reports_mediainfo_key() {
        let temp_dir = std::env::temp_dir();
        let test_file = temp_dir.join("test_mediainfo_source.jpg");
        fs::write(&test_file, "test").unwrap();
        let path_str = test_file.to_string_lossy().to_string();
        let runner = MockRunner::new(vec![mock_resp(
            "mediainfo",
            &["-f", &path_str],
            true,
            "Encoded date: 2023:01:01 12:00:00",
        )]);

        let result = get_date_result_with_runner(&test_file, &runner).unwrap();

        assert_eq!(result.date, "2023-01-01-12-00-00");
        assert_eq!(result.source, DateSource::new("mediainfo", "Encoded date"));
        assert_eq!(result.source.to_string(), "[mediainfo: Encoded date]");
        fs::remove_file(&test_file).unwrap();
    }

    #[test]
    fn test_get_date_result_uses_exiftool_non_created_key() {
        let temp_dir = std::env::temp_dir();
        let test_file = temp_dir.join("test_exiftool_non_created.jpg");
        fs::write(&test_file, "test").unwrap();
        let path_str = test_file.to_string_lossy().to_string();
        let runner = MockRunner::new(vec![
            mock_missing("mediainfo", &["-f", &path_str]),
            mock_exiftool(
                &path_str,
                true,
                &[("-datetimeoriginal", "2023:02:03 04:05:06")],
            ),
        ]);

        let result = get_date_result_with_runner(&test_file, &runner).unwrap();

        assert_eq!(result.date, "2023-02-03-04-05-06");
        assert_eq!(
            result.source,
            DateSource::new("exiftool", "DateTimeOriginal")
        );
        fs::remove_file(&test_file).unwrap();
    }

    #[test]
    fn test_get_date_result_uses_graphicsmagick_non_created_key() {
        let temp_dir = std::env::temp_dir();
        let test_file = temp_dir.join("test_gm_non_created.jpg");
        fs::write(&test_file, "test").unwrap();
        let path_str = test_file.to_string_lossy().to_string();
        let runner = MockRunner::new(vec![
            mock_missing("mediainfo", &["-f", &path_str]),
            mock_exiftool(&path_str, false, &[]),
            mock_graphicsmagick(
                &path_str,
                true,
                &[("EXIF:DateTimeOriginal", "2023:04:05 06:07:08")],
            ),
        ]);

        let result = get_date_result_with_runner(&test_file, &runner).unwrap();

        assert_eq!(result.date, "2023-04-05-06-07-08");
        assert_eq!(
            result.source,
            DateSource::new("graphicsmagick", "EXIF:DateTimeOriginal")
        );
        fs::remove_file(&test_file).unwrap();
    }

    #[test]
    fn test_get_date_string_exiftool_fallback() {
        let temp_dir = std::env::temp_dir();
        let test_file = temp_dir.join("test_exiftool_fallback.jpg");
        fs::write(&test_file, "test").unwrap();
        let path_str = test_file.to_string_lossy().to_string();

        let runner = MockRunner::new(vec![
            mock_resp(
                "mediainfo",
                &["-f", &path_str],
                true,
                "General\nComplete name: test.jpg",
            ),
            mock_exiftool(&path_str, true, &[("-createdate", "2023:01:01 12:00:00")]),
        ]);
        let result = get_date_string_with_runner(&test_file, &runner);
        assert_eq!(result, Some("2023-01-01-12-00-00".to_string()));

        fs::remove_file(&test_file).unwrap();
    }

    #[test]
    fn test_get_date_string_gm_fallback() {
        let temp_dir = std::env::temp_dir();
        let test_file = temp_dir.join("test_gm_fallback.jpg");
        fs::write(&test_file, "test").unwrap();
        let path_str = test_file.to_string_lossy().to_string();

        let mut responses = vec![mock_resp(
            "mediainfo",
            &["-f", &path_str],
            true,
            "General\nComplete name: test.jpg",
        )];
        responses.push(mock_exiftool(&path_str, true, &[]));
        responses.push(mock_graphicsmagick(
            &path_str,
            true,
            &[("EXIF:DateTime", "2023:01:01 12:00:00")],
        ));
        let runner = MockRunner::new(responses);
        let result = get_date_string_with_runner(&test_file, &runner);
        assert_eq!(result, Some("2023-01-01-12-00-00".to_string()));

        fs::remove_file(&test_file).unwrap();
    }

    #[test]
    fn test_get_date_string_all_tools_fail_uses_fallback() {
        let temp_dir = std::env::temp_dir();
        let test_file = temp_dir.join("test_all_fail.txt");
        fs::write(&test_file, "test").unwrap();
        let path_str = test_file.to_string_lossy().to_string();

        let mut responses = vec![mock_resp(
            "mediainfo",
            &["-f", &path_str],
            true,
            "General\nComplete name: test.jpg",
        )];
        responses.push(mock_exiftool(&path_str, true, &[]));
        responses.push(mock_graphicsmagick(&path_str, true, &[]));
        responses.push(mock_ffprobe(&path_str, false, ""));
        let runner = MockRunner::new(responses);
        let result = get_date_string_with_runner(&test_file, &runner);
        assert!(result.is_some());
        let date_str = result.unwrap();
        assert!(Regex::new(r"^\d{4}-\d{2}-\d{2}-\d{2}-\d{2}-\d{2}$")
            .unwrap()
            .is_match(&date_str));

        fs::remove_file(&test_file).unwrap();
    }

    #[test]
    fn test_get_date_string_mediainfo_invalid_format_skips() {
        let temp_dir = std::env::temp_dir();
        let test_file = temp_dir.join("test_invalid_format.jpg");
        fs::write(&test_file, "test").unwrap();
        let path_str = test_file.to_string_lossy().to_string();

        let runner = MockRunner::new(vec![
            mock_resp(
                "mediainfo",
                &["-f", &path_str],
                true,
                "Encoded date: not-a-date",
            ),
            mock_exiftool(&path_str, true, &[("-createdate", "2023:01:01 12:00:00")]),
        ]);
        let result = get_date_string_with_runner(&test_file, &runner);
        assert_eq!(result, Some("2023-01-01-12-00-00".to_string()));

        fs::remove_file(&test_file).unwrap();
    }

    #[test]
    fn test_get_date_string_exiftool_not_starting_with_number() {
        let temp_dir = std::env::temp_dir();
        let test_file = temp_dir.join("test_exiftool_nan.jpg");
        fs::write(&test_file, "test").unwrap();
        let path_str = test_file.to_string_lossy().to_string();

        let mut responses = vec![mock_resp(
            "mediainfo",
            &["-f", &path_str],
            true,
            "General\nComplete name: test.jpg",
        )];
        responses.push(mock_exiftool(
            &path_str,
            true,
            &[("-createdate", "unknown date")],
        ));
        responses.push(mock_graphicsmagick(
            &path_str,
            true,
            &[("EXIF:DateTime", "2023:01:01 12:00:00")],
        ));
        let runner = MockRunner::new(responses);
        let result = get_date_string_with_runner(&test_file, &runner);
        assert_eq!(result, Some("2023-01-01-12-00-00".to_string()));

        fs::remove_file(&test_file).unwrap();
    }

    #[test]
    fn test_get_date_string_gm_not_starting_with_number() {
        let temp_dir = std::env::temp_dir();
        let test_file = temp_dir.join("test_gm_nan.jpg");
        fs::write(&test_file, "test").unwrap();
        let path_str = test_file.to_string_lossy().to_string();

        let mut responses = vec![mock_resp(
            "mediainfo",
            &["-f", &path_str],
            true,
            "General\nComplete name: test.jpg",
        )];
        responses.push(mock_exiftool(&path_str, true, &[]));
        responses.push(mock_graphicsmagick(
            &path_str,
            true,
            &[("EXIF:DateTime", "unknown")],
        ));
        let runner = MockRunner::new(responses);
        let result = get_date_string_with_runner(&test_file, &runner);
        assert!(result.is_some());
        let date_str = result.unwrap();
        assert!(Regex::new(r"^\d{4}-\d{2}-\d{2}-\d{2}-\d{2}-\d{2}$")
            .unwrap()
            .is_match(&date_str));

        fs::remove_file(&test_file).unwrap();
    }

    #[test]
    fn test_get_date_string_final_none_when_no_metadata() {
        let runner = MockRunner::new(Vec::new());
        let result = get_date_string_with_runner("nonexistent.jpg", &runner);
        assert!(result.is_none());
    }

    #[test]
    fn test_parser_error_does_not_block_next_file() {
        let (first, first_path) = temp_file("test_parser_error_first.jpg");
        let (second, second_path) = temp_file("test_parser_error_second.jpg");
        let runner = MockRunner::new(vec![
            mock_resp(
                "mediainfo",
                &["-f", &first_path],
                true,
                "General\nComplete name: first.jpg",
            ),
            mock_exiftool_output(&first_path, true, "not-a-date"),
            mock_graphicsmagick(&first_path, true, &[("EXIF:DateTime", "also-not-a-date")]),
            mock_ffprobe(&first_path, false, ""),
            mock_resp(
                "mediainfo",
                &["-f", &second_path],
                true,
                "Recorded date: 2025:06:07 08:09:10",
            ),
        ]);

        assert!(get_date_result_with_runner(&first, &runner).is_some());
        let second_result = get_date_result_with_runner(&second, &runner).unwrap();

        assert_eq!(second_result.date, "2025-06-07-08-09-10");
        assert_eq!(
            second_result.source,
            DateSource::new("mediainfo", "Recorded date")
        );
        fs::remove_file(&first).unwrap();
        fs::remove_file(&second).unwrap();
    }

    /// Response for a tool that is not installed: the runner returns an error.
    fn mock_missing(program: &str, args: &[&str]) -> (String, Vec<String>, (Option<Output>, bool)) {
        (
            program.to_string(),
            args.iter().map(|s| s.to_string()).collect(),
            (None, false),
        )
    }

    fn temp_file(name: &str) -> (std::path::PathBuf, String) {
        let path = std::env::temp_dir().join(name);
        fs::write(&path, "test").unwrap();
        let path_str = path.to_string_lossy().to_string();
        (path, path_str)
    }

    // Tool not installed
    #[test]
    fn test_mediainfo_not_available() {
        let runner = MockRunner::new(vec![mock_missing("mediainfo", &["-f", "test.jpg"])]);
        assert!(get_date_string_mediainfo("test.jpg", &runner).is_none());
    }

    #[test]
    fn test_exiftool_not_available() {
        let runner = MockRunner::new(vec![mock_missing_exiftool("test.jpg")]);
        assert!(get_date_string_exiftool("test.jpg", &runner).is_none());
    }

    #[test]
    fn test_gm_not_available() {
        let runner = MockRunner::new(vec![mock_missing_graphicsmagick("test.jpg")]);
        assert!(get_date_string_graphicsmagick("test.jpg", &runner).is_none());
    }

    // Output parsing when the tool is available
    #[test]
    fn test_mediainfo_picks_earliest_date() {
        let runner = MockRunner::new(vec![mock_resp(
            "mediainfo",
            &["-f", "test.jpg"],
            true,
            "Encoded date: 2023:05:01 10:00:00\nTagged date: 2021:02:03 04:05:06\nMastered date: 2022-01-01 00:00:00",
        )]);
        let result = get_date_string_mediainfo("test.jpg", &runner);
        assert_eq!(result, Some("2021-02-03 04:05:06".to_string()));
    }

    #[test]
    fn test_mediainfo_iso_t_separator() {
        let runner = MockRunner::new(vec![mock_resp(
            "mediainfo",
            &["-f", "test.jpg"],
            true,
            "Recorded date: 2020-07-08T09:10:11",
        )]);
        let result = get_date_string_mediainfo("test.jpg", &runner);
        assert_eq!(result, Some("2020-07-08 09:10:11".to_string()));
    }

    #[test]
    fn test_mediainfo_ignores_epoch_and_invalid_dates() {
        let runner = MockRunner::new(vec![mock_resp(
            "mediainfo",
            &["-f", "test.jpg"],
            true,
            "Encoded date: 1970:01:01 00:00:00\nTagged date: 2023:13:45 25:61:61",
        )]);
        assert!(get_date_string_mediainfo("test.jpg", &runner).is_none());
    }

    #[test]
    fn test_exiftool_with_negative_timezone() {
        let runner = MockRunner::new(vec![mock_exiftool(
            "test.jpg",
            true,
            &[("-createdate", "2023:01:01 12:00:00-05:00")],
        )]);
        let result = get_date_string_exiftool("test.jpg", &runner);
        assert_eq!(result, Some("2023:01:01 12:00:00".to_string()));
    }

    #[test]
    fn test_gm_output_is_trimmed() {
        let runner = MockRunner::new(vec![mock_graphicsmagick(
            "test.jpg",
            true,
            &[("EXIF:DateTime", "  2023:01:01 12:00:00\n")],
        )]);
        let result = get_date_string_graphicsmagick("test.jpg", &runner);
        assert_eq!(result, Some("2023:01:01 12:00:00".to_string()));
    }

    // Fallback chain when the primary tool is not available
    #[test]
    fn test_get_date_string_mediainfo_missing_uses_exiftool() {
        let (file, p) = temp_file("test_chain_mi_missing.jpg");
        let runner = MockRunner::new(vec![
            mock_missing("mediainfo", &["-f", &p]),
            mock_exiftool(&p, true, &[("-createdate", "2023:01:01 12:00:00")]),
        ]);
        let result = get_date_string_with_runner(&file, &runner);
        assert_eq!(result, Some("2023-01-01-12-00-00".to_string()));
        fs::remove_file(&file).unwrap();
    }

    #[test]
    fn test_get_date_string_mediainfo_and_exiftool_missing_uses_gm() {
        let (file, p) = temp_file("test_chain_mi_et_missing.jpg");
        let runner = MockRunner::new(vec![
            mock_missing("mediainfo", &["-f", &p]),
            mock_missing_exiftool(&p),
            mock_graphicsmagick(&p, true, &[("EXIF:DateTime", "2022:02:02 02:02:02")]),
        ]);
        let result = get_date_string_with_runner(&file, &runner);
        assert_eq!(result, Some("2022-02-02-02-02-02".to_string()));
        fs::remove_file(&file).unwrap();
    }

    #[test]
    fn test_get_date_string_mediainfo_fails_exiftool_missing_uses_gm() {
        let (file, p) = temp_file("test_chain_mi_fail_et_missing.jpg");
        let runner = MockRunner::new(vec![
            mock_resp("mediainfo", &["-f", &p], false, ""),
            mock_missing_exiftool(&p),
            mock_graphicsmagick(&p, true, &[("EXIF:DateTime", "2021:03:03 03:03:03")]),
        ]);
        let result = get_date_string_with_runner(&file, &runner);
        assert_eq!(result, Some("2021-03-03-03-03-03".to_string()));
        fs::remove_file(&file).unwrap();
    }

    #[test]
    fn test_get_date_string_exiftool_wins_over_gm() {
        let (file, p) = temp_file("test_chain_et_over_gm.jpg");
        // gm has no response queued; reaching it would return an error and fail the assertion.
        let runner = MockRunner::new(vec![
            mock_missing("mediainfo", &["-f", &p]),
            mock_exiftool(&p, true, &[("-createdate", "2024:04:04 04:04:04+01:00")]),
        ]);
        let result = get_date_string_with_runner(&file, &runner);
        assert_eq!(result, Some("2024-04-04-04-04-04".to_string()));
        fs::remove_file(&file).unwrap();
    }

    #[test]
    fn test_get_date_string_all_tools_missing_uses_file_metadata() {
        let (file, p) = temp_file("test_chain_all_missing.jpg");
        let runner = MockRunner::new(vec![
            mock_missing("mediainfo", &["-f", &p]),
            mock_missing_exiftool(&p),
            mock_missing_graphicsmagick(&p),
            mock_missing_ffprobe(&p),
        ]);
        let result = get_date_string_with_runner(&file, &runner).unwrap();
        assert!(Regex::new(r"^\d{4}-\d{2}-\d{2}-\d{2}-\d{2}-\d{2}$")
            .unwrap()
            .is_match(&result));
        fs::remove_file(&file).unwrap();
    }

    #[cfg(unix)]
    #[test]
    fn test_non_utf8_path_handling() {
        use std::os::unix::ffi::OsStrExt;
        let non_utf8_bytes = b"test_\xFF\xFE.jpg";
        let non_utf8_path = Path::new(OsStr::from_bytes(non_utf8_bytes));
        let path_str = non_utf8_path.to_string_lossy().to_string();

        let runner = MockRunner::new(vec![mock_resp(
            "mediainfo",
            &["-f", &path_str],
            true,
            "Recorded date: 2023-05-01 10:20:30",
        )]);

        let result = get_date_string_mediainfo(non_utf8_path, &runner);
        assert_eq!(result, Some("2023-05-01 10:20:30".to_string()));
    }

    #[cfg(windows)]
    #[test]
    fn test_non_utf8_path_handling_windows() {
        use std::ffi::OsString;
        use std::os::windows::ffi::OsStringExt;
        let wide = [
            0x0074, 0x0065, 0x0073, 0x0074, 0xD800, 0x002E, 0x006A, 0x0070, 0x0067,
        ];
        let os_str = OsString::from_wide(&wide);
        let non_utf8_path = Path::new(&os_str);
        let path_str = non_utf8_path.to_string_lossy().to_string();

        let runner = MockRunner::new(vec![mock_resp(
            "mediainfo",
            &["-f", &path_str],
            true,
            "Recorded date: 2023-05-01 10:20:30",
        )]);

        let result = get_date_string_mediainfo(non_utf8_path, &runner);
        assert_eq!(result, Some("2023-05-01 10:20:30".to_string()));
    }

    #[test]
    fn test_resolve_file_time_prefers_created() {
        let created = std::time::UNIX_EPOCH + std::time::Duration::from_secs(100);
        let modified = std::time::UNIX_EPOCH + std::time::Duration::from_secs(200);
        let (got, _) =
            resolve_file_time_with_source(Ok(created), Ok(modified), std::time::UNIX_EPOCH);
        assert_eq!(got, created);
    }

    #[test]
    fn test_resolve_file_time_falls_back_to_modified() {
        let modified = std::time::UNIX_EPOCH + std::time::Duration::from_secs(200);
        let (got, _) = resolve_file_time_with_source(
            Err(io::Error::other("no created")),
            Ok(modified),
            std::time::UNIX_EPOCH,
        );
        assert_eq!(got, modified);
    }

    #[test]
    fn test_resolve_file_time_falls_back_to_now() {
        let now = std::time::UNIX_EPOCH + std::time::Duration::from_secs(300);
        let (got, _) = resolve_file_time_with_source(
            Err(io::Error::other("no created")),
            Err(io::Error::other("no modified")),
            now,
        );
        assert_eq!(got, now);
    }

    #[test]
    fn test_resolve_file_time_reports_exact_source() {
        let created = std::time::UNIX_EPOCH + std::time::Duration::from_secs(100);
        let modified = std::time::UNIX_EPOCH + std::time::Duration::from_secs(200);
        let now = std::time::UNIX_EPOCH + std::time::Duration::from_secs(300);

        let (_, source_created) = resolve_file_time_with_source(Ok(created), Ok(modified), now);
        let (_, source_modified) =
            resolve_file_time_with_source(Err(io::Error::other("no created")), Ok(modified), now);
        let (_, source_current) = resolve_file_time_with_source(
            Err(io::Error::other("no created")),
            Err(io::Error::other("no modified")),
            now,
        );

        assert_eq!(source_created, "created");
        assert_eq!(source_modified, "modified");
        assert_eq!(source_current, "current time");
    }
}
#[test]
fn public_extracted_date_helpers_preserve_valid_values() {
    assert_eq!(
        normalize_extracted_date("2025:07:14 12:00:00"),
        "2025-07-14-12-00-00"
    );
    assert_eq!(
        parse_extracted_date(" 2025:07:14 12:00:00+02:00 "),
        Some("2025:07:14 12:00:00".to_string())
    );
}
