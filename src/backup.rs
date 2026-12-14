use std::fs::{File, Metadata};
use std::io::{Read, Seek, SeekFrom, Write};
use std::os::unix::fs::MetadataExt;
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use anyhow::{Context, Result, bail};
use rustix::fs::{
    AtFlags, Mode, OFlags, RenameFlags, fchmod, mkdirat, open, openat, renameat_with, statat,
    unlinkat,
};
use rustix::io::Errno;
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

#[derive(Debug, Clone, PartialEq, Eq)]
struct Stamp {
    device: u64,
    inode: u64,
    mode: u32,
    size: u64,
    modified: (i64, i64),
    changed: (i64, i64),
}

impl Stamp {
    fn from_meta(meta: &Metadata) -> Self {
        Self {
            device: meta.dev(),
            inode: meta.ino(),
            mode: meta.mode(),
            size: meta.len(),
            modified: (meta.mtime(), meta.mtime_nsec()),
            changed: (meta.ctime(), meta.ctime_nsec()),
        }
    }
}

struct SourceFile {
    name: &'static str,
    file: File,
    stamp: Stamp,
}

/// Caller must ensure no game, Steam Cloud, or other process is writing the source.
/// Double acquisition detects observable changes, not an atomic multi-file snapshot.
pub fn create_backup(source: &Path, destination: &Path) -> Result<BackupManifest> {
    create_backup_with_hooks(source, destination, || Ok(()), File::sync_all)
}

fn open_directory(path: &Path) -> Result<File> {
    // Normalize trailing slashes/dots so the final-component NOFOLLOW is effective.
    let path: PathBuf = path.components().collect();
    let path = if path.as_os_str().is_empty() {
        Path::new(".")
    } else {
        &path
    };
    Ok(File::from(
        open(
            path,
            OFlags::RDONLY | OFlags::DIRECTORY | OFlags::NOFOLLOW | OFlags::CLOEXEC,
            Mode::empty(),
        )
        .context("opening directory without following its final symlink")?,
    ))
}

fn same_directory(a: &File, b: &File) -> Result<bool> {
    let a = a.metadata()?;
    let b = b.metadata()?;
    Ok(a.dev() == b.dev() && a.ino() == b.ino())
}

fn create_backup_with_hooks(
    source: &Path,
    destination: &Path,
    before_verify: impl FnOnce() -> Result<()>,
    sync_parent: impl FnOnce(&File) -> std::io::Result<()>,
) -> Result<BackupManifest> {
    let source_dir = open_directory(source).context("opening backup source")?;
    let source_canonical = source
        .canonicalize()
        .context("resolving source directory")?;
    let requested_parent = destination
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."));
    let parent_path = requested_parent
        .canonicalize()
        .context("resolving destination parent")?;
    if parent_path.starts_with(&source_canonical) {
        bail!("backup destination must be outside the source directory");
    }
    let parent = open_directory(&parent_path).context("opening destination parent")?;
    let name = destination
        .file_name()
        .context("destination must have a final directory name")?;
    match statat(&parent, name, AtFlags::SYMLINK_NOFOLLOW) {
        Ok(_) => bail!("backup destination already exists"),
        Err(Errno::NOENT) => {}
        Err(error) => return Err(error).context("checking destination"),
    }

    let mut sources = acquire_sources(&source_dir)?;
    if sources.is_empty() {
        bail!("no recognized Rain World save files found in source directory");
    }
    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .context("clock before Unix epoch")?;
    let stage_name = format!(
        ".rwprogress-stage-{}-{}",
        std::process::id(),
        now.as_nanos()
    );
    mkdirat(
        &parent,
        stage_name.as_str(),
        Mode::from_bits_truncate(0o700),
    )
    .context("creating exclusive backup staging directory")?;
    let stage =
        match openat(
            &parent,
            stage_name.as_str(),
            OFlags::RDONLY | OFlags::DIRECTORY | OFlags::NOFOLLOW | OFlags::CLOEXEC,
            Mode::empty(),
        ) {
            Ok(fd) => File::from(fd),
            Err(error) => return Err(error).context(
                "opening newly created staging directory; check for a private staging directory",
            ),
        };
    let mut created = Vec::new();
    let result = (|| {
        fchmod(&stage, Mode::from_bits_truncate(0o700))
            .context("setting private staging permissions")?;
        let manifest = build_backup(&mut sources, &stage, &mut created, now.as_secs())?;
        before_verify()?;
        verify_sources(&source_dir, &sources, &manifest)?;
        if !same_directory(&source_dir, &open_directory(source)?)? {
            bail!("source directory changed during backup");
        }
        if !same_directory(
            &parent,
            &open_directory(requested_parent.canonicalize()?.as_path())?,
        )? {
            bail!("destination parent changed during backup");
        }
        let current_stage = File::from(openat(
            &parent,
            stage_name.as_str(),
            OFlags::RDONLY | OFlags::DIRECTORY | OFlags::NOFOLLOW | OFlags::CLOEXEC,
            Mode::empty(),
        )?);
        if !same_directory(&stage, &current_stage)? {
            bail!("staging directory changed during backup");
        }
        stage
            .sync_all()
            .context("syncing staging directory before publication")?;
        // RENAME_NOREPLACE is atomic even if another process creates an empty directory
        // after our initial check. Never fall back to ordinary rename.
        renameat_with(
            &parent,
            stage_name.as_str(),
            &parent,
            name,
            RenameFlags::NOREPLACE,
        )
        .context("atomic no-replace backup publication failed")?;
        Ok(manifest)
    })();

    match result {
        Ok(manifest) => {
            // Publication already happened. Do not remove a published backup on sync failure.
            sync_parent(&parent).context("backup published but destination directory sync failed; verify destination before retrying")?;
            Ok(manifest)
        }
        Err(error) => {
            if let Err(cleanup) = clean_stage(&parent, &stage_name, &stage, &created) {
                return Err(error)
                    .context(format!("private staging cleanup incomplete: {cleanup:#}"));
            }
            Err(error)
        }
    }
}

