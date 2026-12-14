# Rain World Progress Manager

A local-first Rust CLI for inspecting and validating Rain World saves on Linux.

## Current scope

The initial release focuses on safe, read-only inspection:

- Discover Rain World installations and Proton save locations in common Steam libraries.
- Inspect campaign save structure without dumping progression values.
- Validate the observed .NET Hashtable schema and required campaign checksums; report structural-only checks separately.
- Inspect Expedition core progression (exploratory, not an integrity check).
- Compare exact decoded record contents, with redacted, best-effort field hints.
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

CI tests the stable toolchain and the declared minimum Rust 1.85.0 toolchain. The executable is `target/release/rwprogress`.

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
rwprogress backup /path/to/Rain\ World /path/to/backups/rain-world-before-edit --quiescent
```

Validation accepts recognized Rain World filenames only. The required primary record and all required campaign checksums must be present; a checksum-only internal backup record is supported if its checksum is valid. Expedition core and options checks are structural, and Meadow JSON is checked for syntax only. A PASS never guarantees the game will accept a save. Inspection is explicitly unverified and is not a substitute for validation.

For checksum validation, the tool locates `Assembly-CSharp.dll` in the installed game and extracts the checksum salt from its UTF-16 string data. Pass `--game-dir` when automatic discovery is ambiguous or unavailable.

## Safety model

- Inspection, validation and comparison never write to the source save directory.
- The backup command requires **--quiescent**: close Rain World and ensure Steam Cloud and any other writers are idle before using it. This is a user acknowledgement, not an automated process check.
- Backups use directory-relative file descriptors, reject final-component source symlinks and non-regular files, verify source identities and contents against a second acquisition, and detect observed additions/removals/replacements. This is **not an atomic multi-file snapshot**; concurrent writers can still defeat a best-effort consistency check.
- Choose a trusted destination parent outside the source directory. Filesystem ancestors may be symlink aliases; the opened source and destination directories are pinned and their identities rechecked before publication. The tool is not designed to defend against a same-user adversary modifying its private staging directory or trusted parent.
- Linux atomic no-replace rename is required; filesystems that do not support it fail closed. An existing destination, including one created during the copy, is never replaced by the rename operation. The destination must not already exist.
- Files and staging directories use private Unix permissions. Each copy and its manifest are verified; file, staging directory and destination parent sync errors are surfaced. If the parent sync fails after publication, the backup remains present but durability is unverified. Inspect that destination before retrying. An interrupted operation can leave a private staging directory.
- Backup manifests contain relative recognized filenames, byte counts and SHA-256 hashes, not absolute source paths.
- Comparison checks exact decoded record text, including checksums and unknown content. Field hints use fingerprints and ordered positions, not parser equality. A changed record is never described as unchanged solely because the parser could not interpret the difference. Outer serialization metadata and checksum-like prefix changes are reported separately; comparison does not verify integrity or game semantics.
- Inspection and comparison display only known format identifiers and ordinal placeholders for unknown names. Expedition inspection displays allowlisted numeric progression fields and known slugcat identifiers locally. Discovery displays actionable local paths with Steam profile IDs redacted; terminal controls are escaped. Do not publish local diagnostic output or backup manifests without reviewing it.
- Tests use synthetic fixtures. Real save files, Steam account identifiers and machine-specific paths do not belong in this repository.

## Save-format notes

See [docs/save-format-notes.md](docs/save-format-notes.md) for the observed container layout and validation boundaries.

## License

No license has been selected yet. Until one is added, the repository is publicly viewable but does not grant general permission to reuse its contents.
