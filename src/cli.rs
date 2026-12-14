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
        /// Confirm the game is closed and no process is writing to these saves.
        #[arg(long)]
        quiescent: bool,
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
            quiescent,
        } => {
            if !quiescent {
                bail!(
                    "backup requires --quiescent: close Rain World and ensure Steam Cloud and other writers are idle"
                );
            }
            let manifest = backup::create_backup(&source, &destination)?;
            println!(
                "Backup created: {} ({} files)",
                crate::output::path(&destination),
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
        println!("  {}", crate::output::path(path));
    }
    println!("Steam libraries: {}", found.libraries.len());
    for path in &found.libraries {
        println!("  {}", crate::output::path(path));
    }
    println!("Rain World installations: {}", found.game_directories.len());
    for path in &found.game_directories {
        println!("  {}", crate::output::path(path));
        match find_assembly(path) {
            Ok(assembly) => println!(
                "    Assembly-CSharp.dll: {}",
                crate::output::path(&assembly)
            ),
            Err(_) => println!("    Assembly-CSharp.dll: not found"),
        }
    }
    println!("Save locations: {}", found.save_locations.len());
    for location in &found.save_locations {
        println!(
            "  {} — {}",
            location.label,
            crate::output::path(&location.path)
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
        bail!("validation requires a regular save file or directory");
    };
    if files.is_empty() {
        bail!("no recognized save files found");
    }
    let salt = if files.iter().any(|file| checksum_expected(file)) {
        Some(load_checksum_salt(game_dir, steam_root)?)
    } else {
        None
    };
    let mut failures = 0;
    for file in files {
        let name = file
            .file_name()
            .and_then(|name| name.to_str())
            .unwrap_or_default();
        let label = if discovery::recognized_save_files().contains(&name) {
            name
        } else {
            "unrecognized file"
        };
        match validate_file(&file, salt.as_deref()) {
            Ok(summary) => println!("[PASS] {label}: {summary}"),
            Err(error) => {
                failures += 1;
                println!(
                    "[FAIL] {label}: {}",
                    crate::output::terminal(&format!("{error:#}"))
                );
            }
        }
    }
    if failures > 0 {
        bail!("{failures} file(s) failed validation");
    }
    Ok(())
}

fn require_primary<'a>(container: &'a SaveContainer, key: &str) -> Result<&'a str> {
    container
        .get(key)
        .filter(|value| !value.trim().is_empty())
        .context("required primary record is missing or empty")
}

fn validate_file(file: &Path, salt: Option<&str>) -> Result<String> {
    let name = file
        .file_name()
        .and_then(|name| name.to_str())
        .unwrap_or_default();
    if !discovery::recognized_save_files().contains(&name) {
        bail!("unsupported filename; use a recognized Rain World save filename");
    }
    if name == "meadow.json" {
        let bytes = fs::read(file).context("reading Meadow JSON")?;
        serde_json::from_slice::<serde_json::Value>(&bytes)
            .map_err(|_| anyhow::anyhow!("invalid Meadow JSON"))?;
        return Ok("valid JSON syntax only".to_owned());
    }
    if name == "localoptions.txt" {
        let text = fs::read_to_string(file).context("reading UTF-8 local options")?;
        if text
            .chars()
            .any(|c| c.is_control() && !matches!(c, '\n' | '\r' | '\t'))
        {
            bail!("local options contains non-text control characters");
        }
        return Ok("readable UTF-8 text (content not interpreted)".to_owned());
    }
    let container = container::parse_path(file)?;
    if checksum_expected(file) {
        require_primary(&container, "save")?;
        let salt = salt.context("game checksum salt required")?;
        for (index, entry) in container.entries.iter().enumerate() {
            if !has_checksum_prefix(&entry.payload)
                || (entry.key != "save__Backup" && entry.payload[32..].trim().is_empty())
            {
                bail!("record {index}: missing checksum or empty payload");
            }
            if !verify_payload(&entry.payload, salt)? {
                bail!("record {index}: checksum mismatch");
            }
        }
        return Ok(format!(
            "supported Hashtable, {} record(s), {} checksum(s) verified; game semantics unverified",
            container.entries.len(),
            container.entries.len()
        ));
    }
    if matches!(name, "expCore1" | "expCore2" | "expCore3") {
        let payload = require_primary(&container, "core")?;
        if container.entries.len() != 1 {
            bail!("unsupported extra Expedition core records");
        }
        let core = ExpeditionCore::parse(payload);
        if !core.well_formed
            || !core
                .fields
                .get("SLOT")
                .is_some_and(|value| value.parse::<i32>().is_ok())
            || !["LEVEL", "POINTS", "TOTALPOINTS"].iter().all(|key| {
                core.fields
                    .get(*key)
                    .is_some_and(|value| value.parse::<u64>().is_ok())
            })
        {
            bail!("invalid or unsupported Expedition core structure");
        }
        return Ok(
            "supported Expedition core structure only; no checksum or game-semantic verification"
                .to_owned(),
        );
    }
    require_primary(&container, "options")?;
    Ok("supported options Hashtable structure only".to_owned())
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
            .with_context(|| format!("reading game assembly {}", crate::output::path(&assembly)))?;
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
    require_primary(&parsed, "save")?;
    println!("Exploratory inspection — unverified payload integrity and game semantics.");
    for (index, entry) in parsed.entries.iter().enumerate() {
        println!("Record {index}: {}", crate::output::record(&entry.key));
        if !matches!(entry.key.as_str(), "save" | "save__Backup") {
            println!("  unknown record; contents omitted");
            continue;
        }
        let record = campaign::parse_record(&entry.payload);
        if record.sections.is_empty() {
            println!("  no recognized campaign sections");
            continue;
        }
        for (section_index, section) in record.sections.iter().enumerate() {
            println!(
                "  Section {section_index}: {} ({} field(s))",
                crate::output::section(&section.name),
                section.fields.len()
            );
            for (field_index, field) in section.fields.keys().enumerate() {
                println!("    Field {field_index}: {}", crate::output::field(field));
            }
        }
    }
    Ok(())
}

