//! Updating the app in place.
//!
//! Every build that GitHub publishes carries its number. Next to the
//! downloads the release holds `version.json`, which names the newest
//! build and the checksum of each download. A build that finds a higher
//! number there offers the update, downloads the file for its system,
//! puts it where the running app is, and starts it again.
//!
//! Builds made by hand have no number and never update themselves.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::Duration;

use serde::Deserialize;
use sha2::{Digest, Sha256};
use tokio::sync::{mpsc, oneshot};

use crate::i18n::{fill, t};

/// Where the newest build is published.
const DEFAULT_URL: &str = "https://github.com/EmreSarikaya35/rustcord/releases/download/latest";
/// Where a person can fetch a build by hand.
pub const DOWNLOADS_PAGE: &str = "https://github.com/EmreSarikaya35/rustcord/releases/latest";
/// No download is anywhere near this large; more is a mistake.
const MAX_BYTES: u64 = 1024 * 1024 * 1024;

/// The number of this build; `None` for a build made by hand.
pub fn build() -> Option<u64> {
    option_env!("RUSTCORD_BUILD").and_then(|number| number.parse().ok())
}

/// The first characters of the commit this build was made from.
pub fn commit() -> Option<&'static str> {
    option_env!("RUSTCORD_COMMIT")
        .filter(|commit| !commit.is_empty())
        .map(|commit| commit.get(..7).unwrap_or(commit))
}

/// The name of this system's download in `version.json`.
fn platform() -> Option<&'static str> {
    if cfg!(target_os = "macos") {
        Some("macos")
    } else if cfg!(all(target_os = "linux", target_arch = "x86_64")) {
        Some("linux-x86_64")
    } else if cfg!(all(target_os = "windows", target_arch = "x86_64")) {
        Some("windows-x86_64")
    } else {
        None
    }
}

/// Whether this build can update itself at all.
pub fn supported() -> bool {
    build().is_some() && platform().is_some()
}

/// `version.json` as the release holds it.
#[derive(Clone, Debug, Deserialize, PartialEq, Eq)]
struct Manifest {
    build: u64,
    #[serde(default)]
    commit: String,
    /// What changed, in a line.
    #[serde(default)]
    notes: String,
    #[serde(default)]
    assets: HashMap<String, Asset>,
}

#[derive(Clone, Debug, Deserialize, PartialEq, Eq)]
struct Asset {
    name: String,
    sha256: String,
    size: u64,
}

/// A newer build that can be installed.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Available {
    pub build: u64,
    pub notes: String,
    url: String,
    sha256: String,
    size: u64,
}

impl Available {
    /// How many bytes the download has.
    pub fn size(&self) -> u64 {
        self.size
    }
}

/// A step of an update being installed.
pub enum Progress {
    Downloading {
        done: u64,
        total: u64,
    },
    Installing,
    /// The new app is in place; `relaunch` starts it.
    Ready(Relaunch),
    Failed(String),
}

/// How to start the app that was just installed.
pub struct Relaunch {
    program: PathBuf,
    args: Vec<PathBuf>,
}

fn base_url() -> String {
    std::env::var("RUSTCORD_UPDATE_URL")
        .ok()
        .filter(|url| crate::config::is_safe_address(url))
        .unwrap_or_else(|| DEFAULT_URL.to_owned())
        .trim_end_matches('/')
        .to_owned()
}

fn client() -> Result<reqwest::Client, String> {
    reqwest::Client::builder()
        .user_agent("rustcord-updater")
        .connect_timeout(Duration::from_secs(15))
        .build()
        .map_err(|error| error.to_string())
}

/// What the manifest offers this build: something only when it is newer
/// and has a download for this system.
fn offer(manifest: &Manifest, own: u64, platform: &str, base: &str) -> Option<Available> {
    if manifest.build <= own {
        return None;
    }
    let asset = manifest.assets.get(platform)?;
    // A name is a file of the release, never a path to somewhere else.
    let plain = !asset.name.is_empty()
        && asset
            .name
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '-' | '_'));
    if !plain || asset.size == 0 || asset.size > MAX_BYTES || asset.sha256.len() != 64 {
        return None;
    }
    Some(Available {
        build: manifest.build,
        notes: manifest.notes.lines().next().unwrap_or_default().to_owned(),
        url: format!("{base}/{}", asset.name),
        sha256: asset.sha256.to_lowercase(),
        size: asset.size,
    })
}