fn acquire_sources(source_dir: &File) -> Result<Vec<SourceFile>> {
    let mut sources = Vec::new();
    for &name in recognized_save_files() {
        // NONBLOCK avoids hanging if a recognized name is replaced with a FIFO.
        // Inspect and read the exact same descriptor, never reopen a checked path to copy.
        let fd = match openat(
            source_dir,
            name,
            OFlags::RDONLY | OFlags::NOFOLLOW | OFlags::NONBLOCK | OFlags::CLOEXEC,
            Mode::empty(),
        ) {
            Ok(fd) => fd,
            Err(Errno::NOENT) => continue,
            Err(error) => {
                return Err(error).with_context(|| {
                    format!("opening save file {name} without following symlinks")
                });
            }
        };
        let file = File::from(fd);
        let meta = file.metadata()?;
        if !meta.is_file() {
            bail!("refusing non-regular save file: {name}");
        }
        sources.push(SourceFile {
            name,
            file,
            stamp: Stamp::from_meta(&meta),
        });
    }
    Ok(sources)
}

fn read_checked(source: &mut SourceFile) -> Result<Vec<u8>> {
    if Stamp::from_meta(&source.file.metadata()?) != source.stamp {
        bail!("source changed before reading: {}", source.name);
    }
    source.file.seek(SeekFrom::Start(0))?;
    let mut bytes = Vec::new();
    source
        .file
        .read_to_end(&mut bytes)
        .with_context(|| format!("reading {}", source.name))?;
    if Stamp::from_meta(&source.file.metadata()?) != source.stamp
        || bytes.len() as u64 != source.stamp.size
    {
        bail!("source changed while reading: {}", source.name);
    }
    Ok(bytes)
}

fn compare_inventory(expected: &[SourceFile], actual: &[SourceFile]) -> Result<()> {
    if expected.len() != actual.len()
        || expected
            .iter()
            .zip(actual)
            .any(|(a, b)| a.name != b.name || a.stamp != b.stamp)
    {
        bail!("recognized source files changed during backup");
    }
    Ok(())
}

fn verify_sources(
    source_dir: &File,
    expected: &[SourceFile],
    manifest: &BackupManifest,
) -> Result<()> {
    let mut actual = acquire_sources(source_dir)?;
    compare_inventory(expected, &actual)?;
    for (file, record) in actual.iter_mut().zip(&manifest.files) {
        let bytes = read_checked(file)?;
        if sha256_hex(&bytes) != record.sha256 || bytes.len() as u64 != record.bytes {
            bail!("source contents changed during backup: {}", file.name);
        }
    }
    // Recheck the whole set after the second read, including additions/removals.
    compare_inventory(expected, &acquire_sources(source_dir)?)?;
    Ok(())
}

