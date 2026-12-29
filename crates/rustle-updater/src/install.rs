use super::{Artifact, verify_file};
use anyhow::{Context, Result, ensure};
use std::fs;
use std::path::{Path, PathBuf};

pub(super) struct Target {
    path: PathBuf,
    #[cfg(windows)]
    msi: bool,
}

pub(super) fn target() -> Option<Target> {
    let path = std::env::current_exe().ok()?;
    #[cfg(target_os = "linux")]
    {
        use std::io::Read;
        let appdir = PathBuf::from(std::env::var_os("APPDIR")?)
            .canonicalize()
            .ok()?;
        let image = PathBuf::from(std::env::var_os("APPIMAGE")?)
            .canonicalize()
            .ok()?;
        let mut header = [0; 11];
        if cfg!(target_arch = "x86_64")
            && path == appdir.join("usr/bin/rustle")
            && image.is_file()
            && fs::File::open(&image).ok()?.read_exact(&mut header).is_ok()
            && &header[8..] == b"AI\x02"
        {
            return Some(Target { path: image });
        }
    }
    #[cfg(windows)]
    if cfg!(target_arch = "x86_64") {
        let msi = match option_env!("RUSTLE_WINDOWS_PACKAGE")? {
            "msi" => true,
            "portable" => false,
            _ => return None,
        };
        return Some(Target { path, msi });
    }
    #[cfg(target_os = "macos")]
    if path.ends_with("Contents/MacOS/rustle") {
        let bundle = path.ancestors().nth(3)?;
        if bundle.extension()? == "app" && !bundle.starts_with("/Volumes") {
            return Some(Target {
                path: bundle.to_owned(),
            });
        }
    }
    None
}

impl Target {
    pub(super) fn package_kind(&self) -> &'static str {
        #[cfg(windows)]
        if self.msi {
            return "msi";
        }
        if cfg!(windows) {
            "portable"
        } else if cfg!(target_os = "macos") {
            "app"
        } else {
            "appimage"
        }
    }

    pub(super) fn name(&self, _version: &str) -> String {
        #[cfg(windows)]
        if self.msi {
            return format!("rustle-{_version}-windows-x86_64.msi");
        }
        if cfg!(windows) {
            "rustle-windows-x86_64.exe"
        } else if cfg!(target_os = "macos") {
            if cfg!(target_arch = "aarch64") {
                "rustle-macos-arm64.dmg"
            } else {
                "rustle-macos-x86_64.dmg"
            }
        } else {
            "rustle-x86_64.AppImage"
        }
        .to_owned()
    }

    fn backup(&self, version: &str) -> Result<PathBuf> {
        let mut name = std::ffi::OsString::from(".");
        name.push(self.path.file_name().context("Invalid target")?);
        name.push(format!(".rustle-backup-v{version}"));
        Ok(self.path.with_file_name(name))
    }

    pub(super) fn apply(
        &self,
        package: &Path,
        item: &Artifact,
        _staging: tempfile::TempDir,
        version: &str,
    ) -> Result<()> {
        #[cfg(windows)]
        if self.msi {
            let pending = super::directory()?.join("pending-msi");
            if pending.exists() {
                fs::remove_dir_all(&pending)?;
            }
            fs::rename(_staging.path(), pending)?;
            return Ok(());
        }
        let parent = self
            .path
            .parent()
            .context("Missing installation directory")?;
        let staging = tempfile::Builder::new()
            .prefix(".rustle-update-")
            .tempdir_in(parent)?;
        #[cfg(target_os = "macos")]
        let next = extract_bundle(package, staging.path(), item)?;
        #[cfg(not(target_os = "macos"))]
        let next = {
            let next = staging.path().join(&item.name);
            fs::copy(package, &next)?;
            #[cfg(unix)]
            {
                use std::os::unix::fs::PermissionsExt;
                fs::set_permissions(&next, fs::Permissions::from_mode(0o755))?;
            }
            fs::File::options().write(true).open(&next)?.sync_all()?;
            verify_file(&next, item)?;
            next
        };
        let backup = self.backup(version)?;
        ensure!(!backup.exists(), "Previous update backup still present");
        let receipt = _staging
            .path()
            .parent()
            .context("Invalid staging path")?
            .join(format!("applied-{version}"));
        fs::write(&receipt, self.path.as_os_str().as_encoded_bytes())?;
        #[cfg(target_os = "linux")]
        {
            fs::hard_link(&self.path, &backup)?;
            if let Err(error) = fs::rename(next, &self.path) {
                let _ = fs::remove_file(backup);
                return Err(error.into());
            }
            fs::File::open(parent)?.sync_all()?;
        }
        #[cfg(not(target_os = "linux"))]
        {
            fs::rename(&self.path, &backup)?;
            if let Err(error) = fs::rename(next, &self.path) {
                fs::rename(backup, &self.path)?;
                return Err(error.into());
            }
        }
        Ok(())
    }
}

