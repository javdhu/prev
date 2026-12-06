use std::fs::File;
use std::io;
use std::os::fd::AsRawFd;
use std::path::Path;
use std::ptr;
use std::sync::atomic::{AtomicBool, Ordering};

pub const POLLIN: i16 = 0x0001;

#[repr(C)]
#[derive(Clone, Copy, Debug)]
pub struct PollFd {
    pub fd: i32,
    pub events: i16,
    pub revents: i16,
}

#[repr(C)]
#[derive(Clone, Copy, Debug, Default)]
pub struct WinSize {
    pub rows: u16,
    pub cols: u16,
    pub xpixel: u16,
    pub ypixel: u16,
}

#[cfg(target_os = "macos")]
mod os {
    pub const TIOCGWINSZ: u64 = 0x4008_7468;
    pub const TCSAFLUSH: i32 = 2;
    pub const VMIN: usize = 16;
    pub const VTIME: usize = 17;
    pub const SIGWINCH: i32 = 28;
    pub const PROT_READ: i32 = 1;
    pub const MAP_PRIVATE: i32 = 2;

    pub const IGNBRK: u64 = 0x0001;
    pub const BRKINT: u64 = 0x0002;
    pub const PARMRK: u64 = 0x0008;
    pub const ISTRIP: u64 = 0x0020;
    pub const INLCR: u64 = 0x0040;
    pub const IGNCR: u64 = 0x0080;
    pub const ICRNL: u64 = 0x0100;
    pub const IXON: u64 = 0x0200;
    pub const OPOST: u64 = 0x0001;
    pub const ECHO: u64 = 0x0008;
    pub const ECHONL: u64 = 0x0010;
    pub const ICANON: u64 = 0x0100;
    pub const ISIG: u64 = 0x0080;
    pub const IEXTEN: u64 = 0x0400;
    pub const CSIZE: u64 = 0x0300;
    pub const PARENB: u64 = 0x1000;
    pub const CS8: u64 = 0x0300;

    #[repr(C)]
    #[derive(Clone, Copy)]
    pub struct Termios {
        pub c_iflag: u64,
        pub c_oflag: u64,
        pub c_cflag: u64,
        pub c_lflag: u64,
        pub c_cc: [u8; 20],
        pub _pad: [u8; 4],
        pub c_ispeed: u64,
        pub c_ospeed: u64,
    }
}

#[cfg(target_os = "linux")]
mod os {
    pub const TIOCGWINSZ: u64 = 0x5413;
    pub const TCSAFLUSH: i32 = 2;
    pub const VMIN: usize = 6;
    pub const VTIME: usize = 5;
    pub const SIGWINCH: i32 = 28;
    pub const PROT_READ: i32 = 1;
    pub const MAP_PRIVATE: i32 = 2;

    pub const IGNBRK: u32 = 0o000_001;
    pub const BRKINT: u32 = 0o000_002;
    pub const PARMRK: u32 = 0o000_010;
    pub const ISTRIP: u32 = 0o000_040;
    pub const INLCR: u32 = 0o000_100;
    pub const IGNCR: u32 = 0o000_200;
    pub const ICRNL: u32 = 0o000_400;
    pub const IXON: u32 = 0o002_000;
    pub const OPOST: u32 = 0o000_001;
    pub const ECHO: u32 = 0o000_010;
    pub const ECHONL: u32 = 0o000_100;
    pub const ICANON: u32 = 0o000_002;
    pub const ISIG: u32 = 0o000_001;
    pub const IEXTEN: u32 = 0o100_000;
    pub const CSIZE: u32 = 0o000_060;
    pub const PARENB: u32 = 0o000_400;
    pub const CS8: u32 = 0o000_060;

    #[repr(C)]
    #[derive(Clone, Copy)]
    pub struct Termios {
        pub c_iflag: u32,
        pub c_oflag: u32,
        pub c_cflag: u32,
        pub c_lflag: u32,
        pub c_line: u8,
        pub c_cc: [u8; 32],
        pub c_ispeed: u32,
        pub c_ospeed: u32,
    }
}

unsafe extern "C" {
    fn tcgetattr(fd: i32, termios: *mut os::Termios) -> i32;
    fn tcsetattr(fd: i32, optional_actions: i32, termios: *const os::Termios) -> i32;
    fn ioctl(fd: i32, request: u64, ...) -> i32;
    fn poll(fds: *mut PollFd, nfds: u64, timeout: i32) -> i32;
    fn read(fd: i32, buf: *mut std::ffi::c_void, count: usize) -> isize;
    fn isatty(fd: i32) -> i32;
    fn getuid() -> u32;
    fn chmod(path: *const u8, mode: u32) -> i32;
    fn mmap(
        addr: *mut u8,
        len: usize,
        prot: i32,
        flags: i32,
        fd: i32,
        offset: i64,
    ) -> *mut u8;
    fn munmap(addr: *mut u8, len: usize) -> i32;
    fn signal(sig: i32, handler: extern "C" fn(i32)) -> usize;
}

static WINCH_FLAG: AtomicBool = AtomicBool::new(false);

extern "C" fn handle_sigwinch(_sig: i32) {
    WINCH_FLAG.store(true, Ordering::SeqCst);
}

pub fn install_sigwinch() {
    unsafe {
        signal(os::SIGWINCH, handle_sigwinch);
    }
}