fn build_backup(
    sources: &mut [SourceFile],
    stage: &File,
    created: &mut Vec<String>,
    now: u64,
) -> Result<BackupManifest> {
    let mut files = Vec::new();
    for source in sources {
        let bytes = read_checked(source)?;
        write_verified(stage, source.name, &bytes, created)?;
        files.push(BackupFile {
            path: source.name.to_owned(),
            bytes: bytes.len() as u64,
            sha256: sha256_hex(&bytes),
        });
    }
    let manifest = BackupManifest {
        format_version: 1,
        created_unix_seconds: now,
        files,
    };
    let manifest_bytes = serde_json::to_vec_pretty(&manifest)?;
    write_verified(stage, "manifest.json", &manifest_bytes, created)?;
    let readback: BackupManifest =
        serde_json::from_slice(&read_stage_file(stage, "manifest.json")?)
            .map_err(|_| anyhow::anyhow!("invalid backup manifest read-back"))?;
    if readback != manifest {
        bail!("backup manifest read-back failed");
    }
    for record in &readback.files {
        let bytes = read_stage_file(stage, &record.path)?;
        if bytes.len() as u64 != record.bytes || sha256_hex(&bytes) != record.sha256 {
            bail!("backup manifest hash verification failed");
        }
    }
    Ok(manifest)
}

fn write_verified(stage: &File, name: &str, bytes: &[u8], created: &mut Vec<String>) -> Result<()> {
    let fd = openat(
        stage,
        name,
        OFlags::RDWR | OFlags::CREATE | OFlags::EXCL | OFlags::NOFOLLOW | OFlags::CLOEXEC,
        Mode::from_bits_truncate(0o600),
    )
    .context("creating private backup file")?;
    created.push(name.to_owned());
    fchmod(&fd, Mode::from_bits_truncate(0o600)).context("setting private file permissions")?;
    let mut file = File::from(fd);
    file.write_all(bytes)?;
    file.sync_all().context("syncing backup file")?;
    file.seek(SeekFrom::Start(0))?;
    let mut copied = Vec::new();
    file.read_to_end(&mut copied)?;
    if copied != bytes {
        bail!("backup file read-back mismatch");
    }
    Ok(())
}

fn read_stage_file(stage: &File, name: &str) -> Result<Vec<u8>> {
    let fd = openat(
        stage,
        name,
        OFlags::RDONLY | OFlags::NOFOLLOW | OFlags::NONBLOCK | OFlags::CLOEXEC,
        Mode::empty(),
    )?;
    let mut file = File::from(fd);
    if !file.metadata()?.is_file() {
        bail!("non-regular staging file");
    }
    let mut bytes = Vec::new();
    file.read_to_end(&mut bytes)?;
    Ok(bytes)
}

fn clean_stage(parent: &File, name: &str, stage: &File, created: &[String]) -> Result<()> {
    let current = File::from(openat(
        parent,
        name,
        OFlags::RDONLY | OFlags::DIRECTORY | OFlags::NOFOLLOW | OFlags::CLOEXEC,
        Mode::empty(),
    )?);
    if !same_directory(stage, &current)? {
        bail!("staging identity changed; refusing cleanup");
    }
    for file in created {
        unlinkat(stage, file.as_str(), AtFlags::empty())?;
    }
    unlinkat(parent, name, AtFlags::REMOVEDIR)?;
    Ok(())
}

