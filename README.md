# image-flatify

> Take a directory, search image files recursively and rename them based on their creation time, producing a flat directory

[![Rust CI](https://github.com/paazmaya/image-flatify/actions/workflows/linting-and-unit-testing.yml/badge.svg)](https://github.com/paazmaya/image-flatify/actions/workflows/linting-and-unit-testing.yml)
[![codecov](https://codecov.io/gh/paazmaya/image-flatify/branch/main/graph/badge.svg)](https://codecov.io/gh/paazmaya/image-flatify)
[![FOSSA Status](https://app.fossa.io/api/projects/git%2Bgithub.com%2Fpaazmaya%2Fimage-flatify.svg?type=shield)](https://app.fossa.io/projects/git%2Bgithub.com%2Fpaazmaya%2Fimage-flatify?ref=badge_shield)
[![Code Smells](https://sonarcloud.io/api/project_badges/measure?project=paazmaya_image-flatify&metric=code_smells)](https://sonarcloud.io/dashboard?id=paazmaya_image-flatify)

Got so fed up with mobile devices creating image files named `DCIM_01.JPG`
or similar, hence having the same filenames after importing them to my
computer.

One annoying example is Sony Xperia which saves burst images in separate folders
but the filenames inside those folders are always the same.

This tool will solve that step in the process when renaming and organising images.

The given directory will be searched recursively for media files and they all will be renamed to the given directory.
Those directories which are touched during the operation, in case they will be empty after the rename, will be deleted.
File discovery supports common image, camera RAW, video, and audio extensions, including
AVIF, CR3, DNG, NEF, M2TS, M4V, WebM, FLAC, M4A, and Opus.

```mermaid
flowchart TD
    Start([User runs image-flatify]) --> ParseArgs[Parse CLI arguments src/main.rs]

    ParseArgs --> CheckDeps{Check external dependencies}
    CheckDeps -->|mediainfo| CheckDeps
    CheckDeps -->|exiftool| CheckDeps
    CheckDeps -->|graphicsmagick| CheckDeps
    CheckDeps -->|ffprobe| LoopDirs

    LoopDirs[For each input directory] --> Flatify[Call flatify src/flatify.rs]

    Flatify --> GetImages[get_images src/finder.rs]

    GetImages --> ReadDir[Read directory recursively via WalkDir]
    ReadDir --> FilterMedia{Filter by media extensions src/media.rs}
    FilterMedia -->|Image/Video file| Collect[Add to file list]
    FilterMedia -->|Subdirectory| ReadDir
    FilterMedia -->|Other| Skip[Skip]

    Collect --> FlatifyLoop[For each file found]

    FlatifyLoop --> TrackDir[Track source directory]
    TrackDir --> GetTarget[get_target_path src/naming.rs]

    GetTarget --> GetDate[get_date_string src/date.rs]

    GetDate --> TryMediaInfo{Try mediainfo}
    TryMediaInfo -->|Success| FormatDate[Format date string]
    TryMediaInfo -->|Fail| TryExif{Try exiftool}
    TryExif -->|Success| FormatDate
    TryExif -->|Fail| TryGM{Try graphicsmagick}
    TryGM -->|Success| FormatDate
    TryGM -->|Fail| TryFfprobe{Try ffprobe}
    TryFfprobe -->|Success| FormatDate
    TryFfprobe -->|Fail| UseMtime[Use file metadata timestamp]
    UseMtime --> FormatDate

    FormatDate --> BuildName[Build target filename: prefix + date + ext]
    BuildName --> HandleDup{Handle duplicates}
    HandleDup -->|appendHash| AddHash[Append MD5 hash]
    HandleDup -->|counter| Increment[Add counter _1, _2, ...]

    AddHash --> FinalPath[Final target path]
    Increment --> FinalPath

    FinalPath --> MoveFile{Rename/move file unless dry-run}
    MoveFile --> NextFile{More files?}
    NextFile -->|Yes| FlatifyLoop
    NextFile -->|No| CleanDirs[clean_directories src/cleaner.rs]

    CleanDirs --> SortDirs[Sort by path length deepest first]
    CleanDirs --> CleanLoop[For each tracked dir]
    CleanLoop --> IsEmpty{Directory empty?}
    IsEmpty -->|Yes| Rmdir[Remove directory]
    IsEmpty -->|No| KeepDir[Keep directory]
    Rmdir --> NextDir{More dirs?}
    KeepDir --> NextDir
    NextDir -->|Yes| CleanLoop
    NextDir -->|No| Report[Report results]

    Report --> End([Done])
```

See also [`image-foldarizer`](https://github.com/paazmaya/image-foldarizer) for organising images by their names and counter numbers.

## Installation

### External Tools

Make sure to have [MediaInfo](https://mediaarea.net/en/MediaInfo), [ExifTool](https://exiftool.org/),
[GraphicsMagick](https://www.graphicsmagick.org/), and [ffprobe](https://ffmpeg.org/ffprobe.html)
(shipped with [ffmpeg](https://ffmpeg.org/)) available in your `PATH` environment variable.

The date of each media file is determined by trying these tools in order:

1. **MediaInfo** — fastest, works with many media formats
2. **ExifTool** — broad EXIF support across image and video types
3. **GraphicsMagick** — fallback for image files
4. **ffprobe** — reads format and stream metadata from video and audio containers; ships with ffmpeg
5. **Filesystem metadata** — creation time, then modification time

Within each external tool, several ordered metadata keys are checked, including
both created and non-created dates. The first valid value is used, while the
original tool priority above is preserved.
ffprobe can only use dates it exposes in format or stream tags; recognizing a
file format does not guarantee that its embedded EXIF dates are exposed.
As fallbacks, ffprobe also checks `DATE_RECORDED`, `DATE_ENCODED`, and
`DATE_RELEASED` in that order. Encoding and release dates may differ from
the recording date; year-only values are not used.
Verbose output identifies the exact winning tool and key, for example:

```text
Moving photos/album/DCIM_01.JPG --> 2026-09-24-13-45-06.JPG [exiftool: CreateDate]
```

The versions supported (tested via automation) are
[GraphicsMagick `1.3.42`](https://www.graphicsmagick.org/NEWS.html),
[MediaInfo `24.01`](https://mediaarea.net/MediaInfo/ChangeLog),
[ExifTool `12`](https://exiftool.org/history.html),
and [ffprobe `7`](https://ffmpeg.org/ffprobe.html) (via ffmpeg).
Other versions should work...

They can be installed for example for macOS via [Brew](https://brew.sh):

```sh
brew install graphicsmagick mediainfo exiftool ffmpeg
```

In Ubuntu Linux it can be done with command:

```sh
sudo apt-get install graphicsmagick mediainfo libimage-exiftool-perl ffmpeg
```

In Windows, the applications can be installed via package managers such as `winget`:

```powershell
winget install MediaArea.MediaInfo
winget install OliverBetz.ExifTool
winget install Gyan.FFmpeg
```

### Install CLI binary

Install `image-flatify` using Cargo:

```sh
cargo install image-flatify
```

Or build and install from source:

```sh
git clone https://github.com/paazmaya/image-flatify.git
cd image-flatify
cargo build --release
```

## Command line options

```sh
image-flatify --help
```

```text
Take a directory, search images recursively and rename as single flat directory with date based filenames

Usage: image-flatify [OPTIONS] <DIRECTORY>...

Arguments:
  <DIRECTORY>...  Directory or directories to process

Options:
  -v, --verbose                      Print each move and the tool/key that supplied its date
  -n, --dry-run                      Try it out without actually touching anything
  -K, --keep-in-directories          Keep the renamed image files in their original directory
  -p, --prefix <PREFIX>              Prefix for the resulting filename, default empty [default: ""]
  -a, --append-hash                  Always append a hash string to the filename instead of a possible counter
  -l, --lowercase-suffix             Lowercase the resulting file suffixes, or use as is by default
  -D, --no-delete-empty-directories  Do not delete any directories that become empty after processing
  -d, --append-date                  Append the ISO date part (YYYY-MM-DD) to the original file basename instead of replacing it
  -P, --prepend-date                 Prepend the ISO date part (YYYY-MM-DD) to the original file basename instead of replacing it
  -h, --help                         Print help
  -V, --version                      Print version

Version 6.4.0
```

### Examples

The examples below use the source file `photos/album/DCIM_01.JPG`, with a detected
date of `2026-09-24 13:45:06` and thereby the ISO date part `2026-09-24`. Unless
noted otherwise, image-flatify moves the file to the input directory and keeps the
original extension case (`.JPG`). The `<hash>` placeholder stands for the
32-character lowercase hex hash produced by `--append-hash`, which varies per run.

#### Option reference

| Option                                | Example command                                      | Result                                                                                                                                |
| ------------------------------------- | ---------------------------------------------------- | ------------------------------------------------------------------------------------------------------------------------------------- |
| `<DIRECTORY>`                         | `image-flatify photos`                               | `photos/2026-09-24-13-45-06.JPG`                                                                                                      |
| Multiple directories                  | `image-flatify photos holiday-photos`                | Processes both directories independently; for example, `photos/2026-09-24-13-45-06.JPG` and `holiday-photos/2026-09-24-13-45-06.JPG`. |
| `-v`, `--verbose`                     | `image-flatify --verbose photos`                     | Same filename; prints each source-to-target move and the winning date tool/key.                                                       |
| `-n`, `--dry-run`                     | `image-flatify --dry-run photos`                     | Same proposed filename; does not move files or delete directories.                                                                    |
| `-K`, `--keep-in-directories`         | `image-flatify -K photos`                            | `photos/album/2026-09-24-13-45-06.JPG`; keeps the renamed file in its source directory.                                               |
| `-p`, `--prefix <PREFIX>`             | `image-flatify --prefix trip- photos`                | `photos/trip-2026-09-24-13-45-06.JPG`                                                                                                 |
| `-a`, `--append-hash`                 | `image-flatify -a photos`                            | `photos/2026-09-24-13-45-06_<hash>.JPG`; uses a hash instead of a collision counter.                                                  |
| `-d`, `--append-date`                 | `image-flatify --append-date photos`                 | `photos/DCIM_01_2026-09-24.JPG`; appends the ISO date to the original basename instead of replacing it with the full timestamp.       |
| `-P`, `--prepend-date`                | `image-flatify --prepend-date photos`                | `photos/2026-09-24_DCIM_01.JPG`; prepends the ISO date to the original basename instead of replacing it with the full timestamp.      |
| `-l`, `--lowercase-suffix`            | `image-flatify -l photos`                            | `photos/2026-09-24-13-45-06.jpg`                                                                                                      |
| `-D`, `--no-delete-empty-directories` | `image-flatify --no-delete-empty-directories photos` | Same filename as the default; leaves source directories in place even if they become empty.                                           |
| `-h`, `--help`                        | `image-flatify --help`                               | Prints usage and options; does not process files.                                                                                     |
| `-V`, `--version`                     | `image-flatify --version`                            | Prints the program version; does not process files.                                                                                   |

If a target filename already exists, the default behavior appends a counter before
the extension, for example `2026-09-24-13-45-06_1.JPG`. `--append-hash` uses a
hash suffix instead of this counter.

#### All naming combinations

The tables below cover every valid combination of the options that affect the
resulting file name, all applied to the same source `photos/album/DCIM_01.JPG`
(date `2026-09-24 13:45:06`). Each row moves the file into the input directory and
shows only the resulting file name; add `--keep-in-directories` to keep it next to
the source instead.

**Default naming** (no `--append-date` / `--prepend-date`): the original basename
is replaced by the full timestamp.

| Options                                           | Output file name                      |
| ------------------------------------------------- | ------------------------------------- |
| _(none)_                                          | `2026-09-24-13-45-06.JPG`             |
| `--prefix trip-`                                  | `trip-2026-09-24-13-45-06.JPG`        |
| `--append-hash`                                   | `2026-09-24-13-45-06_<hash>.JPG`      |
| `--lowercase-suffix`                              | `2026-09-24-13-45-06.jpg`             |
| `--prefix trip- --append-hash`                    | `trip-2026-09-24-13-45-06_<hash>.JPG` |
| `--prefix trip- --lowercase-suffix`               | `trip-2026-09-24-13-45-06.jpg`        |
| `--append-hash --lowercase-suffix`                | `2026-09-24-13-45-06_<hash>.jpg`      |
| `--prefix trip- --append-hash --lowercase-suffix` | `trip-2026-09-24-13-45-06_<hash>.jpg` |

**With `--append-date`**: the original basename is kept and the ISO date is added
after it.

| Options                                                         | Output file name                     |
| --------------------------------------------------------------- | ------------------------------------ |
| `--append-date`                                                 | `DCIM_01_2026-09-24.JPG`             |
| `--append-date --prefix trip-`                                  | `trip-DCIM_01_2026-09-24.JPG`        |
| `--append-date --append-hash`                                   | `DCIM_01_2026-09-24_<hash>.JPG`      |
| `--append-date --lowercase-suffix`                              | `DCIM_01_2026-09-24.jpg`             |
| `--append-date --prefix trip- --append-hash`                    | `trip-DCIM_01_2026-09-24_<hash>.JPG` |
| `--append-date --prefix trip- --lowercase-suffix`               | `trip-DCIM_01_2026-09-24.jpg`        |
| `--append-date --append-hash --lowercase-suffix`                | `DCIM_01_2026-09-24_<hash>.jpg`      |
| `--append-date --prefix trip- --append-hash --lowercase-suffix` | `trip-DCIM_01_2026-09-24_<hash>.jpg` |

**With `--prepend-date`**: the original basename is kept and the ISO date is added
before it. It cannot be combined with `--prefix` or `--append-date`.

| Options                                           | Output file name                |
| ------------------------------------------------- | ------------------------------- |
| `--prepend-date`                                  | `2026-09-24_DCIM_01.JPG`        |
| `--prepend-date --append-hash`                    | `2026-09-24_DCIM_01_<hash>.JPG` |
| `--prepend-date --lowercase-suffix`               | `2026-09-24_DCIM_01.jpg`        |
| `--prepend-date --append-hash --lowercase-suffix` | `2026-09-24_DCIM_01_<hash>.jpg` |

#### Invalid combinations

`--prepend-date` cannot be used together with `--append-date` or `--prefix`. Both
are rejected before any file is touched:

| Options                         | Result                                                                         |
| ------------------------------- | ------------------------------------------------------------------------------ |
| `--prepend-date --append-date`  | `error: the argument '--prepend-date' cannot be used with '--append-date'`     |
| `--prepend-date --prefix trip-` | `error: the argument '--prepend-date' cannot be used with '--prefix <PREFIX>'` |

#### Behavior-only options

`--verbose`, `--dry-run`, `--keep-in-directories`, and `--no-delete-empty-directories`
do not change the resulting file name, so they can be added to any row above:

| Option                          | Effect                                                                            | Changes the file name? |
| ------------------------------- | --------------------------------------------------------------------------------- | ---------------------- |
| `--verbose`                     | Prints each source-to-target move with its winning `[tool: key]` date source.     | No                     |
| `--dry-run`                     | Prints proposed moves without touching files or directories.                      | No                     |
| `--keep-in-directories`         | Writes the renamed file into its source directory instead of the input directory. | No (directory only)    |
| `--no-delete-empty-directories` | Leaves source directories in place even if they become empty.                     | No                     |

For example, this previews a prefixed file name with a lowercase extension and
prints each proposed move without changing any files:

```sh
image-flatify --verbose --dry-run --prefix trip- --lowercase-suffix photos
```

The proposed output path is `photos/trip-2026-09-24-13-45-06.jpg`.
The verbose line also ends with the selected source, such as
`[exiftool: DateTimeOriginal]`.

## Benchmarking date extraction

`image-flatify-bench` is installed alongside `image-flatify` and benchmarks
individual date-extraction tools and filesystem metadata. It is read-only:
benchmark inputs are never renamed, moved, decoded, or transcoded.

It measures these probes:

- `mediainfo`, `exiftool`, and `graphicsmagick` independently
- `filesystem`, reading file creation/modification metadata directly
- `ffprobe`, reading format and stream metadata as JSON

Run it against any mixture of supported media files and recursively searched
directories:

```sh
image-flatify-bench photos holiday-video.mov --output benchmark-results
```

By default, every available probe gets one unreported warm-up round and five
measured rounds. Probe order is rotated across files and rounds to reduce
systematic cache and scheduling bias. Select a subset or change the repetition
counts when diagnosing a specific tool:

```sh
image-flatify-bench photos \
  --probes mediainfo,exiftool,ffprobe \
  --warmups 2 \
  --rounds 10
```

Unavailable external tools and tools that produce no usable date are recorded
without aborting the benchmark. Use `--fail-on-probe-error` when unavailable or
failed probes should cause a nonzero exit status.

The output directory contains:

| File                      | Contents                                                                                       |
| ------------------------- | ---------------------------------------------------------------------------------------------- |
| `benchmark-raw.csv`       | One row per file, probe, and measured round, including elapsed nanoseconds and the full result |
| `benchmark-aggregate.csv` | Per-file and corpus-wide probe counts, min/median/p95/max latency, dates, and source keys      |
| `benchmark-agreement.csv` | Pairwise tool agreement for each file; `not-comparable` excludes missing/error results         |

The aggregate and agreement reports intentionally do not designate a correct
date. An exact normalized date match is reported as `match`; different values
are `mismatch`, and absent/unusable results are `not-comparable`. The report can
therefore expose differences, but interpretation still requires knowledge of the
source media and metadata.

Only the selected external probes need to be installed. Run
`image-flatify-bench --help` for all options.

## Contributing

First thing to do is to file [an issue](https://github.com/paazmaya/image-flatify/issues).

["A Beginner's Guide to Open Source: The Best Advice for Making your First Contribution"](https://www.erikaheidi.com/blog/a-beginners-guide-to-open-source-the-best-advice-for-making-your-first-contribution/).

[Also there is a blog post about "45 Github Issues Dos and Don’ts"](https://davidwalsh.name/45-github-issues-dos-donts).

Format code with `cargo fmt` and run linter checks with `cargo clippy`:

```sh
cargo fmt
cargo clippy -- -D warnings
```

Run test suite:

```sh
cargo test
```

CI also runs `cargo tarpaulin --no-fail-fast --out Xml` on Linux and uploads the Cobertura
report to SonarCloud using `SONAR_TOKEN`.
The SonarCloud project must use CI-based rather than automatic analysis.

## Version history

[Changes happening across different versions and upcoming changes are tracked in the `CHANGELOG.md` file.](CHANGELOG.md)

## License

Licensed under [the MIT license](LICENSE).

Copyright (c) [Juga Paazmaya](https://paazmaya.fi) <paazmaya@yahoo.com>

[![FOSSA Status](https://app.fossa.io/api/projects/git%2Bgithub.com%2Fpaazmaya%2Fimage-flatify.svg?type=large)](https://app.fossa.io/projects/git%2Bgithub.com%2Fpaazmaya%2Fimage-flatify?ref=badge_large)