async fn fetch_manifest(base: &str) -> Result<Manifest, String> {
    let response = client()?
        .get(format!("{base}/version.json"))
        .timeout(Duration::from_secs(30))
        .send()
        .await
        .map_err(|error| error.to_string())?;
    if !response.status().is_success() {
        return Err(format!("version.json: {}", response.status()));
    }
    let body = response.bytes().await.map_err(|error| error.to_string())?;
    serde_json::from_slice(&body).map_err(|error| error.to_string())
}

/// Asks whether a newer build is out. `Ok(None)` means this one is the
/// newest. The receiver resolves on any executor.
pub fn check() -> oneshot::Receiver<Result<Option<Available>, String>> {
    let (sender, receiver) = oneshot::channel();
    crate::backend::runtime().spawn(async move {
        let result = match (build(), platform()) {
            (Some(own), Some(platform)) => {
                let base = base_url();
                fetch_manifest(&base)
                    .await
                    .map(|manifest| offer(&manifest, own, platform, &base))
            }
            _ => Ok(None),
        };
        if let Err(error) = &result {
            crate::log::line(&format!("update check failed: {error}"));
        }
        let _ = sender.send(result);
    });
    receiver
}

/// Downloads and installs a build. Its steps arrive on the receiver.
pub fn install(available: Available) -> mpsc::Receiver<Progress> {
    let (sender, receiver) = mpsc::channel(64);
    crate::backend::runtime().spawn(async move {
        let outcome = match download(&available, &sender).await {
            Ok(file) => {
                let _ = sender.send(Progress::Installing).await;
                tokio::task::spawn_blocking(move || put_in_place(&file))
                    .await
                    .unwrap_or_else(|error| Err(error.to_string()))
            }
            Err(error) => Err(error),
        };
        let _ = std::fs::remove_dir_all(work_dir());
        let step = match outcome {
            Ok(relaunch) => {
                crate::log::line(&format!("updated to build {}", available.build));
                Progress::Ready(relaunch)
            }
            Err(error) => {
                crate::log::line(&format!("update failed: {error}"));
                Progress::Failed(error)
            }
        };
        let _ = sender.send(step).await;
    });
    receiver
}

/// Starts the app that was installed. The caller quits right after.
pub fn relaunch(relaunch: &Relaunch) -> Result<(), String> {
    Command::new(&relaunch.program)
        .args(&relaunch.args)
        .spawn()
        .map(drop)
        .map_err(|error| error.to_string())
}

/// Removes what an earlier update left behind. Windows cannot delete the
/// old program while it still runs, so that happens on the next start.
pub fn clean_up() {
    std::thread::spawn(|| {
        let _ = std::fs::remove_dir_all(work_dir());
        if let Ok(target) = Target::find() {
            let old = target.old();
            let _ = if old.is_dir() {
                std::fs::remove_dir_all(&old)
            } else {
                std::fs::remove_file(&old)
            };
        }
    });
}

/// The folder a download is kept in while it is installed.
fn work_dir() -> PathBuf {
    dirs::cache_dir()
        .unwrap_or_else(std::env::temp_dir)
        .join("rustcord")
        .join("update")
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|byte| format!("{byte:02x}")).collect()
}

