# Rain World Progress Manager

A local-first Rust CLI for inspecting and validating Rain World saves on Linux.

## Current scope

The initial release focuses on safe, read-only inspection:

- Discover Rain World installations and Proton save locations in common Steam libraries.
- Inspect campaign save structure without dumping progression values.
- Validate the .NET XML save container and game-specific checksums.
- Inspect Expedition core progression and its known unlock/quest fields.
- Compare two saves without printing their contents.
- Create explicit, verified backups in a user-selected destination.

**This version does not edit saves, unlock content, modify Steam achievements, change Steam Cloud settings, or contact Steam services.** The backup command is the only command that writes files, and it writes copies to a new destination rather than changing the source.

## Requirements

- Linux (developed and tested on CachyOS).
- Rust toolchain 1.85 or newer.
- Rain World installed through Steam/Proton for automatic discovery and checksum validation.

## Build

```sh
cargo build --release
```

The executable is `target/release/rwprogress`.

## Commands

```sh
# Discover Steam libraries, Rain World installs, and save locations.
rwprogress inspect

# Validate one save file or all recognized files in a save directory.
rwprogress validate /path/to/Rain\ World
rwprogress validate /path/to/sav --game-dir /path/to/Rain\ World

# Inspect campaign structure without displaying saved values.
rwprogress campaign inspect /path/to/sav

# Inspect Expedition core progression.
rwprogress expedition inspect /path/to/expCore1

# Compare two save files. Values are not printed.
rwprogress compare /path/to/before/expCore1 /path/to/after/expCore1

# Back up recognized save files to a new, non-existing destination.
rwprogress backup /path/to/Rain\ World /path/to/backups/rain-world-before-edit
```

For checksum validation, the tool locates `Assembly-CSharp.dll` in the installed game and extracts the checksum salt from its UTF-16 string data. Pass `--game-dir` when automatic discovery is ambiguous or unavailable.

## Safety model

- Inspection and validation never write to the source save directory.
- Backups refuse to overwrite an existing destination.
- Backup files and manifests use restrictive permissions on Unix.
- Backup manifests contain relative filenames, byte counts and SHA-256 hashes; they do not record absolute source paths.
- Unknown save fields are retained by the parser and reported rather than discarded.
- Campaign comparisons preserve ordered, duplicate, and opaque sections while reporting paths only; field and opaque values are fingerprinted rather than printed.
- Tests use synthetic fixtures. Real save files, Steam account identifiers and machine-specific paths do not belong in this repository.

## Save-format notes

See [docs/save-format-notes.md](docs/save-format-notes.md) for the observed container layout and validation boundaries.

## License

No license has been selected yet. Until one is added, the repository is publicly viewable but does not grant general permission to reuse its contents.
