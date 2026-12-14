use std::collections::BTreeSet;
use std::fs;
use std::path::{Path, PathBuf};

use anyhow::{Context, Result, bail};
use clap::{Parser, Subcommand};

use crate::backup;
use crate::compare;
use crate::discovery::{self, find_assembly, list_recognized_files};
use crate::save::campaign;
use crate::save::checksum::{self, has_checksum_prefix, verify_payload};
use crate::save::container::{self, SaveContainer};
use crate::save::expedition::ExpeditionCore;

#[derive(Debug, Parser)]
#[command(
    name = "rwprogress",
    version,
    about = "Inspect, validate, compare, and back up local Rain World saves"
)]
struct Cli {
    #[command(subcommand)]
    command: Command,
}

#[derive(Debug, Subcommand)]
enum Command {
    /// Discover Steam libraries, Rain World installations, and save locations.
    Inspect {
        /// Explicit Steam root (otherwise common native and Flatpak locations are searched).
        #[arg(long)]
        steam_root: Option<PathBuf>,
    },
    /// Validate one save file or all recognized files in a save directory.
    Validate {
        path: PathBuf,
        /// Rain World installation directory containing RainWorld_Data/Managed/Assembly-CSharp.dll.
        #[arg(long)]
        game_dir: Option<PathBuf>,
        /// Explicit Steam root used to locate the game assembly.
        #[arg(long)]
        steam_root: Option<PathBuf>,
    },
    /// Back up recognized save files to a new destination directory.
    Backup {
        source: PathBuf,
        destination: PathBuf,
    },
    /// Inspect campaign progression structure.
    Campaign {
        #[command(subcommand)]
        command: CampaignCommand,
    },
    /// Inspect Expedition progression.
    Expedition {
        #[command(subcommand)]
        command: ExpeditionCommand,
    },
    /// Compare two save files without displaying their values.
    Compare { before: PathBuf, after: PathBuf },
}

#[derive(Debug, Subcommand)]
enum CampaignCommand {
    Inspect { file: PathBuf },
}

#[derive(Debug, Subcommand)]
enum ExpeditionCommand {
    Inspect { file: PathBuf },
}

pub fn run() -> Result<()> {
    let cli = Cli::parse();
    match cli.command {
        Command::Inspect { steam_root } => inspect(steam_root.as_deref()),
        Command::Validate {
            path,
            game_dir,
            steam_root,
        } => validate(&path, game_dir.as_deref(), steam_root.as_deref()),
        Command::Backup {
            source,
            destination,
        } => {
            let manifest = backup::create_backup(&source, &destination)?;
            println!(
                "Backup created: {} ({} files)",
                destination.display(),
                manifest.files.len()
            );
            for file in manifest.files {
                println!(
                    "  {} | {} bytes | SHA-256 {}",
                    file.path, file.bytes, file.sha256
                );
            }
            Ok(())
        }
        Command::Campaign { command } => match command {
            CampaignCommand::Inspect { file } => inspect_campaign(&file),
        },
        Command::Expedition { command } => match command {
            ExpeditionCommand::Inspect { file } => inspect_expedition(&file),
        },
        Command::Compare { before, after } => compare(&before, &after),
    }
}

fn inspect(steam_root: Option<&Path>) -> Result<()> {
    let found = discovery::discover(steam_root)?;
    println!("Steam roots: {}", found.steam_roots.len());
    for path in &found.steam_roots {
        println!("  {}", path.display());
    }
    println!("Steam libraries: {}", found.libraries.len());
    for path in &found.libraries {
        println!("  {}", path.display());
    }
    println!("Rain World installations: {}", found.game_directories.len());
    for path in &found.game_directories {
        println!("  {}", path.display());
        match find_assembly(path) {
            Ok(assembly) => println!("    Assembly-CSharp.dll: {}", assembly.display()),
            Err(_) => println!("    Assembly-CSharp.dll: not found"),
        }
    }
    println!("Save locations: {}", found.save_locations.len());
    for location in &found.save_locations {
        println!(
            "  {} — {}",
            location.label,
            discovery::display_path(&location.path)
        );
        let files = list_recognized_files(&location.path)?;
        if files.is_empty() {
            println!("    no recognized save files");
        }
        for file in files {
            let metadata = fs::metadata(&file)?;
            println!(
                "    {} | {} bytes",
                file.file_name().unwrap_or_default().to_string_lossy(),
                metadata.len()
            );
        }
    }
    if found.save_locations.is_empty() {
        println!(
            "No Rain World save locations were found. Pass --steam-root or use an explicit path."
        );
    }
    Ok(())
}

