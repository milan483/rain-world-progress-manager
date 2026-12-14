use std::collections::HashSet;
use std::env;
use std::fs;
use std::path::{Path, PathBuf};

use anyhow::{Context, Result, bail};

pub const RAIN_WORLD_APP_ID: &str = "312520";

#[derive(Debug, Clone)]
pub struct SaveLocation {
    pub label: String,
    pub path: PathBuf,
}

#[derive(Debug, Clone)]
pub struct Discovery {
    pub steam_roots: Vec<PathBuf>,
    pub libraries: Vec<PathBuf>,
    pub game_directories: Vec<PathBuf>,
    pub save_locations: Vec<SaveLocation>,
}

pub fn discover(steam_root: Option<&Path>) -> Result<Discovery> {
    let steam_roots = discover_steam_roots(steam_root)?;
    let mut libraries = Vec::new();
    let mut seen_libraries = HashSet::new();

    for root in &steam_roots {
        add_canonical_directory(root, &mut libraries, &mut seen_libraries);
        let vdf = root.join("steamapps/libraryfolders.vdf");
        if let Ok(contents) = fs::read_to_string(&vdf) {
            for library in parse_library_paths(&contents) {
                add_canonical_directory(&library, &mut libraries, &mut seen_libraries);
            }
        }
    }

    let mut game_directories = Vec::new();
    let mut save_locations = Vec::new();

    for library in &libraries {
        let game = library.join("steamapps/common/Rain World");
        if game.is_dir() {
            game_directories.push(game);
        }

        let proton_save = library
            .join(format!("steamapps/compatdata/{RAIN_WORLD_APP_ID}"))
            .join("pfx/drive_c/users/steamuser/AppData/LocalLow/Videocult/Rain World");
        if proton_save.is_dir() {
            save_locations.push(SaveLocation {
                label: "Proton save".to_owned(),
                path: proton_save,
            });
        }
    }

    let mut cache_number = 0usize;
    for root in &steam_roots {
        let userdata = root.join("userdata");
        let Ok(profiles) = fs::read_dir(userdata) else {
            continue;
        };
        for profile in profiles.flatten() {
            let cache = profile
                .path()
                .join(RAIN_WORLD_APP_ID)
                .join("ac/WinAppDataLocalLow/Videocult/Rain World");
            if cache.is_dir() {
                cache_number += 1;
                save_locations.push(SaveLocation {
                    label: format!("Steam Cloud cache {cache_number}"),
                    path: cache,
                });
            }
        }
    }

    Ok(Discovery {
        steam_roots,
        libraries,
        game_directories,
        save_locations,
    })
}

pub fn find_assembly(game_directory: &Path) -> Result<PathBuf> {
    let assembly = game_directory.join("RainWorld_Data/Managed/Assembly-CSharp.dll");
    if assembly.is_file() {
        return Ok(assembly);
    }
    bail!(
        "Assembly-CSharp.dll not found under game directory {}",
        crate::output::path(game_directory)
    )
}

pub fn find_assemblies(steam_root: Option<&Path>) -> Result<Vec<PathBuf>> {
    let found = discover(steam_root)?;
    let mut assemblies = Vec::new();
    for game in found.game_directories {
        if let Ok(path) = find_assembly(&game) {
            assemblies.push(path);
        }
    }
    assemblies.sort();
    assemblies.dedup();
    Ok(assemblies)
}

fn discover_steam_roots(explicit: Option<&Path>) -> Result<Vec<PathBuf>> {
    let candidates = if let Some(path) = explicit {
        if !path.is_dir() {
            bail!(
                "Steam root is not a directory: {}",
                crate::output::path(path)
            );
        }
        vec![path.to_path_buf()]
    } else {
        let home = env::var_os("HOME").map(PathBuf::from);
        let Some(home) = home else {
            bail!("HOME is not set; pass --steam-root explicitly");
        };
        vec![
            home.join(".local/share/Steam"),
            home.join(".steam/steam"),
            home.join(".var/app/com.valvesoftware.Steam/.local/share/Steam"),
        ]
    };

    let mut roots = Vec::new();
    let mut seen = HashSet::new();
    for candidate in candidates {
        add_canonical_directory(&candidate, &mut roots, &mut seen);
    }
    Ok(roots)
}

fn add_canonical_directory(path: &Path, output: &mut Vec<PathBuf>, seen: &mut HashSet<PathBuf>) {
    if let Ok(canonical) = path.canonicalize() {
        if canonical.is_dir() && seen.insert(canonical.clone()) {
            output.push(canonical);
        }
    }
}

pub fn parse_library_paths(contents: &str) -> Vec<PathBuf> {
    let mut paths = Vec::new();
    for line in contents.lines() {
        let parts: Vec<_> = line.split('"').collect();
        if parts.len() >= 4 && parts[1] == "path" {
            let value = parts[3].replace("\\\\", "\\");
            if !value.is_empty() {
                paths.push(PathBuf::from(value));
            }
        }
    }
    paths
}

pub fn display_path(path: &Path) -> String {
    let mut redact_next = false;
    let segments: Vec<String> = path
        .to_string_lossy()
        .split('/')
        .map(|segment| {
            if redact_next {
                redact_next = false;
                "<profile>".to_owned()
            } else {
                redact_next = segment == "userdata";
                segment.to_owned()
            }
        })
        .collect();
    segments.join("/")
}

pub fn recognized_save_files() -> &'static [&'static str] {
    &[
        "sav",
        "sav2",
        "sav3",
        "online_sav",
        "exp",
        "exp1",
        "exp2",
        "exp3",
        "expCore1",
        "expCore2",
        "expCore3",
        "options",
        "localoptions.txt",
        "meadow.json",
    ]
}

pub fn list_recognized_files(root: &Path) -> Result<Vec<PathBuf>> {
    let mut files = Vec::new();
    for name in recognized_save_files() {
        let path = root.join(name);
        match fs::symlink_metadata(&path) {
            Ok(metadata) => {
                if metadata.file_type().is_symlink() {
                    bail!(
                        "refusing to follow save-file symlink: {}",
                        crate::output::path(&path)
                    );
                }
                if !metadata.is_file() {
                    bail!("recognized save name is not a regular file");
                }
                files.push(path);
            }
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
            Err(error) => {
                return Err(error)
                    .with_context(|| format!("checking {}", crate::output::path(&path)));
            }
        }
    }
    Ok(files)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_current_steam_libraryfolders_vdf() {
        let vdf = r#"
"libraryfolders"
{
    "0"
    {
        "path" "/home/test/.local/share/Steam"
    }
    "1"
    {
        "path" "/mnt/games/SteamLibrary"
    }
}
"#;
        let paths = parse_library_paths(vdf);
        assert_eq!(
            paths,
            vec![
                PathBuf::from("/home/test/.local/share/Steam"),
                PathBuf::from("/mnt/games/SteamLibrary"),
            ]
        );
    }

    #[test]
    fn redacts_steam_userdata_profile_identifiers() {
        let path = Path::new("/home/test/Steam/userdata/123456789/312520/ac/save");
        assert_eq!(
            display_path(path),
            "/home/test/Steam/userdata/<profile>/312520/ac/save"
        );
    }

    #[test]
    fn ignores_unrelated_vdf_values() {
        let vdf = r#""apps" { "312520" "123" }"#;
        assert!(parse_library_paths(vdf).is_empty());
    }
}