async fn download(
    available: &Available,
    steps: &mpsc::Sender<Progress>,
) -> Result<PathBuf, String> {
    use std::io::Write;

    let dir = work_dir();
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).map_err(|error| error.to_string())?;
    let name = available.url.rsplit('/').next().unwrap_or("download");
    let path = dir.join(name);
    let mut file = std::fs::File::create(&path).map_err(|error| error.to_string())?;

    let mut response = client()?
        .get(&available.url)
        .send()
        .await
        .map_err(|error| error.to_string())?;
    if !response.status().is_success() {
        return Err(format!("{name}: {}", response.status()));
    }
    let mut hasher = Sha256::new();
    let mut done = 0u64;
    let mut reported = 0u64;
    loop {
        // A download that stops moving is given up on.
        let chunk = tokio::time::timeout(Duration::from_secs(60), response.chunk())
            .await
            .map_err(|_| t("The download stopped.").to_owned())?
            .map_err(|error| error.to_string())?;
        let Some(chunk) = chunk else { break };
        done += chunk.len() as u64;
        if done > available.size {
            break;
        }
        hasher.update(&chunk);
        file.write_all(&chunk).map_err(|error| error.to_string())?;
        if done - reported >= available.size / 200 {
            reported = done;
            let _ = steps.try_send(Progress::Downloading {
                done,
                total: available.size,
            });
        }
    }
    file.flush().map_err(|error| error.to_string())?;
    drop(file);
    if done != available.size || hex(&hasher.finalize()) != available.sha256 {
        return Err(t("The download did not arrive whole. Try again.").to_owned());
    }
    Ok(path)
}

/// What gets replaced: the app bundle on macOS, the program elsewhere.
struct Target {
    path: PathBuf,
}

impl Target {
    fn find() -> Result<Self, String> {
        let exe = std::env::current_exe().map_err(|error| error.to_string())?;
        if cfg!(target_os = "macos") {
            let exe = exe.canonicalize().unwrap_or(exe);
            let bundle = exe
                .ancestors()
                .find(|path| path.extension().is_some_and(|ext| ext == "app"))
                .ok_or_else(|| t("rustcord is not running from an app.").to_owned())?;
            Ok(Self {
                path: bundle.to_owned(),
            })
        } else {
            Ok(Self { path: exe })
        }
    }

    fn sibling(&self, prefix: &str) -> PathBuf {
        let name = self
            .path
            .file_name()
            .map(|name| name.to_string_lossy().into_owned())
            .unwrap_or_default();
        self.path.with_file_name(format!(".{prefix}-{name}"))
    }

    /// Where the new one waits before the swap.
    fn staged(&self) -> PathBuf {
        self.sibling("new")
    }

    /// Where the running one is moved to.
    fn old(&self) -> PathBuf {
        self.sibling("old")
    }

    /// Puts what is at `staged` where the running app is. A running
    /// program can be renamed on every system, though not overwritten on
    /// Windows.
    fn swap(&self) -> Result<(), String> {
        let (staged, old) = (self.staged(), self.old());
        remove(&old);
        std::fs::rename(&self.path, &old).map_err(|error| self.not_writable(&error))?;
        if let Err(error) = std::fs::rename(&staged, &self.path) {
            // Back to how it was.
            let _ = std::fs::rename(&old, &self.path);
            remove(&staged);
            return Err(self.not_writable(&error));
        }
        // Fails on Windows while this program runs; `clean_up` gets it.
        remove(&old);
        Ok(())
    }

    fn not_writable(&self, error: &std::io::Error) -> String {
        let folder = self
            .path
            .parent()
            .map(|folder| folder.display().to_string())
            .unwrap_or_default();
        fill(
            t("rustcord could not be replaced in {folder}: {error}"),
            &[("folder", &folder), ("error", error)],
        )
    }
}

fn remove(path: &Path) {
    let _ = if path.is_dir() && !path.is_symlink() {
        std::fs::remove_dir_all(path)
    } else {
        std::fs::remove_file(path)
    };
}

/// Runs a tool of the system and waits for it.
fn run(program: &str, args: &[&std::ffi::OsStr]) -> Result<(), String> {
    let mut command = Command::new(program);
    command.args(args);
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        // No console window flashes up.
        command.creation_flags(0x0800_0000);
    }
    let output = command
        .output()
        .map_err(|error| format!("{program}: {error}"))?;
    if output.status.success() {
        Ok(())
    } else {
        let said = String::from_utf8_lossy(&output.stderr);
        Err(format!("{program}: {}", said.trim()))
    }
}