fn validate(path: &Path, game_dir: Option<&Path>, steam_root: Option<&Path>) -> Result<()> {
    let files = if path.is_dir() {
        list_recognized_files(path)?
    } else if path.is_file() {
        vec![path.to_path_buf()]
    } else {
        bail!(
            "path does not exist or is not a regular file/directory: {}",
            path.display()
        );
    };
    if files.is_empty() {
        bail!("no recognized save files found at {}", path.display());
    }

    let parsed: Vec<(PathBuf, Option<SaveContainer>)> = files
        .iter()
        .map(|file| {
            if file.file_name().is_some_and(|name| name == "meadow.json") {
                return Ok((file.clone(), None));
            }
            if file
                .file_name()
                .is_some_and(|name| name == "localoptions.txt")
            {
                return Ok((file.clone(), None));
            }
            Ok((file.clone(), Some(container::parse_path(file)?)))
        })
        .collect::<Result<_>>()?;

    let needs_checksum = parsed.iter().any(|(file, container)| {
        container.as_ref().is_some_and(|container| {
            container
                .entries
                .iter()
                .any(|entry| has_checksum_prefix(&entry.payload))
                || checksum_expected(file)
        })
    });
    let salt = if needs_checksum {
        Some(load_checksum_salt(game_dir, steam_root)?)
    } else {
        None
    };

    let mut failures = 0usize;
    for (file, container) in parsed {
        let name = file.file_name().unwrap_or_default().to_string_lossy();
        if name == "meadow.json" {
            let bytes = fs::read(&file)?;
            match serde_json::from_slice::<serde_json::Value>(&bytes) {
                Ok(_) => println!("[PASS] {name}: valid JSON"),
                Err(error) => {
                    failures += 1;
                    println!("[FAIL] {name}: invalid JSON ({error})");
                }
            }
            continue;
        }
        if name == "localoptions.txt" {
            println!("[PASS] {name}: readable text file (opaque)");
            continue;
        }

        let container = container.expect("non-opaque files were parsed");
        let mut checksums = 0usize;
        let mut file_failed = false;
        for entry in &container.entries {
            if has_checksum_prefix(&entry.payload) {
                checksums += 1;
                let valid = verify_payload(
                    &entry.payload,
                    salt.as_deref()
                        .expect("salt loaded for checksummed payload"),
                )?;
                if !valid {
                    file_failed = true;
                    println!("[FAIL] {name}/{}: checksum mismatch", entry.key);
                }
            } else if checksum_expected(&file) {
                file_failed = true;
                println!(
                    "[FAIL] {name}/{}: expected checksum prefix is missing",
                    entry.key
                );
            }
        }
        if file_failed {
            failures += 1;
        } else if checksums > 0 {
            println!(
                "[PASS] {name}: valid XML container, {} record(s), {} checksum(s) verified",
                container.entries.len(),
                checksums
            );
        } else {
            println!(
                "[PASS] {name}: valid XML container, {} record(s), structural validation only",
                container.entries.len()
            );
        }
    }

    if failures > 0 {
        bail!("{failures} file(s) failed validation");
    }
    Ok(())
}

fn checksum_expected(path: &Path) -> bool {
    matches!(
        path.file_name().and_then(|name| name.to_str()),
        Some("sav" | "sav2" | "sav3" | "online_sav" | "exp" | "exp1" | "exp2" | "exp3")
    )
}