pub fn take_sigwinch() -> bool {
    WINCH_FLAG.swap(false, Ordering::SeqCst)
}

pub fn is_tty(fd: i32) -> bool {
    unsafe { isatty(fd) != 0 }
}

pub fn current_uid() -> u32 {
    unsafe { getuid() }
}

pub fn set_mode(path: &Path, mode: u32) -> io::Result<()> {
    let mut bytes = path.as_os_str().as_encoded_bytes().to_vec();
    bytes.push(0);
    let rc = unsafe { chmod(bytes.as_ptr(), mode) };
    if rc == 0 {
        Ok(())
    } else {
        Err(io::Error::last_os_error())
    }
}

pub fn winsize(fd: i32) -> io::Result<WinSize> {
    let mut ws = WinSize::default();
    let rc = unsafe { ioctl(fd, os::TIOCGWINSZ, &mut ws as *mut WinSize) };
    if rc == 0 {
        Ok(ws)
    } else {
        Err(io::Error::last_os_error())
    }
}

pub fn poll_fd(fd: i32, timeout_ms: i32) -> io::Result<bool> {
    let mut pfd = PollFd {
        fd,
        events: POLLIN,
        revents: 0,
    };
    let rc = unsafe { poll(&mut pfd, 1, timeout_ms) };
    if rc < 0 {
        let err = io::Error::last_os_error();
        if err.kind() == io::ErrorKind::Interrupted {
            return Ok(false);
        }
        return Err(err);
    }
    Ok(rc > 0 && (pfd.revents & POLLIN) != 0)
}

pub fn read_fd(fd: i32, buf: &mut [u8]) -> io::Result<usize> {
    let n = unsafe { read(fd, buf.as_mut_ptr().cast(), buf.len()) };
    if n < 0 {
        let err = io::Error::last_os_error();
        if err.kind() == io::ErrorKind::Interrupted {
            return Ok(0);
        }
        return Err(err);
    }
    Ok(n as usize)
}

pub struct RawModeGuard {
    fd: i32,
    orig: os::Termios,
}

impl RawModeGuard {
    pub fn enter(fd: i32) -> io::Result<Self> {
        let mut orig: os::Termios = unsafe { std::mem::zeroed() };
        if unsafe { tcgetattr(fd, &mut orig) } != 0 {
            return Err(io::Error::last_os_error());
        }
        let mut raw = orig;
        raw.c_iflag &= !(os::IGNBRK
            | os::BRKINT
            | os::PARMRK
            | os::ISTRIP
            | os::INLCR
            | os::IGNCR
            | os::ICRNL
            | os::IXON);
        raw.c_oflag &= !os::OPOST;
        raw.c_lflag &= !(os::ECHO | os::ECHONL | os::ICANON | os::ISIG | os::IEXTEN);
        raw.c_cflag &= !(os::CSIZE | os::PARENB);
        raw.c_cflag |= os::CS8;
        raw.c_cc[os::VMIN] = 1;
        raw.c_cc[os::VTIME] = 0;

        if unsafe { tcsetattr(fd, os::TCSAFLUSH, &raw) } != 0 {
            return Err(io::Error::last_os_error());
        }
        Ok(Self { fd, orig })
    }
}

impl Drop for RawModeGuard {
    fn drop(&mut self) {
        unsafe {
            let _ = tcsetattr(self.fd, os::TCSAFLUSH, &self.orig);
        }
    }
}

/// Safe read-only mmap wrapper for instant multi-GB log/CSV viewing.
pub struct ReadOnlyMmap {
    ptr: *mut u8,
    len: usize,
    _file: File,
}

unsafe impl Send for ReadOnlyMmap {}
unsafe impl Sync for ReadOnlyMmap {}

impl ReadOnlyMmap {
    pub fn open(path: &Path) -> io::Result<Self> {
        let file = File::open(path)?;
        let len = file.metadata()?.len() as usize;
        if len == 0 {
            return Ok(Self {
                ptr: ptr::NonNull::dangling().as_ptr(),
                len: 0,
                _file: file,
            });
        }
        let mapped = unsafe {
            mmap(
                ptr::null_mut(),
                len,
                os::PROT_READ,
                os::MAP_PRIVATE,
                file.as_raw_fd(),
                0,
            )
        };
        if mapped == usize::MAX as *mut u8 {
            return Err(io::Error::last_os_error());
        }
        Ok(Self {
            ptr: mapped,
            len,
            _file: file,
        })
    }

    pub fn as_bytes(&self) -> &[u8] {
        if self.len == 0 {
            &[]
        } else {
            unsafe { std::slice::from_raw_parts(self.ptr, self.len) }
        }
    }
}

impl Drop for ReadOnlyMmap {
    fn drop(&mut self) {
        if self.len > 0 {
            unsafe {
                let _ = munmap(self.ptr, self.len);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;

    #[test]
    fn mmap_reads_file_cleanly() {
        let path = std::env::temp_dir().join(format!("prev-mmap-test-{}.txt", std::process::id()));
        let mut f = File::create(&path).unwrap();
        f.write_all(b"hello mmap world\nline 2\n").unwrap();
        drop(f);

        let mm = ReadOnlyMmap::open(&path).unwrap();
        assert_eq!(mm.as_bytes(), b"hello mmap world\nline 2\n");
        let _ = std::fs::remove_file(&path);
    }
}
