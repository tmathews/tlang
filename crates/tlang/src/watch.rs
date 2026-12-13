//! Noticing script edits, for hot reload: inotify on the script directory.

use std::io;
use std::os::fd::{AsRawFd, FromRawFd, OwnedFd};
use std::os::unix::ffi::OsStrExt;
use std::path::Path;
use std::time::{Duration, Instant};

/// Editors save in bursts (a temporary file, a rename, a chmod). Wait this
/// long after the last event so one save is one reload.
const SETTLE: Duration = Duration::from_millis(100);

/// Watches a directory for changes to `.tl` files.
pub struct Watcher {
    fd: OwnedFd,
    /// When the latest unreported change happened.
    pending: Option<Instant>,
}

impl Watcher {
    pub fn new(dir: impl AsRef<Path>) -> io::Result<Watcher> {
        let fd = unsafe { libc::inotify_init1(libc::IN_NONBLOCK | libc::IN_CLOEXEC) };
        if fd < 0 {
            return Err(io::Error::last_os_error());
        }
        let fd = unsafe { OwnedFd::from_raw_fd(fd) };
        let path = std::ffi::CString::new(dir.as_ref().as_os_str().as_bytes())
            .map_err(|_| io::Error::new(io::ErrorKind::InvalidInput, "path contains a NUL byte"))?;
        // Close-after-write and moved-in cover both editors that write in
        // place and editors that write a temporary file and rename it.
        let mask = libc::IN_CLOSE_WRITE | libc::IN_MOVED_TO | libc::IN_DELETE | libc::IN_MOVED_FROM;
        if unsafe { libc::inotify_add_watch(fd.as_raw_fd(), path.as_ptr(), mask) } < 0 {
            return Err(io::Error::last_os_error());
        }
        Ok(Watcher { fd, pending: None })
    }

    /// Whether `.tl` files changed and have since settled. Never blocks:
    /// call it once per frame.
    pub fn changed(&mut self) -> bool {
        let mut buf = [0u8; 4096];
        loop {
            let n = unsafe { libc::read(self.fd.as_raw_fd(), buf.as_mut_ptr().cast(), buf.len()) };
            if n <= 0 {
                break;
            }
            let mut at = 0;
            while at + size_of::<libc::inotify_event>() <= n as usize {
                // The event header, then `len` bytes of NUL-padded name.
                let event: libc::inotify_event =
                    unsafe { std::ptr::read_unaligned(buf[at..].as_ptr().cast()) };
                let name_start = at + size_of::<libc::inotify_event>();
                let name = &buf[name_start..name_start + event.len as usize];
                let name = name.split(|&b| b == 0).next().unwrap_or_default();
                if name.ends_with(b".tl") {
                    self.pending = Some(Instant::now());
                }
                at = name_start + event.len as usize;
            }
        }
        match self.pending {
            Some(at) if at.elapsed() >= SETTLE => {
                self.pending = None;
                true
            }
            _ => false,
        }
    }
}