/// Unpacks the download and swaps it for the running app.
fn put_in_place(file: &Path) -> Result<Relaunch, String> {
    let target = Target::find()?;
    remove(&target.staged());
    let result = stage(file, &target).and_then(|()| target.swap());
    if result.is_err() {
        remove(&target.staged());
    }
    result?;
    Ok(if cfg!(target_os = "macos") {
        Relaunch {
            program: "/usr/bin/open".into(),
            args: vec!["-n".into(), target.path],
        }
    } else {
        Relaunch {
            program: target.path,
            args: Vec::new(),
        }
    })
}

/// Puts the new app next to the running one, ready to be swapped in.
#[cfg(target_os = "macos")]
fn stage(file: &Path, target: &Target) -> Result<(), String> {
    let shown = target.path.to_string_lossy();
    // Opened straight from the disk image, or from the read-only copy
    // macOS runs a freshly downloaded app from: nothing there can be
    // replaced.
    if shown.starts_with("/Volumes/") || shown.contains("/AppTranslocation/") {
        return Err(t(
            "Move rustcord into the Applications folder and open it from there, then update.",
        )
        .to_owned());
    }
    let mount = work_dir().join("image");
    std::fs::create_dir_all(&mount).map_err(|error| error.to_string())?;
    run(
        "/usr/bin/hdiutil",
        &[
            "attach".as_ref(),
            "-nobrowse".as_ref(),
            "-readonly".as_ref(),
            "-noautoopen".as_ref(),
            "-mountpoint".as_ref(),
            mount.as_os_str(),
            file.as_os_str(),
        ],
    )?;
    let staged = target.staged();
    let copied = app_in(&mount).and_then(|app| {
        // Keeps the signature and everything else about the bundle.
        run("/usr/bin/ditto", &[app.as_os_str(), staged.as_os_str()])
    });
    let _ = run(
        "/usr/bin/hdiutil",
        &["detach".as_ref(), mount.as_os_str(), "-force".as_ref()],
    );
    copied?;
    // A mark that would make macOS ask before the first start.
    let _ = run(
        "/usr/bin/xattr",
        &[
            "-dr".as_ref(),
            "com.apple.quarantine".as_ref(),
            staged.as_os_str(),
        ],
    );
    // A bundle that arrived broken would not start; keep the old one.
    run(
        "/usr/bin/codesign",
        &[
            "--verify".as_ref(),
            "--deep".as_ref(),
            "--strict".as_ref(),
            staged.as_os_str(),
        ],
    )
}

/// The app inside a mounted disk image.
#[cfg(target_os = "macos")]
fn app_in(mount: &Path) -> Result<PathBuf, String> {
    std::fs::read_dir(mount)
        .map_err(|error| error.to_string())?
        .filter_map(|entry| entry.ok().map(|entry| entry.path()))
        .find(|path| path.extension().is_some_and(|ext| ext == "app"))
        .ok_or_else(|| "the disk image holds no app".to_owned())
}

#[cfg(not(target_os = "macos"))]
fn stage(file: &Path, target: &Target) -> Result<(), String> {
    let unpacked = work_dir().join("unpacked");
    std::fs::create_dir_all(&unpacked).map_err(|error| error.to_string())?;
    unpack(file, &unpacked)?;
    let name = if cfg!(windows) {
        "rustcord.exe"
    } else {
        "rustcord"
    };
    let program = unpacked.join("rustcord").join(name);
    if !program.is_file() {
        return Err("the download holds no program".to_owned());
    }
    let staged = target.staged();
    std::fs::copy(&program, &staged).map_err(|error| target.not_writable(&error))?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&staged, std::fs::Permissions::from_mode(0o755))
            .map_err(|error| error.to_string())?;
    }
    Ok(())
}

#[cfg(all(unix, not(target_os = "macos")))]
fn unpack(file: &Path, into: &Path) -> Result<(), String> {
    run(
        "tar",
        &[
            "-xzf".as_ref(),
            file.as_os_str(),
            "-C".as_ref(),
            into.as_os_str(),
        ],
    )
}