fn sha256_hex(bytes: &[u8]) -> String {
    format!("{:x}", Sha256::digest(bytes))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;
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

    fn setup() -> (tempfile::TempDir, PathBuf, PathBuf) {
        let tmp = tempdir().unwrap();
        let source = tmp.path().join("source");
        fs::create_dir(&source).unwrap();
        fs::write(source.join("sav"), b"synthetic-save").unwrap();
        let destination = tmp.path().join("destination");
        (tmp, source, destination)
    }

    #[test]
    fn atomic_publication_refuses_directory_created_after_precheck() {
        let (tmp, source, destination) = setup();
        let mut destination_inode = 0;
        let result = create_backup_with_hooks(
            &source,
            &destination,
            || {
                fs::create_dir(&destination)?;
                destination_inode = fs::metadata(&destination)?.ino();
                Ok(())
            },
            File::sync_all,
        );
        assert!(result.is_err());
        assert_eq!(fs::metadata(&destination).unwrap().ino(), destination_inode);
        assert_eq!(fs::read_dir(&destination).unwrap().count(), 0);
        assert_eq!(fs::read_dir(tmp.path()).unwrap().count(), 2);
    }

    #[test]
    fn detects_source_replacement_by_symlink_after_acquisition() {
        let (tmp, source, destination) = setup();
        let outside = tmp.path().join("outside");
        fs::write(&outside, b"outside synthetic data").unwrap();
        let result = create_backup_with_hooks(
            &source,
            &destination,
            || {
                fs::rename(source.join("sav"), source.join("previous"))?;
                std::os::unix::fs::symlink(&outside, source.join("sav"))?;
                Ok(())
            },
            File::sync_all,
        );
        assert!(result.is_err());
        assert!(!destination.exists());
        assert_eq!(fs::read(&outside).unwrap(), b"outside synthetic data");
        assert_eq!(fs::read_dir(tmp.path()).unwrap().count(), 2);
    }

    #[test]
    fn detects_source_file_changes_and_membership_changes() {
        for change in ["modify", "add", "remove", "replace"] {
            let (tmp, source, destination) = setup();
            let result = create_backup_with_hooks(
                &source,
                &destination,
                || {
                    match change {
                        "modify" => fs::write(source.join("sav"), b"changed-save!!")?,
                        "add" => fs::write(source.join("options"), b"new options")?,
                        "remove" => fs::remove_file(source.join("sav"))?,
                        "replace" => {
                            fs::rename(source.join("sav"), source.join("old"))?;
                            fs::write(source.join("sav"), b"synthetic-save")?;
                        }
                        _ => unreachable!(),
                    }
                    Ok(())
                },
                File::sync_all,
            );
            assert!(result.is_err(), "{change}");
            assert!(!destination.exists());
            assert_eq!(fs::read_dir(tmp.path()).unwrap().count(), 1);
        }
    }

    #[test]
    fn detects_source_directory_replacement() {
        let (tmp, source, destination) = setup();
        let result = create_backup_with_hooks(
            &source,
            &destination,
            || {
                fs::rename(&source, tmp.path().join("previous"))?;
                fs::create_dir(&source)?;
                fs::write(source.join("sav"), b"synthetic-save")?;
                Ok(())
            },
            File::sync_all,
        );
        assert!(result.is_err());
        assert!(!destination.exists());
    }

    #[test]
    fn refuses_symlinked_source_directory_and_nonregular_file() {
        let (tmp, source, destination) = setup();
        let alias = tmp.path().join("alias");
        std::os::unix::fs::symlink(&source, &alias).unwrap();
        assert!(create_backup(&alias, &destination).is_err());
        assert!(create_backup(&alias.join("."), &destination).is_err());
        fs::remove_file(source.join("sav")).unwrap();
        fs::create_dir(source.join("sav")).unwrap();
        assert!(create_backup(&source, &destination).is_err());
        assert!(!destination.exists());
    }

    #[test]
    fn parent_sync_failure_is_not_reported_as_success_or_rolled_back() {
        let (_tmp, source, destination) = setup();
        let error = create_backup_with_hooks(
            &source,
            &destination,
            || Ok(()),
            |_| Err(std::io::Error::other("injected parent sync failure")),
        )
        .unwrap_err();
        assert!(format!("{error:#}").contains("published but destination directory sync failed"));
        assert_eq!(
            fs::read(destination.join("sav")).unwrap(),
            b"synthetic-save"
        );
        assert!(destination.join("manifest.json").is_file());
        assert!(create_backup(&source, &destination).is_err());
    }

    #[test]
    fn refuses_destination_inside_source() {
        let (_tmp, source, _destination) = setup();
        let dest = source.join("backup");
        assert!(create_backup(&source, &dest).is_err());
        assert!(!dest.exists());
    }
}
