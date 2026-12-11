use assert_cmd::Command;
use predicates::prelude::*;
use std::fs;
use tempfile::tempdir;

#[test]
fn benchmark_writes_three_csv_reports_without_external_tools() {
    let output = tempdir().unwrap();
    let mut command = Command::cargo_bin("image-flatify-bench").unwrap();
    command
        .args([
            "tests/fixtures",
            "--probes",
            "filesystem,filesystem",
            "--warmups",
            "0",
            "--rounds",
            "2",
            "--output",
        ])
        .arg(output.path())
        .assert()
        .success()
        .stdout(predicate::str::contains("Benchmarked 1 media file(s)"))
        .stdout(predicate::str::contains("benchmark-raw.csv"));

    let raw = fs::read_to_string(output.path().join("benchmark-raw.csv")).unwrap();
    assert!(raw.starts_with(
        "file,size_bytes,probe,version,round,status,elapsed_ns,date,source_tool,source_key,error"
    ));
    assert_eq!(raw.lines().count(), 3);
    assert!(output.path().join("benchmark-aggregate.csv").exists());
    assert!(output.path().join("benchmark-agreement.csv").exists());
}

#[test]
fn benchmark_rejects_an_empty_directory() {
    let input = tempdir().unwrap();
    let mut command = Command::cargo_bin("image-flatify-bench").unwrap();
    command
        .arg(input.path())
        .args(["--probes", "filesystem"])
        .assert()
        .failure()
        .stderr(predicate::str::contains(
            "no supported media files were found",
        ));
}

#[test]
fn benchmark_rejects_zero_rounds() {
    let output = tempdir().unwrap();
    let mut command = Command::cargo_bin("image-flatify-bench").unwrap();
    command
        .args([
            "tests/fixtures",
            "--probes",
            "filesystem",
            "--rounds",
            "0",
            "--output",
        ])
        .arg(output.path())
        .assert()
        .failure()
        .stderr(predicate::str::contains(
            "measured rounds must be greater than zero",
        ));
}

#[test]
fn benchmark_prints_unavailable_probes() {
    let output = tempdir().unwrap();
    let mut command = Command::cargo_bin("image-flatify-bench").unwrap();
    command
        .env("PATH", "")
        .args([
            "tests/fixtures",
            "--probes",
            "mediainfo",
            "--warmups",
            "0",
            "--rounds",
            "1",
            "--output",
        ])
        .arg(output.path())
        .assert()
        .success()
        .stdout(predicate::str::contains("Unavailable probes: mediainfo"));
}

#[test]
fn benchmark_rejects_image_flatify_probe() {
    let mut command = Command::cargo_bin("image-flatify-bench").unwrap();
    command
        .args(["tests/fixtures", "--probes", "image-flatify"])
        .assert()
        .failure()
        .stderr(predicate::str::contains("invalid value"));
}
