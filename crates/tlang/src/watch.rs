//! Noticing script edits, for hot reload: inotify on Linux, a change
//! notification on Windows, both on the script directory.

use std::io;
use std::path::Path;
use std::time::{Duration, Instant};

/// Editors save in bursts (a temporary file, a rename, a chmod). Wait this
/// long after the last event so one save is one reload.
const SETTLE: Duration = Duration::from_millis(100);

/// Watches a directory for changes to `.tl` files.
pub struct Watcher {
    events: os::Events,
    /// When the latest unreported change happened.
    pending: Option<Instant>,
}

impl Watcher {
    pub fn new(dir: impl AsRef<Path>) -> io::Result<Watcher> {
        Ok(Watcher {
            events: os::Events::new(dir.as_ref())?,
            pending: None,
        })
    }

    /// Whether `.tl` files changed and have since settled. Never blocks:
    /// call it once per frame.
    pub fn changed(&mut self) -> bool {
        if self.events.drain() {
            self.pending = Some(Instant::now());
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

fn is_script(name: &[u8]) -> bool {
    name.ends_with(b".tl")
}

#[cfg(target_os = "linux")]
mod os {
    use std::io;
    use std::os::fd::{AsRawFd, FromRawFd, OwnedFd};
    use std::os::unix::ffi::OsStrExt;
    use std::path::Path;

    pub struct Events {
        fd: OwnedFd,
    }

    impl Events {
        pub fn new(dir: &Path) -> io::Result<Events> {
            let fd = unsafe { libc::inotify_init1(libc::IN_NONBLOCK | libc::IN_CLOEXEC) };
            if fd < 0 {
                return Err(io::Error::last_os_error());
            }
            let fd = unsafe { OwnedFd::from_raw_fd(fd) };
            let path = std::ffi::CString::new(dir.as_os_str().as_bytes()).map_err(|_| {
                io::Error::new(io::ErrorKind::InvalidInput, "path contains a NUL byte")
            })?;
            // Close-after-write and moved-in cover both editors that write in
            // place and editors that write a temporary file and rename it.
            let mask =
                libc::IN_CLOSE_WRITE | libc::IN_MOVED_TO | libc::IN_DELETE | libc::IN_MOVED_FROM;
            if unsafe { libc::inotify_add_watch(fd.as_raw_fd(), path.as_ptr(), mask) } < 0 {
                return Err(io::Error::last_os_error());
            }
            Ok(Events { fd })
        }

        /// Reads every queued event; whether any named a script.
        pub fn drain(&mut self) -> bool {
            let mut seen = false;
            let mut buf = [0u8; 4096];
            loop {
                let n =
                    unsafe { libc::read(self.fd.as_raw_fd(), buf.as_mut_ptr().cast(), buf.len()) };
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
                    seen |= super::is_script(name);
                    at = name_start + event.len as usize;
                }
            }
            seen
        }
    }
}

#[cfg(windows)]
mod os {
    use std::collections::BTreeMap;
    use std::io;
    use std::os::windows::ffi::OsStrExt;
    use std::path::{Path, PathBuf};
    use std::time::SystemTime;

    use windows_sys::Win32::Foundation::{HANDLE, INVALID_HANDLE_VALUE, WAIT_OBJECT_0};
    use windows_sys::Win32::Storage::FileSystem::{
        FILE_NOTIFY_CHANGE_FILE_NAME, FILE_NOTIFY_CHANGE_LAST_WRITE, FILE_NOTIFY_CHANGE_SIZE,
        FindCloseChangeNotification, FindFirstChangeNotificationW, FindNextChangeNotification,
    };
    use windows_sys::Win32::System::Threading::WaitForSingleObject;

    /// Each script's size and last write, to tell a script's change from
    /// any other file's: the notification doesn't say which file changed.
    type Snapshot = BTreeMap<PathBuf, (u64, Option<SystemTime>)>;

    pub struct Events {
        handle: HANDLE,
        dir: PathBuf,
        scripts: Snapshot,
    }

    impl Events {
        pub fn new(dir: &Path) -> io::Result<Events> {
            let wide: Vec<u16> = dir.as_os_str().encode_wide().chain([0]).collect();
            let filter = FILE_NOTIFY_CHANGE_FILE_NAME
                | FILE_NOTIFY_CHANGE_LAST_WRITE
                | FILE_NOTIFY_CHANGE_SIZE;
            let handle = unsafe { FindFirstChangeNotificationW(wide.as_ptr(), 0, filter) };
            if handle == INVALID_HANDLE_VALUE {
                return Err(io::Error::last_os_error());
            }
            Ok(Events {
                handle,
                dir: dir.to_path_buf(),
                scripts: snapshot(dir),
            })
        }

        /// Takes a pending notification, if any; whether a script changed.
        pub fn drain(&mut self) -> bool {
            if unsafe { WaitForSingleObject(self.handle, 0) } != WAIT_OBJECT_0 {
                return false;
            }
            // Re-arm before looking, so a save during the look isn't missed.
            unsafe { FindNextChangeNotification(self.handle) };
            let now = snapshot(&self.dir);
            let changed = now != self.scripts;
            self.scripts = now;
            changed
        }
    }

    impl Drop for Events {
        fn drop(&mut self) {
            unsafe { FindCloseChangeNotification(self.handle) };
        }
    }

    fn snapshot(dir: &Path) -> Snapshot {
        let Ok(entries) = std::fs::read_dir(dir) else {
            return Snapshot::new();
        };
        entries
            .flatten()
            .filter(|e| super::is_script(e.file_name().as_encoded_bytes()))
            .filter_map(|e| {
                let meta = e.metadata().ok()?;
                Some((e.path(), (meta.len(), meta.modified().ok())))
            })
            .collect()
    }
}