pub fn cleanup_previous() -> Result<()> {
    let version = env!("CARGO_PKG_VERSION");
    let root = super::directory()?;
    if !root.is_dir() {
        return Ok(());
    }
    let lock = fs::File::options()
        .write(true)
        .create(true)
        .truncate(false)
        .open(root.join("update.lock"))?;
    if lock.try_lock().is_err() {
        return Ok(());
    }
    for entry in fs::read_dir(&root)? {
        let entry = entry?;
        if entry.file_type()?.is_dir()
            && entry.file_name().to_string_lossy().starts_with("download-")
        {
            fs::remove_dir_all(entry.path())?;
        }
    }
    #[cfg(windows)]
    if target().is_some_and(|target| target.msi) {
        let attempted = root.join("attempted-msi");
        if attempted
            .join(format!("rustle-{version}-windows-x86_64.msi"))
            .is_file()
        {
            fs::remove_dir_all(attempted)?;
        }
    }
    let receipt = root.join(format!("applied-{version}"));
    if !receipt.is_file() {
        return Ok(());
    }
    let Some(target) = target() else {
        return Ok(());
    };
    if fs::read(&receipt)? != target.path.as_os_str().as_encoded_bytes() {
        return Ok(());
    }
    let backup = target.backup(version)?;
    if backup.is_file() {
        fs::remove_file(&backup)?;
    }
    #[cfg(target_os = "macos")]
    if backup.is_dir() && backup.join("Contents/MacOS/rustle").is_file() {
        fs::remove_dir_all(backup)?;
    }
    fs::remove_file(receipt)?;
    Ok(())
}

#[cfg(windows)]
pub fn install_pending_msi() -> Result<()> {
    use std::os::windows::fs::OpenOptionsExt;
    let Some(target) = target().filter(|target| target.msi) else {
        return Ok(());
    };
    let root = super::directory()?;
    let pending = root.join("pending-msi");
    if !pending.is_dir() {
        return Ok(());
    }
    let lock = fs::File::options()
        .write(true)
        .open(root.join("update.lock"))?;
    lock.try_lock()?;
    let manifest = pending.join("manifest");
    let signature = pending.join("signature");
    ensure!(manifest.metadata()?.len() <= 65536 && signature.metadata()?.len() == 64);
    let bytes = fs::read(manifest)?;
    let version = serde_json::from_slice::<super::Manifest>(&bytes)?.version;
    let item = super::verify_manifest(
        &super::public_key()?,
        &bytes,
        &fs::read(signature)?,
        &version,
        &target.name(&version),
    )?;
    let attempted = root.join("attempted-msi");
    if attempted.exists() {
        fs::remove_dir_all(&attempted)?;
    }
    fs::rename(pending, &attempted)?;
    let package = attempted.join(&item.name);
    let _guard = fs::File::options()
        .read(true)
        .share_mode(1)
        .open(&package)?;
    verify_file(&package, &item)?;
    let mut folder = std::ffi::OsString::from("APPLICATIONFOLDER=");
    folder.push(target.path.parent().context("Invalid MSI installation")?);
    let system = PathBuf::from(std::env::var_os("SystemRoot").context("No system root")?);
    std::process::Command::new(system.join("System32/msiexec.exe"))
        .arg("/i")
        .arg(package)
        .args(["/passive", "/norestart"])
        .arg(folder)
        .spawn()?;
    Ok(())
}

#[cfg(target_os = "macos")]
fn extract_bundle(package: &Path, directory: &Path, item: &Artifact) -> Result<PathBuf> {
    use std::process::Command;
    let mount = tempfile::tempdir()?;
    verify_file(package, item)?;
    ensure!(
        Command::new("/usr/bin/hdiutil")
            .args([
                "attach",
                "-readonly",
                "-nobrowse",
                "-noautoopen",
                "-mountpoint"
            ])
            .arg(mount.path())
            .arg(package)
            .status()?
            .success()
    );
    let next = directory.join("Rustle.app");
    let copied = Command::new("/usr/bin/ditto")
        .arg(mount.path().join("Rustle.app"))
        .arg(&next)
        .status();
    ensure!(
        Command::new("/usr/bin/hdiutil")
            .arg("detach")
            .arg(mount.path())
            .status()?
            .success()
    );
    ensure!(copied?.success() && next.join("Contents/MacOS/rustle").is_file());
    Ok(next)
}

#[cfg(all(test, target_os = "linux"))]
mod tests {
    use super::*;
    use std::os::unix::fs::PermissionsExt;

    #[test]
    fn failed_verification_preserves_original_and_success_keeps_backup() {
        let root = tempfile::tempdir().unwrap();
        let target = Target {
            path: root.path().join("player.AppImage"),
        };
        fs::write(&target.path, b"old").unwrap();
        let item = Artifact {
            name: target.name("999.0.0"),
            size: 3,
            sha256: "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad".into(),
        };
        let apply = |data| {
            let stage = tempfile::tempdir_in(root.path()).unwrap();
            let path = stage.path().join(&item.name);
            fs::write(&path, data).unwrap();
            target.apply(&path, &item, stage, "999.0.0")
        };
        assert!(apply(b"bad").is_err());
        assert_eq!(fs::read(&target.path).unwrap(), b"old");
        apply(b"abc").unwrap();
        assert_eq!(fs::read(&target.path).unwrap(), b"abc");
        assert_ne!(
            target.path.metadata().unwrap().permissions().mode() & 0o100,
            0
        );
        assert_eq!(fs::read(target.backup("999.0.0").unwrap()).unwrap(), b"old");
        assert!(apply(b"abc").is_err());
    }
}