#[cfg(windows)]
fn unpack(file: &Path, into: &Path) -> Result<(), String> {
    // Windows has shipped a tar that reads zip files since 2018.
    let root = std::env::var("SystemRoot").unwrap_or_else(|_| r"C:\Windows".to_owned());
    let tar = format!(r"{root}\System32\tar.exe");
    let with_tar = run(
        &tar,
        &[
            "-xf".as_ref(),
            file.as_os_str(),
            "-C".as_ref(),
            into.as_os_str(),
        ],
    );
    if with_tar.is_ok() {
        return with_tar;
    }
    let script = format!(
        "Expand-Archive -LiteralPath '{}' -DestinationPath '{}' -Force",
        file.display().to_string().replace('\'', "''"),
        into.display().to_string().replace('\'', "''"),
    );
    run(
        "powershell.exe",
        &[
            "-NoProfile".as_ref(),
            "-NonInteractive".as_ref(),
            "-Command".as_ref(),
            script.as_ref(),
        ],
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    fn manifest(build: u64) -> Manifest {
        serde_json::from_value(serde_json::json!({
            "build": build,
            "commit": "0123456789abcdef",
            "notes": "Faster scrolling\n\nmore words",
            "assets": {
                "linux-x86_64": {
                    "name": "rustcord-linux-x86_64.tar.gz",
                    "sha256": "A".repeat(64),
                    "size": 1000,
                },
                "macos": {"name": "../evil", "sha256": "a".repeat(64), "size": 1000},
            },
        }))
        .unwrap()
    }

    #[test]
    fn only_a_higher_build_is_offered() {
        let base = "https://example.test/latest";
        assert_eq!(offer(&manifest(7), 7, "linux-x86_64", base), None);
        assert_eq!(offer(&manifest(6), 7, "linux-x86_64", base), None);
        let offered = offer(&manifest(8), 7, "linux-x86_64", base).unwrap();
        assert_eq!(offered.build, 8);
        assert_eq!(offered.notes, "Faster scrolling");
        assert_eq!(
            offered.url,
            "https://example.test/latest/rustcord-linux-x86_64.tar.gz"
        );
        assert_eq!(offered.sha256, "a".repeat(64));
    }

    #[test]
    fn a_build_without_a_download_for_this_system_is_not_offered() {
        let base = "https://example.test/latest";
        assert_eq!(offer(&manifest(8), 7, "windows-x86_64", base), None);
        // A name that leads out of the release is refused.
        assert_eq!(offer(&manifest(8), 7, "macos", base), None);
    }

    #[test]
    fn a_manifest_with_only_a_build_number_is_read() {
        let manifest: Manifest = serde_json::from_str(r#"{"build": 3}"#).unwrap();
        assert_eq!(manifest.build, 3);
        assert!(manifest.assets.is_empty());
    }

    #[test]
    fn bytes_are_written_as_lowercase_hex() {
        assert_eq!(hex(&[0, 15, 255]), "000fff");
    }

    #[test]
    fn the_new_and_old_copies_sit_next_to_the_program() {
        let target = Target {
            path: PathBuf::from("/opt/rustcord/rustcord"),
        };
        assert_eq!(target.staged(), Path::new("/opt/rustcord/.new-rustcord"));
        assert_eq!(target.old(), Path::new("/opt/rustcord/.old-rustcord"));
    }

    #[test]
    fn a_swap_replaces_the_program_and_leaves_nothing_behind() {
        let dir = std::env::temp_dir().join(format!("rustcord-swap-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let target = Target {
            path: dir.join("rustcord"),
        };
        std::fs::write(&target.path, "old").unwrap();
        std::fs::write(target.staged(), "new").unwrap();
        target.swap().unwrap();
        assert_eq!(std::fs::read_to_string(&target.path).unwrap(), "new");
        assert!(!target.staged().exists());
        assert!(!target.old().exists());
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
