use std::fs::{self, OpenOptions};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use anyhow::{Context, Result, bail};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use crate::discovery::recognized_save_files;

#[derive(Debug, Serialize, Deserialize, PartialEq, Eq)]
pub struct BackupManifest {
    pub format_version: u32,
    pub created_unix_seconds: u64,
    pub files: Vec<BackupFile>,
}

#[derive(Debug, Serialize, Deserialize, PartialEq, Eq)]
pub struct BackupFile {
    pub path: String,
    pub bytes: u64,
    pub sha256: String,
}

pub fn create_backup(source: &Path, destination: &Path) -> Result<BackupManifest> {
    let source_meta = fs::symlink_metadata(source)
        .with_context(|| format!("checking source directory {}", source.display()))?;
    if source_meta.file_type().is_symlink() || !source_meta.is_dir() {
        bail!("source must be a real directory, not a symlink");
    }
    let source = source
        .canonicalize()
        .with_context(|| format!("resolving source directory {}", source.display()))?;

    let requested_parent = destination
        .parent()
        .filter(|parent| !parent.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."));
    let parent = requested_parent.canonicalize().with_context(|| {
        format!(
            "resolving destination parent {}",
            requested_parent.display()
        )
    })?;
    let name = destination
        .file_name()
        .context("destination must have a final directory name")?;
    let final_path = parent.join(name);

    match fs::symlink_metadata(&final_path) {
        Ok(_) => bail!(
            "backup destination already exists: {}",
            final_path.display()
        ),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
        Err(error) => return Err(error).context("checking backup destination"),
    }

    let staging = parent.join(format!(
        ".{}.staging-{}",
        name.to_string_lossy(),
        std::process::id()
    ));
    match fs::symlink_metadata(&staging) {
        Ok(_) => bail!("backup staging path already exists: {}", staging.display()),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
        Err(error) => return Err(error).context("checking backup staging path"),
    }

    create_private_dir(&staging)?;
    let result = build_backup(&source, &staging);
    match result {
        Ok(manifest) => {
            if let Err(error) = fs::rename(&staging, &final_path) {
                let _ = fs::remove_dir_all(&staging);
                return Err(error)
                    .with_context(|| format!("publishing backup to {}", final_path.display()));
            }
            if let Ok(directory) = fs::File::open(&parent) {
                let _ = directory.sync_all();
            }
            Ok(manifest)
        }
        Err(error) => {
            let _ = fs::remove_dir_all(&staging);
            Err(error)
        }
    }
}

fn build_backup(source: &Path, staging: &Path) -> Result<BackupManifest> {
    let mut files = Vec::new();
    for name in recognized_save_files() {
        let source_file = source.join(name);
        let metadata = match fs::symlink_metadata(&source_file) {
            Ok(metadata) => metadata,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => continue,
            Err(error) => {
                return Err(error).with_context(|| format!("checking {}", source_file.display()));
            }
        };

        if metadata.file_type().is_symlink() || !metadata.is_file() {
            bail!("refusing to copy non-regular save file: {name}");
        }

        let bytes = fs::read(&source_file).with_context(|| format!("reading save file {name}"))?;
        let destination_file = staging.join(name);
        let mut output = create_private_file(&destination_file)?;
        output
            .write_all(&bytes)
            .with_context(|| format!("writing backup file {name}"))?;
        output.sync_all().context("syncing backup file")?;

        let copied =
            fs::read(&destination_file).with_context(|| format!("verifying backup file {name}"))?;
        if copied != bytes {
            bail!("backup verification failed for {name}");
        }

        files.push(BackupFile {
            path: (*name).to_owned(),
            bytes: bytes.len() as u64,
            sha256: sha256_hex(&copied),
        });
    }

    if files.is_empty() {
        bail!("no recognized Rain World save files found in source directory");
    }

    let manifest = BackupManifest {
        format_version: 1,
        created_unix_seconds: SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .context("system clock is before Unix epoch")?
            .as_secs(),
        files,
    };
    if let Ok(directory) = fs::File::open(staging) {
        let _ = directory.sync_all();
    }

    let manifest_bytes = serde_json::to_vec_pretty(&manifest)?;
    let manifest_path: PathBuf = staging.join("manifest.json");
    let mut output = create_private_file(&manifest_path)?;
    output.write_all(&manifest_bytes)?;
    output.sync_all()?;

    let readback: BackupManifest = serde_json::from_slice(&fs::read(&manifest_path)?)?;
    if readback != manifest {
        bail!("backup manifest read-back failed");
    }
    for record in &readback.files {
        let copied = fs::read(staging.join(&record.path))?;
        if copied.len() as u64 != record.bytes || sha256_hex(&copied) != record.sha256 {
            bail!(
                "backup manifest hash verification failed for {}",
                record.path
            );
        }
    }

    if let Ok(directory) = fs::File::open(staging) {
        let _ = directory.sync_all();
    }

    Ok(manifest)
}

fn sha256_hex(bytes: &[u8]) -> String {
    Sha256::digest(bytes)
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect()
}

fn create_private_dir(path: &Path) -> Result<()> {
    let mut builder = fs::DirBuilder::new();
    #[cfg(unix)]
    {
        use std::os::unix::fs::DirBuilderExt;
        builder.mode(0o700);
    }
    builder
        .create(path)
        .with_context(|| format!("creating backup staging directory {}", path.display()))
}

fn create_private_file(path: &Path) -> Result<fs::File> {
    let mut options = OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    options
        .open(path)
        .with_context(|| format!("creating backup file {}", path.display()))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::fs::PermissionsExt;
    use tempfile::tempdir;

    #[test]
    fn creates_verified_backup_with_private_permissions() {
        let temp = tempdir().unwrap();
        let source = temp.path().join("source");
        fs::create_dir(&source).unwrap();
        fs::write(source.join("sav"), b"synthetic-save").unwrap();
        fs::write(source.join("unrelated.txt"), b"do-not-copy").unwrap();

        let destination = temp.path().join("backup");
        let manifest = create_backup(&source, &destination).unwrap();

        assert_eq!(manifest.files.len(), 1);
        assert_eq!(
            fs::read(destination.join("sav")).unwrap(),
            b"synthetic-save"
        );
        assert!(!destination.join("unrelated.txt").exists());
        assert_eq!(
            fs::metadata(&destination).unwrap().permissions().mode() & 0o777,
            0o700
        );
        assert_eq!(
            fs::metadata(destination.join("sav"))
                .unwrap()
                .permissions()
                .mode()
                & 0o777,
            0o600
        );
    }

    #[test]
    fn refuses_to_overwrite_existing_destination() {
        let temp = tempdir().unwrap();
        let source = temp.path().join("source");
        fs::create_dir(&source).unwrap();
        fs::write(source.join("sav"), b"synthetic-save").unwrap();
        let destination = temp.path().join("backup");
        fs::create_dir(&destination).unwrap();
        assert!(create_backup(&source, &destination).is_err());
    }

    #[test]
    fn rejects_symlinked_save_files() {
        let temp = tempdir().unwrap();
        let source = temp.path().join("source");
        fs::create_dir(&source).unwrap();
        let outside = temp.path().join("outside");
        fs::write(&outside, b"not-a-save").unwrap();
        std::os::unix::fs::symlink(&outside, source.join("sav")).unwrap();
        assert!(create_backup(&source, &temp.path().join("backup")).is_err());
    }
}
