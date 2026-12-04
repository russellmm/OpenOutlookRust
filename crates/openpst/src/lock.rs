use std::fs::{self, OpenOptions};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use crate::{Error, Result};

/// Advisory cross-process `.lck` file guard placed beside a writable PST file
/// (`<path>.lck`). Matches OpenOutlook's `OpenOutlook.PstNative` safeguard so two
/// processes never open the same writable PST simultaneously.
#[derive(Debug)]
pub struct PstLock {
    lock_path: PathBuf,
}

impl PstLock {
    /// Returns the lockfile path corresponding to `pst_path` (`<pst_path>.lck`).
    pub fn lock_path_for(pst_path: &Path) -> PathBuf {
        let mut os = pst_path.as_os_str().to_os_string();
        os.push(".lck");
        PathBuf::from(os)
    }

    /// Acquires an exclusive `.lck` file next to `pst_path`.
    ///
    /// If an existing lock file belongs to a dead PID on Linux (stale crash lock),
    /// it is removed once and acquisition is retried.
    pub fn acquire(pst_path: &Path) -> Result<Self> {
        let lock_path = Self::lock_path_for(pst_path);

        for attempt in 0..2 {
            match OpenOptions::new()
                .write(true)
                .create_new(true)
                .open(&lock_path)
            {
                Ok(mut f) => {
                    let ts = SystemTime::now()
                        .duration_since(UNIX_EPOCH)
                        .unwrap_or_default()
                        .as_secs();
                    let _ = writeln!(f, "pid={}\ncreated_unix={}", std::process::id(), ts);
                    let _ = f.sync_all();
                    return Ok(Self { lock_path });
                }
                Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {
                    if attempt == 0 && is_stale_lock(&lock_path) {
                        let _ = fs::remove_file(&lock_path);
                        continue;
                    }
                    let holder = fs::read_to_string(&lock_path)
                        .unwrap_or_default()
                        .trim()
                        .replace('\n', ", ");
                    return Err(Error::Locked {
                        path: lock_path.display().to_string(),
                        detail: if holder.is_empty() {
                            "lock file already exists".to_string()
                        } else {
                            holder
                        },
                    });
                }
                Err(e) => {
                    return Err(Error::Io {
                        code: -1,
                        message: format!("failed creating lock file '{}': {e}", lock_path.display()),
                    });
                }
            }
        }

        Err(Error::Locked {
            path: lock_path.display().to_string(),
            detail: "lock contention after stale cleanup".to_string(),
        })
    }

    pub fn path(&self) -> &Path {
        &self.lock_path
    }
}

impl Drop for PstLock {
    fn drop(&mut self) {
        let _ = fs::remove_file(&self.lock_path);
    }
}

fn parse_lock_pid(contents: &str) -> Option<u32> {
    for line in contents.lines() {
        if let Some(rest) = line.strip_prefix("pid=") {
            if let Ok(pid) = rest.trim().parse::<u32>() {
                return Some(pid);
            }
        }
    }
    None
}

fn is_stale_lock(lock_path: &Path) -> bool {
    let Ok(contents) = fs::read_to_string(lock_path) else {
        return false;
    };
    let Some(pid) = parse_lock_pid(&contents) else {
        return false;
    };
    if pid == 0 || pid == std::process::id() {
        return false;
    }
    #[cfg(target_os = "linux")]
    {
        // On Linux, `/proc/<pid>` disappears as soon as the process terminates.
        !Path::new(&format!("/proc/{pid}")).exists()
    }
    #[cfg(not(target_os = "linux"))]
    {
        let _ = pid;
        false
    }
}
