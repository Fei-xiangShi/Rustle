mod install;
pub use install::cleanup_previous;
#[cfg(windows)]
pub use install::install_pending_msi;

use std::io::Read;
use std::path::{Path, PathBuf};
use std::time::Duration;

use anyhow::{Context, Result, ensure};
use reqwest::{Client, redirect::Policy};
use ring::{digest, signature};
use semver::Version;
use serde::Deserialize;
use tokio::io::AsyncWriteExt;

const PUBLIC_KEY: &str = include_str!("../public-key.hex");
const REPOSITORY: &str = "https://github.com/Fei-xiangShi/Rustle/releases";
const MAX_PACKAGE: u64 = 512 * 1024 * 1024;

#[derive(Deserialize)]
struct Manifest {
    schema_version: u32,
    package: String,
    channel: String,
    tag: String,
    version: String,
    artifacts: Vec<Artifact>,
}

#[derive(Deserialize, Debug)]
struct Artifact {
    name: String,
    size: u64,
    sha256: String,
}

fn public_key() -> Result<[u8; 32]> {
    let key = PUBLIC_KEY.trim();
    ensure!(key.len() == 64 && key.is_ascii(), "Missing release key");
    let mut bytes = [0; 32];
    for (index, byte) in bytes.iter_mut().enumerate() {
        *byte = u8::from_str_radix(&key[index * 2..index * 2 + 2], 16)?;
    }
    Ok(bytes)
}

fn validate_version(version: &str) -> Result<()> {
    let parsed = Version::parse(version)?;
    ensure!(parsed.pre.is_empty() && parsed.build.is_empty());
    ensure!(
        parsed
            .cmp_precedence(&Version::parse(env!("CARGO_PKG_VERSION"))?)
            .is_gt()
    );
    Ok(())
}

fn verify_manifest(
    key: &[u8],
    bytes: &[u8],
    sig: &[u8],
    version: &str,
    name: &str,
) -> Result<Artifact> {
    signature::UnparsedPublicKey::new(&signature::ED25519, key)
        .verify(bytes, sig)
        .map_err(|_| anyhow::anyhow!("Invalid update signature"))?;
    validate_version(version)?;
    let manifest: Manifest = serde_json::from_slice(bytes)?;
    ensure!(
        manifest.schema_version == 1
            && manifest.package == "rustle"
            && manifest.channel == "stable"
            && manifest.version == version
            && manifest.tag == format!("v{version}")
    );
    let mut matches = manifest
        .artifacts
        .into_iter()
        .filter(|item| item.name == name);
    let item = matches.next().context("Missing platform package")?;
    ensure!(matches.next().is_none() && (1..=MAX_PACKAGE).contains(&item.size));
    ensure!(item.sha256.len() == 64 && item.sha256.bytes().all(|byte| byte.is_ascii_hexdigit()));
    Ok(item)
}

fn client() -> Result<Client> {
    Ok(Client::builder()
        .https_only(true)
        .connect_timeout(Duration::from_secs(12))
        .read_timeout(Duration::from_secs(30))
        .timeout(Duration::from_secs(1800))
        .redirect(Policy::custom(|attempt| {
            if attempt.previous().len() < 5
                && attempt.url().scheme() == "https"
                && matches!(
                    attempt.url().host_str(),
                    Some(
                        "github.com"
                            | "release-assets.githubusercontent.com"
                            | "objects.githubusercontent.com"
                    )
                )
            {
                attempt.follow()
            } else {
                attempt.error("Invalid update redirect")
            }
        }))
        .build()?)
}

async fn small_file(client: &Client, url: String, limit: usize) -> Result<Vec<u8>> {
    let mut response = client
        .get(url)
        .timeout(Duration::from_secs(30))
        .send()
        .await?
        .error_for_status()?;
    let mut bytes = Vec::new();
    while let Some(chunk) = response.chunk().await? {
        ensure!(bytes.len() + chunk.len() <= limit);
        bytes.extend_from_slice(&chunk);
    }
    Ok(bytes)
}

fn verify_file(path: &Path, item: &Artifact) -> Result<()> {
    let mut file = std::fs::File::open(path)?;
    ensure!(file.metadata()?.len() == item.size);
    let mut hash = digest::Context::new(&digest::SHA256);
    let mut buffer = [0; 65536];
    loop {
        let count = file.read(&mut buffer)?;
        if count == 0 {
            break;
        }
        hash.update(&buffer[..count]);
    }
    let actual: String = hash
        .finish()
        .as_ref()
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect();
    ensure!(actual == item.sha256, "Invalid package checksum");
    Ok(())
}

pub fn supported() -> bool {
    public_key().is_ok() && install::target().is_some()
}

pub fn package_kind() -> &'static str {
    install::target().map_or("unknown", |target| target.package_kind())
}

pub fn open_release(version: &str) -> Result<()> {
    validate_version(version)?;
    let url = format!("{REPOSITORY}/tag/v{version}");
    #[cfg(windows)]
    let mut command = std::process::Command::new("explorer.exe");
    #[cfg(target_os = "macos")]
    let mut command = std::process::Command::new("/usr/bin/open");
    #[cfg(not(any(windows, target_os = "macos")))]
    let mut command = std::process::Command::new("xdg-open");
    command.arg(url).spawn()?;
    Ok(())
}

