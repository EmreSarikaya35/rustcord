//! A small diagnostics log on disk, for problem reports.
//!
//! Only protocol trouble is written: event names and parse errors. Message
//! contents and credentials never are.

use std::fs::{File, OpenOptions};
use std::io::Write;
use std::path::PathBuf;
use std::sync::{Mutex, OnceLock};

/// The log starts over once it reaches this size.
const MAX_BYTES: u64 = 512 * 1024;

pub fn path() -> Option<PathBuf> {
    Some(
        dirs::data_local_dir()?
            .join("rustcord")
            .join("rustcord.log"),
    )
}

fn file() -> &'static Mutex<Option<File>> {
    static FILE: OnceLock<Mutex<Option<File>>> = OnceLock::new();
    FILE.get_or_init(|| {
        let open = || {
            let path = path()?;
            std::fs::create_dir_all(path.parent()?).ok()?;
            OpenOptions::new().create(true).append(true).open(path).ok()
        };
        Mutex::new(open())
    })
}

/// Appends one line. Failing to log is never an error.
pub fn line(text: &str) {
    let Ok(mut guard) = file().lock() else {
        return;
    };
    if let Some(file) = guard.as_mut() {
        // Checked on every line, so a long session cannot fill the disk.
        if file.metadata().is_ok_and(|meta| meta.len() > MAX_BYTES) {
            let _ = file.set_len(0);
        }
        let now = chrono::Local::now().format("%Y-%m-%d %H:%M:%S");
        let _ = writeln!(file, "{now} {text}");
    }
}
