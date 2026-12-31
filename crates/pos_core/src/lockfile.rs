//! Exclusive lock on a data file. Every save goes to the place where the last one ended, so two
//! running copies of the app would silently erase each other's bills.
use crate::error::{PosError, PosResult};
use std::fs::{File, OpenOptions};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

/// Held for as long as the database is open. The OS releases it even if the process is killed.
pub struct DbLock {
    _file: File,
}

fn lock_path(db_path: &Path) -> PathBuf {
    PathBuf::from(format!("{}.lock", db_path.to_string_lossy()))
}

#[cfg(windows)]
fn try_lock(path: &Path) -> std::io::Result<Option<File>> {
    use std::os::windows::fs::OpenOptionsExt;
    const ERROR_SHARING_VIOLATION: i32 = 32;
    // share_mode(0): nobody else can open the file while this handle is open.
    match OpenOptions::new().write(true).create(true).truncate(false).share_mode(0).open(path) {
        Ok(f) => Ok(Some(f)),
        Err(e) if e.raw_os_error() == Some(ERROR_SHARING_VIOLATION) => Ok(None),
        Err(e) => Err(e),
    }
}

#[cfg(unix)]
fn try_lock(path: &Path) -> std::io::Result<Option<File>> {
    use std::os::unix::io::AsRawFd;
    extern "C" {
        fn flock(fd: i32, operation: i32) -> i32;
    }
    const LOCK_EX: i32 = 2;
    const LOCK_NB: i32 = 4;
    let f = OpenOptions::new().write(true).create(true).truncate(false).open(path)?;
    // SAFETY: `f` owns a valid descriptor for the duration of the call.
    if unsafe { flock(f.as_raw_fd(), LOCK_EX | LOCK_NB) } == 0 {
        return Ok(Some(f));
    }
    let e = std::io::Error::last_os_error();
    if e.kind() == std::io::ErrorKind::WouldBlock {
        Ok(None)
    } else {
        Err(e)
    }
}

impl DbLock {
    /// Waits up to `wait` for another copy to finish closing.
    pub fn acquire(db_path: &Path, wait: Duration) -> PosResult<Self> {
        let path = lock_path(db_path);
        let deadline = Instant::now() + wait;
        loop {
            if let Some(file) = try_lock(&path)? {
                return Ok(Self { _file: file });
            }
            if Instant::now() >= deadline {
                return Err(PosError::Conflict(
                    "Tilvo Smart Bills is already open with this data file".into(),
                ));
            }
            std::thread::sleep(Duration::from_millis(100));
        }
    }
}