fn inspect_expedition(file: &Path) -> Result<()> {
    let parsed = container::parse_path(file)?;
    let payload = require_primary(&parsed, "core")?;
    if !payload.contains("<expC>") {
        bail!("no recognized Expedition core delimiters");
    }
    let core = ExpeditionCore::parse(payload);
    println!("Exploratory inspection — unverified payload integrity and game semantics.");
    if !core.well_formed {
        println!(
            "Warning: duplicate scalar or malformed block markers; interpretation incomplete."
        );
    }
    println!("Record: core");
    if let Some(slot) = core
        .fields
        .get("SLOT")
        .and_then(|value| value.parse::<i32>().ok())
    {
        println!("  SLOT: {slot}");
    }
    for key in [
        "LEVEL",
        "POINTS",
        "TOTALPOINTS",
        "PERKLIMIT",
        "TOTALCHALLENGES",
        "TOTALHIDDENCHALLENGES",
        "WINS",
    ] {
        if let Some(value) = core.fields.get(key) {
            if let Ok(number) = value.parse::<u64>() {
                println!("  {key}: {number}");
            } else {
                println!("  {key}: unrecognized numeric value (omitted)");
            }
        }
    }
    if let Some(value) = core.fields.get("SLUG") {
        if matches!(
            value.as_str(),
            "White"
                | "Yellow"
                | "Red"
                | "Gourmand"
                | "Artificer"
                | "Rivulet"
                | "Spear"
                | "Saint"
                | "Sofanthiel"
                | "Watcher"
        ) {
            println!("  SLUG: {value}");
        } else {
            println!("  SLUG: unrecognized value (omitted)");
        }
    }
    for (index, (name, items)) in core.blocks.iter().enumerate() {
        println!(
            "  Block {index}: {} ({} item(s))",
            crate::output::block(name),
            items.len()
        );
    }
    println!(
        "  Scalar keys: {}; unparsed entries: {}",
        core.fields.len(),
        core.unknown.len()
    );
    Ok(())
}

fn compare(before: &Path, after: &Path) -> Result<()> {
    let result = compare::compare_paths(before, after)?;
    if result.identical {
        println!("Files are byte-identical (integrity not verified).");
        return Ok(());
    }
    if !result.changed_fields.is_empty()
        || !result.added_fields.is_empty()
        || !result.removed_fields.is_empty()
    {
        println!(
            "Field paths are exploratory hints; game semantics and integrity are not verified."
        );
    }
    for record in result.changed_records {
        println!("Changed record: {record} (decoded payload differs; semantics unverified)");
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
    for record in result.integrity_prefix_changes {
        println!("Integrity-like prefix changed: {record} (checksum not verified)");
    }
    for record in result.uninterpreted_changes {
        println!("Uninterpreted payload difference: {record}");
    }
    if result.container_metadata_changed {
        println!("Changed Hashtable metadata (not interpreted as progression).");
    }
    if result.representation_only_changed {
        println!(
            "Container bytes changed; decoded record contents and supported metadata match. Integrity not verified."
        );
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
