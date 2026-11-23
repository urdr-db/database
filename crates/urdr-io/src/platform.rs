//! Per-platform system calls: opening with or without the page cache,
//! positioned reads and writes, and directory flushes. Everything here is
//! blocking and runs on the thread pool.

use std::fs;
use std::io;
use std::path::Path;

use crate::{DirectIo, OpenOptions};

/// Opens `path`, returning the file and whether it bypasses the page cache.
pub(crate) fn open(path: &Path, options: OpenOptions) -> io::Result<(fs::File, bool)> {
    match options.direct {
        DirectIo::Off => Ok((base_options(options).open(path)?, false)),
        DirectIo::Require => open_direct(path, options).map(|f| (f, true)),
        DirectIo::Prefer => match open_direct(path, options) {
            Ok(f) => Ok((f, true)),
            Err(e) if direct_unsupported(&e) => Ok((base_options(options).open(path)?, false)),
            Err(e) => Err(e),
        },
    }
}

fn base_options(options: OpenOptions) -> fs::OpenOptions {
    let mut o = fs::OpenOptions::new();
    o.read(true).write(true).create(options.create);
    o
}

/// Errors that mean "this file system cannot do direct I/O".
fn direct_unsupported(e: &io::Error) -> bool {
    e.kind() == io::ErrorKind::InvalidInput || e.kind() == io::ErrorKind::Unsupported
}

#[cfg(any(target_os = "linux", target_os = "android"))]
fn open_direct(path: &Path, options: OpenOptions) -> io::Result<fs::File> {
    use std::os::unix::fs::OpenOptionsExt;
    let mut o = base_options(options);
    o.custom_flags(libc::O_DIRECT);
    o.open(path)
}

#[cfg(target_vendor = "apple")]
fn open_direct(path: &Path, options: OpenOptions) -> io::Result<fs::File> {
    use std::os::fd::AsRawFd;
    let file = base_options(options).open(path)?;
    // SAFETY: `fcntl` with `F_NOCACHE` takes an int argument and only
    // changes caching policy on a descriptor we own and keep open for the
    // whole call.
    let rc = unsafe { libc::fcntl(file.as_raw_fd(), libc::F_NOCACHE, 1) };
    if rc == -1 {
        return Err(io::Error::last_os_error());
    }
    Ok(file)
}

#[cfg(windows)]
fn open_direct(path: &Path, options: OpenOptions) -> io::Result<fs::File> {
    use std::os::windows::fs::OpenOptionsExt;
    // Documented value from winbase.h. No FILE_FLAG_WRITE_THROUGH: like
    // O_DIRECT on Linux, a write bypasses the cache but is durable only
    // after `sync_data` (`FlushFileBuffers`). Write-through would wait for
    // the disk on every page write.
    const FILE_FLAG_NO_BUFFERING: u32 = 0x2000_0000;
    let mut o = base_options(options);
    o.custom_flags(FILE_FLAG_NO_BUFFERING);
    o.open(path)
}

#[cfg(not(any(
    target_os = "linux",
    target_os = "android",
    target_vendor = "apple",
    windows
)))]
fn open_direct(_path: &Path, _options: OpenOptions) -> io::Result<fs::File> {
    Err(io::Error::new(
        io::ErrorKind::Unsupported,
        "direct I/O is not supported on this platform",
    ))
}

/// Reads exactly `buf.len()` bytes at `offset`.
#[cfg(unix)]
pub(crate) fn read_exact_at(file: &fs::File, buf: &mut [u8], offset: u64) -> io::Result<()> {
    use std::os::unix::fs::FileExt;
    file.read_exact_at(buf, offset)
}

/// Writes all of `buf` at `offset`.
#[cfg(unix)]
pub(crate) fn write_all_at(file: &fs::File, buf: &[u8], offset: u64) -> io::Result<()> {
    use std::os::unix::fs::FileExt;
    file.write_all_at(buf, offset)
}

#[cfg(windows)]
pub(crate) fn read_exact_at(
    file: &fs::File,
    mut buf: &mut [u8],
    mut offset: u64,
) -> io::Result<()> {
    use std::os::windows::fs::FileExt;
    while !buf.is_empty() {
        match file.seek_read(buf, offset) {
            Ok(0) => {
                return Err(io::Error::new(
                    io::ErrorKind::UnexpectedEof,
                    "read past the end of the file",
                ));
            }
            Ok(n) => {
                buf = &mut buf[n..];
                offset += n as u64;
            }
            Err(e) if e.kind() == io::ErrorKind::Interrupted => {}
            // ERROR_HANDLE_EOF (38) is how Windows reports reading at the end.
            Err(e) if e.raw_os_error() == Some(38) => {
                return Err(io::Error::new(
                    io::ErrorKind::UnexpectedEof,
                    "read past the end of the file",
                ));
            }
            Err(e) => return Err(e),
        }
    }
    Ok(())
}

#[cfg(windows)]
pub(crate) fn write_all_at(file: &fs::File, mut buf: &[u8], mut offset: u64) -> io::Result<()> {
    use std::os::windows::fs::FileExt;
    while !buf.is_empty() {
        match file.seek_write(buf, offset) {
            Ok(0) => return Err(io::Error::new(io::ErrorKind::WriteZero, "wrote zero bytes")),
            Ok(n) => {
                buf = &buf[n..];
                offset += n as u64;
            }
            Err(e) if e.kind() == io::ErrorKind::Interrupted => {}
            Err(e) => return Err(e),
        }
    }
    Ok(())
}

/// Makes completed writes durable. On Apple platforms the standard library
/// already uses `F_FULLFSYNC`; on Linux this is `fdatasync`; on Windows,
/// `FlushFileBuffers`.
pub(crate) fn sync_data(file: &fs::File) -> io::Result<()> {
    file.sync_data()
}

/// Makes changes to a directory's entries durable.
#[cfg(unix)]
pub(crate) fn sync_dir(dir: &Path) -> io::Result<()> {
    fs::File::open(dir)?.sync_all()
}

/// Windows has no directory flush; NTFS journals metadata changes.
#[cfg(windows)]
pub(crate) fn sync_dir(dir: &Path) -> io::Result<()> {
    // Still report a missing directory as an error, like the Unix version.
    fs::metadata(dir).map(|_| ())
}

// PROTOTYPE ONLY (wasm feasibility spike, not for merge): targets with no
// positioned file I/O report Unsupported so the crate compiles.
#[cfg(not(any(unix, windows)))]
pub(crate) fn read_exact_at(_f: &fs::File, _b: &mut [u8], _o: u64) -> io::Result<()> {
    Err(io::Error::new(io::ErrorKind::Unsupported, "no file I/O on this target"))
}
#[cfg(not(any(unix, windows)))]
pub(crate) fn write_all_at(_f: &fs::File, _b: &[u8], _o: u64) -> io::Result<()> {
    Err(io::Error::new(io::ErrorKind::Unsupported, "no file I/O on this target"))
}
#[cfg(not(any(unix, windows)))]
pub(crate) fn sync_dir(_d: &Path) -> io::Result<()> {
    Err(io::Error::new(io::ErrorKind::Unsupported, "no file I/O on this target"))
}
