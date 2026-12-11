# Version history for image-flatify

This changelog covers the version history and possible upcoming changes.
It follows the guidance from https://keepachangelog.com/en/1.0.0/.

## `v6.4.0` (unreleased)

- Expand supported file suffixes to include AVIF and camera RAW images, additional video formats, and audio formats such as FLAC, M4A, and Opus
- Add [ffprobe](https://ffmpeg.org/ffprobe.html) (shipped with ffmpeg) as the 4th date-extraction tool, inserted before the filesystem fallback; it checks format tags and then stream tags for creation and date metadata
- Replace `chrono` with `jiff` for date parsing and filesystem timestamp formatting, due to [RUSTSEC-2026-0543](https://osv.dev/vulnerability/RUSTSEC-2026-0543)

## `v6.3.0` (2026-12-08)

- Show the exact `[tool: key]` source of the selected date after the target filename in verbose output
- Extend date detection to try multiple metadata keys, including non-created dates, before using filesystem timestamps

## `v6.2.0` (2026-11-25)

- Add `--prepend-date` / `-P` CLI option to prepend the ISO date part (`YYYY-MM-DD`) to the original file basename instead of replacing it; a counter (or hash when `--append-hash` is used) is appended at the end when a collision occurs
- `--prepend-date` conflicts with `--append-date` and `--prefix`; it can be combined with `--append-hash`

## `v6.1.0` (2026-10-03)

- Add `--append-date` / `-d` CLI option to append the ISO date part (`YYYY-MM-DD`) to the original file basename instead of replacing it; a counter is appended at the end when a collision occurs

## `v6.0.0` (2026-09-04)

- Complete rewrite and conversion from Node.js to a Rust Cargo CLI application and library
- Command line option parsing powered by `clap`
- Fast recursive file search and traversal using `walkdir`
- 3rd-party tool invocation (`mediainfo`, `exiftool`, `gm`) via subprocesses with filesystem timestamp fallback
- All CLI flags preserved (`-v`, `-n`, `-K`, `-p`, `-a`, `-l`, `-D`)
- Native distribution and installation via `cargo install image-flatify`

## `v5.0.1` (2026-04-17)

- Audit dependencies to remove current vulnerabilities
- Primary tool is now MediaInfo, getting the oldest date
- Clearer documentation

## `v5.0.0` (2026-04-17)

- No longer stops execution if any of the tools are not found and uses the file modification date
- Fix the use of `exiftool`. Its now used as the secondary option to find the date, after GraphicsMagick
- Minimum supported Node.js version lifted from `22.11.0` to `24.12.0`

## `v4.0.0` (2024-12-21)

- Minimum supported Node.js version lifted from `14.15.0` to `22.11.0`
- Start using `exiftool` for reading media file information #187

## `v3.0.1` (2023-06-05)

- It's all ES Modules now
- Start testing against Node.js v18
- Drop `image-extensions` dependency and define all the file suffixes in place

## `v3.0.0` (2022-05-29)

- Minimum supported Node.js version lifted from `10.13.0` to `14.15.0`
- Include files ending with `.heic` or `.heif` to be covered by this tool #186

## `v2.0.3` (2021-03-02)

- Need to migrate all but one test execution away from Travis CI due to free account limitations
- Now using GitHub Actions to execute tests with Node.js v14
- Fix showing the number of possibly affected files in dry run
- Include files with the `3gp` suffix in the process

## `v2.0.2` (2020-08-24)

- Perhaps does not fail as often with getting MediaInfo installation status

## `v2.0.1` (2020-07-20)

- Dependencies updated, as usual
- Try to allow `mediainfo` exiting with non-zero value, even when it succeeds
- Run tests also against Node.js version 14. Now versions 10 (Travis), 12 (AppVeyor), and 14 (Travis) of Node.js are covered

## `v2.0.0` (2020-02-01)

- Minimum Node.js version lifted from `8.11.1` to `10.13.0`
- Now always printing the total number of files touched, verbose or not

## `v1.1.0` (2018-11-10)

- Use [`npm-shrinkwrap.json`](https://docs.npmjs.com/files/shrinkwrap.json) for locking the working set of 3rd party dependencies
- `mediainfo` exists with non-zero exit code when not used with a file, hence have to tests is existence by checking against an existing file
- Include `mkv` extension to the list of possibly processed files

## `v1.0.0` (2018-11-09)

- Check that both `mediainfo` and `gm` are available before trying anything
- More code coverage, so about time to make first major release

## `v0.9.0` (2018-05-14)

- Minimum Node.js version lifted from `6.9.5` to `8.11.1`
- Randomise hash suffix in order to avoid accidental overwriting
- Achieve `91%` code coverage #1

## `v0.8.0` (2017-07-10)

- Add option to include a hash to the filename before the suffix #3
- More than one directory can be given as a command line input
- Minimum Node.js version lifted from `4.2.0` to `6.9.5`
- Print the number of possibly affected files, also when dry-run

## `v0.7.1` (2016-09-26)

- When not defining `prefix` option, it became `undefined` in the output filename

## `v0.7.0` (2016-09-11)

- Option to prefix resulting filename #9

## `v0.6.2` (2016-08-09)

- Move code coverage from `instanbul` to `nyc`
- Test also in Windows, at [AppVeyor](https://ci.appveyor.com/project/paazmaya/image-flatify)
- Testing command line interface

## `v0.6.1` (2016-05-13)

- Must be relative to the given directory

## `v0.6.0` (2016-05-13)

- Show only relative path when verbose #7
- Option to lowercase file extension #6
- Total number of renamed files #5

## `v0.5.0` (2016-05-12)

- Using shared ESLint configuration #4
- `.mov` extension also included

## `v0.4.0` (2016-02-10)

- Trying to use `mediainfo` when GraphicsMagick does not provide any reasonable value

## `v0.3.1` (2016-02-03)

- Reduce linting warnings while separating logic slightly

## `v0.3.0` (2016-02-01)

- Using GraphicsMagick for getting the creation date when possible

## `v0.2.0` (2016-02-01)

- Include other media files in addition to image files

## `v0.1.0` (2015-11-18)

- Gets the job simply done, hence first release
