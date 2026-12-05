//! File access and random numbers (port of op_platform.c).

use std::fs::{File, OpenOptions};
use std::path::Path;
use std::sync::Mutex;

use crate::error::{err, Result};

/// An open PST file with positional reads and writes. The size is tracked like the C engine does (grown by writes past the end).
pub(crate) struct PFile {
    f: File,
    size: u64,
}

#[cfg(windows)]
fn pread_some(f: &File, buf: &mut [u8], off: u64) -> std::io::Result<usize> {
    use std::os::windows::fs::FileExt;
    f.seek_read(buf, off)
}
#[cfg(unix)]
fn pread_some(f: &File, buf: &mut [u8], off: u64) -> std::io::Result<usize> {
    use std::os::unix::fs::FileExt;
    f.read_at(buf, off)
}
#[cfg(windows)]
fn pwrite_some(f: &File, buf: &[u8], off: u64) -> std::io::Result<usize> {
    use std::os::windows::fs::FileExt;
    f.seek_write(buf, off)
}
#[cfg(unix)]
fn pwrite_some(f: &File, buf: &[u8], off: u64) -> std::io::Result<usize> {
    use std::os::unix::fs::FileExt;
    f.write_at(buf, off)
}

impl PFile {
    pub fn open(path: &str, writable: bool) -> Result<PFile> {
        let f = OpenOptions::new()
            .read(true)
            .write(writable)
            .open(path)
            .map_err(|e| err!(Io, "cannot open '{path}': {e}"))?;
        let size = f.metadata().map_err(|e| err!(Io, "cannot get the size of '{path}': {e}"))?.len();
        Ok(PFile { f, size })
    }
    pub fn size(&self) -> u64 {
        self.size
    }
    /// Re-reads the size from the file system (after another handle changed the file).
    pub fn refresh_size(&mut self) -> Result<()> {
        self.size = self.f.metadata().map_err(|e| err!(Io, "cannot get the file size: {e}"))?.len();
        Ok(())
    }
    pub fn pread(&self, buf: &mut [u8], mut off: u64) -> Result<()> {
        let mut done = 0;
        while done < buf.len() {
            match pread_some(&self.f, &mut buf[done..], off) {
                Ok(0) => return Err(err!(Io, "read error at offset {off}")),
                Ok(n) => {
                    done += n;
                    off += n as u64;
                }
                Err(e) if e.kind() == std::io::ErrorKind::Interrupted => {}
                Err(_) => return Err(err!(Io, "read error at offset {off}")),
            }
        }
        Ok(())
    }
    pub fn pwrite(&mut self, buf: &[u8], mut off: u64) -> Result<()> {
        let end = off + buf.len() as u64;
        let mut done = 0;
        while done < buf.len() {
            match pwrite_some(&self.f, &buf[done..], off) {
                Ok(0) => return Err(err!(Io, "write error at offset {off}")),
                Ok(n) => {
                    done += n;
                    off += n as u64;
                }
                Err(e) if e.kind() == std::io::ErrorKind::Interrupted => {}
                Err(e) => return Err(err!(Io, "write error at offset {off}: {e}")),
            }
        }
        if end > self.size {
            self.size = end;
        }
        Ok(())
    }
    pub fn sync(&self) -> Result<()> {
        self.f.sync_all().map_err(|e| err!(Io, "cannot flush the file: {e}"))
    }
    pub fn truncate(&mut self, size: u64) -> Result<()> {
        self.f.set_len(size).map_err(|e| err!(Io, "cannot resize the file: {e}"))?;
        self.size = size;
        Ok(())
    }
}

pub(crate) fn file_exists(path: &str) -> bool {
    Path::new(path).exists()
}

pub(crate) fn file_remove(path: &str) -> Result<()> {
    std::fs::remove_file(path).map_err(|e| err!(Io, "cannot delete '{path}': {e}"))
}

/// Creates or replaces `path` with `data`, flushed to stable storage.
pub(crate) fn file_write_all(path: &str, data: &[u8]) -> Result<()> {
    use std::io::Write;
    let mut f = File::create(path).map_err(|e| err!(Io, "cannot create '{path}': {e}"))?;
    f.write_all(data).map_err(|e| err!(Io, "cannot write '{path}': {e}"))?;
    f.sync_all().map_err(|e| err!(Io, "cannot flush '{path}': {e}"))
}

pub(crate) fn file_read_all(path: &str) -> Result<Vec<u8>> {
    let f = PFile::open(path, false)?;
    let mut buf = vec![0u8; f.size() as usize];
    if !buf.is_empty() {
        f.pread(&mut buf, 0)?;
    }
    Ok(buf)
}

pub(crate) fn path_same(a: &str, b: &str) -> bool {
    match (std::fs::canonicalize(a), std::fs::canonicalize(b)) {
        (Ok(x), Ok(y)) => {
            if cfg!(windows) {
                x.to_string_lossy().to_lowercase() == y.to_string_lossy().to_lowercase()
            } else {
                x == y
            }
        }
        _ => a == b,
    }
}

static TEST_RANDOM: Mutex<u32> = Mutex::new(0x1234_5678);

/// OS random bytes. `OPST_TEST_RANDOM=1` gives the C engine's fixed stream (xorshift32, seed 0x12345678, top byte of each step, one
/// stream per process) so the two engines can be compared byte for byte.
pub(crate) fn random(buf: &mut [u8]) -> Result<()> {
    if std::env::var("OPST_TEST_RANDOM").is_ok_and(|v| v.starts_with('1')) {
        let mut st = TEST_RANDOM.lock().unwrap_or_else(|p| p.into_inner());
        for b in buf.iter_mut() {
            *st ^= *st << 13;
            *st ^= *st >> 17;
            *st ^= *st << 5;
            *b = (*st >> 24) as u8;
        }
        return Ok(());
    }
    getrandom::getrandom(buf).map_err(|_| err!(Io, "no random numbers available"))
}

/// Restarts the test random stream (for tests that run several operations in one process).
pub fn reset_test_random() {
    *TEST_RANDOM.lock().unwrap_or_else(|p| p.into_inner()) = 0x1234_5678;
}

/// ANSI code page to UTF-8 through encoding_rs (the C engine uses MultiByteToWideChar / iconv). None when the code page is unknown.
pub(crate) fn os_ansi_to_utf8(s: &[u8], cp: u32) -> Option<String> {
    if s.is_empty() {
        return Some(String::new());
    }
    let cp16 = u16::try_from(cp).ok()?;
    let enc = codepage::to_encoding(cp16)?;
    let (text, _) = enc.decode_without_bom_handling(s);
    Some(text.into_owned())
}