fn load_checksum_salt(game_dir: Option<&Path>, steam_root: Option<&Path>) -> Result<String> {
    let assemblies = if let Some(game_dir) = game_dir {
        vec![find_assembly(game_dir)?]
    } else {
        discovery::find_assemblies(steam_root)?
    };
    if assemblies.is_empty() {
        bail!("cannot locate Assembly-CSharp.dll; pass --game-dir");
    }

    let mut salts = BTreeSet::new();
    for assembly in assemblies {
        let bytes = fs::read(&assembly)
            .with_context(|| format!("reading game assembly {}", assembly.display()))?;
        salts.insert(checksum::extract_checksum_salt(&bytes)?);
    }
    if salts.len() != 1 {
        bail!(
            "multiple different game checksum salts found; pass --game-dir to select an installation"
        );
    }
    Ok(salts.into_iter().next().expect("one salt checked"))
}

fn inspect_campaign(file: &Path) -> Result<()> {
    let parsed = container::parse_path(file)?;
    for entry in parsed.entries {
        let record = campaign::parse_record(&entry.payload);
        println!("Record: {}", entry.key);
        if record.sections.is_empty() {
            println!("  no recognized campaign sections");
            continue;
        }
        for section in record.sections {
            println!("  {} ({} field(s))", section.name, section.fields.len());
            for field in section.fields.keys() {
                println!("    {field}");
            }
        }
    }
    Ok(())
}

fn inspect_expedition(file: &Path) -> Result<()> {
    let parsed = container::parse_path(file)?;
    let mut found = false;
    for entry in parsed.entries {
        if !entry.payload.contains("<expC>") {
            continue;
        }
        found = true;
        let core = ExpeditionCore::parse(&entry.payload);
        println!("Record: {}", entry.key);
        for key in [
            "SLUG",
            "LEVEL",
            "POINTS",
            "TOTALPOINTS",
            "PERKLIMIT",
            "TOTALCHALLENGES",
            "TOTALHIDDENCHALLENGES",
            "WINS",
        ] {
            if let Some(value) = core.fields.get(key) {
                println!("  {key}: {value}");
            }
        }
        for (key, value) in &core.fields {
            if ![
                "SLUG",
                "LEVEL",
                "POINTS",
                "TOTALPOINTS",
                "PERKLIMIT",
                "TOTALCHALLENGES",
                "TOTALHIDDENCHALLENGES",
                "WINS",
            ]
            .contains(&key.as_str())
            {
                println!("  {key}: {value}");
            }
        }
        for (name, items) in &core.blocks {
            println!("  [{name}]: {} item(s)", items.len());
        }
        if !core.unknown.is_empty() {
            println!("  unknown entries: {}", core.unknown.len());
        }
    }
    if !found {
        bail!("no Expedition core payload found in {}", file.display());
    }
    Ok(())
}

fn compare(before: &Path, after: &Path) -> Result<()> {
    let result = compare::compare_paths(before, after)?;
    if result.identical {
        println!("Files are byte-identical.");
        return Ok(());
    }
    for record in result.changed_records {
        println!("Changed record: {record}");
    }
    for field in result.changed_fields {
        println!("Changed field: {field}");
    }
    for field in result.added_fields {
        println!("Added field: {field}");
    }
    for field in result.removed_fields {
        println!("Removed field: {field}");
    }
    if result.representation_only_changed {
        println!("Container bytes changed, but parsed records and fields are equivalent.");
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn recognizes_only_expected_campaign_checksum_files() {
        assert!(checksum_expected(Path::new("sav")));
        assert!(!checksum_expected(Path::new("expCore1")));
        assert!(!checksum_expected(Path::new("options")));
    }

    #[test]
    fn recognizes_save_file_names() {
        assert!(discovery::recognized_save_files().contains(&"expCore1"));
        assert!(discovery::recognized_save_files().contains(&"meadow.json"));
    }

    #[test]
    fn discovery_type_is_constructible_for_empty_installations() {
        let value = crate::discovery::Discovery {
            steam_roots: vec![],
            libraries: vec![],
            game_directories: vec![],
            save_locations: vec![],
        };
        assert!(value.save_locations.is_empty());
    }
}