fn directory() -> Result<PathBuf> {
    let dirs =
        directories::ProjectDirs::from("com", "rustle", "Rustle").context("No data directory")?;
    Ok(dirs.data_local_dir().join("updates"))
}

pub struct Download {
    _lock: std::fs::File,
    staging: tempfile::TempDir,
    item: Artifact,
    target: install::Target,
    version: String,
}

pub async fn download(version: &str, mut progress: impl FnMut(u64, u64)) -> Result<Download> {
    validate_version(version)?;
    let target = install::target().context("Unsupported installation")?;
    let root = directory()?;
    std::fs::create_dir_all(&root)?;
    let lock = std::fs::File::options()
        .write(true)
        .create(true)
        .truncate(false)
        .open(root.join("update.lock"))?;
    lock.try_lock()?;
    let staging = tempfile::Builder::new()
        .prefix("download-")
        .tempdir_in(root)?;
    let base = format!("{REPOSITORY}/download/v{version}");
    let client = client()?;
    let manifest = small_file(&client, format!("{base}/release-manifest.json"), 65536).await?;
    let sig = small_file(&client, format!("{base}/release-manifest.json.sig"), 64).await?;
    let item = verify_manifest(
        &public_key()?,
        &manifest,
        &sig,
        version,
        &target.name(version),
    )?;
    #[cfg(windows)]
    {
        std::fs::write(staging.path().join("manifest"), &manifest)?;
        std::fs::write(staging.path().join("signature"), &sig)?;
    }
    let mut response = client
        .get(format!("{base}/{}", item.name))
        .send()
        .await?
        .error_for_status()?;
    ensure!(
        response
            .content_length()
            .is_none_or(|size| size == item.size)
    );
    let mut file = tokio::fs::File::create_new(staging.path().join(&item.name)).await?;
    let mut received = 0;
    let mut last = std::time::Instant::now();
    while let Some(chunk) = response.chunk().await? {
        received += chunk.len() as u64;
        ensure!(received <= item.size);
        file.write_all(&chunk).await?;
        if last.elapsed() >= Duration::from_millis(150) || received == item.size {
            progress(received, item.size);
            last = std::time::Instant::now();
        }
    }
    ensure!(received == item.size);
    file.flush().await?;
    file.sync_all().await?;
    drop(file);
    Ok(Download {
        _lock: lock,
        staging,
        item,
        target,
        version: version.to_owned(),
    })
}

impl Download {
    pub fn apply(self) -> Result<()> {
        let package = self.staging.path().join(&self.item.name);
        verify_file(&package, &self.item)?;
        self.target
            .apply(&package, &self.item, self.staging, &self.version)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ring::signature::{Ed25519KeyPair, KeyPair};
    use serde_json::json;

    #[test]
    fn signed_bytes_bind_package_channel_version_and_artifact() {
        let key = Ed25519KeyPair::from_seed_unchecked(&[9; 32]).unwrap();
        let public = key.public_key().as_ref();
        let asset = json!({"name":"package", "size":42, "sha256":"ab".repeat(32)});
        let manifest = json!({"schema_version":1, "package":"rustle", "version":"999.0.0",
            "tag":"v999.0.0", "channel":"stable", "artifacts":[asset]});
        let bytes = serde_json::to_vec(&manifest).unwrap();
        let sig = key.sign(&bytes);
        let verify = |data: &[u8], signature: &[u8]| {
            verify_manifest(public, data, signature, "999.0.0", "package")
        };
        assert_eq!(verify(&bytes, sig.as_ref()).unwrap().size, 42);
        assert!(verify(&bytes, &[]).is_err());
        assert!(verify(&[bytes.as_slice(), b"\n"].concat(), sig.as_ref()).is_err());
        assert!(verify_manifest(public, &bytes, sig.as_ref(), "999.0.1", "package").is_err());
        assert!(verify_manifest(public, &bytes, sig.as_ref(), "999.0.0", "other").is_err());
        for (field, value) in [
            ("schema_version", json!(2)),
            ("channel", json!("preview")),
            ("package", json!("other")),
            ("tag", json!("v1.0.0")),
            ("artifacts", json!([asset, asset])),
        ] {
            let mut invalid = manifest.clone();
            invalid[field] = value;
            let data = serde_json::to_vec(&invalid).unwrap();
            assert!(verify(&data, key.sign(&data).as_ref()).is_err());
        }
    }

    #[test]
    fn rejects_downgrades_and_unstable_versions() {
        for version in [
            env!("CARGO_PKG_VERSION"),
            "0.0.0",
            "999.0.0-beta",
            "999.0.0+other",
            "../path",
        ] {
            assert!(validate_version(version).is_err());
        }
    }

    #[test]
    fn verifies_actual_file_size_and_content() {
        let file = tempfile::NamedTempFile::new().unwrap();
        let item = Artifact {
            name: "test".into(),
            size: 3,
            sha256: "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad".into(),
        };
        for (content, valid) in [
            ("abc", true),
            ("abd", false),
            ("ab", false),
            ("abcd", false),
        ] {
            std::fs::write(file.path(), content).unwrap();
            assert_eq!(verify_file(file.path(), &item).is_ok(), valid);
        }
    }
}
