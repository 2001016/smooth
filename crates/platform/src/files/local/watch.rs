//! One outstanding notification per mounted search root, and one wake-up
//! event for the query queue. The worker sleeps when nothing is changing.
use std::cell::UnsafeCell;
use std::collections::HashSet;
use std::ffi::OsString;
use std::os::windows::ffi::OsStringExt;
use std::os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle};
use std::path::{Component, Path, PathBuf};
use windows::core::{Result, HSTRING};
use windows::Win32::Foundation::{HANDLE, WAIT_OBJECT_0};
use windows::Win32::Storage::FileSystem::*;
use windows::Win32::System::Threading::{CreateEventW, ResetEvent, SetEvent, WaitForMultipleObjects};
use windows::Win32::System::IO::{CancelIoEx, GetOverlappedResult, OVERLAPPED};

pub(super) struct Event(OwnedHandle);
impl Event {
    pub fn new(manual: bool) -> Result<Self> {
        unsafe { Ok(Self(OwnedHandle::from_raw_handle(CreateEventW(None, manual, false, None)?.0))) }
    }
    fn raw(&self) -> HANDLE {
        HANDLE(self.0.as_raw_handle())
    }
    pub fn signal(&self) {
        let _ = unsafe { SetEvent(self.raw()) };
    }
}

pub(super) struct Watch {
    pub root: PathBuf,
    dir: OwnedHandle,
    event: Event,
    // Neither allocation may move or be accessed until the read completes.
    io: Box<UnsafeCell<OVERLAPPED>>,
    buf: Vec<u32>,
    pending: bool,
}

impl Watch {
    pub fn open(root: &Path) -> Result<Self> {
        let dir = unsafe {
            let file = CreateFileW(
                &HSTRING::from(root.as_os_str()),
                FILE_LIST_DIRECTORY.0,
                FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE,
                None,
                OPEN_EXISTING,
                FILE_FLAG_BACKUP_SEMANTICS | FILE_FLAG_OVERLAPPED | FILE_FLAG_OPEN_REPARSE_POINT,
                None,
            )?;
            OwnedHandle::from_raw_handle(file.0)
        };
        let mut watch = Self { root: root.into(), dir, event: Event::new(true)?, io: Box::default(), buf: vec![0; 65536], pending: false };
        watch.arm()?;
        Ok(watch)
    }

    fn arm(&mut self) -> Result<()> {
        unsafe {
            ResetEvent(self.event.raw())?;
            *self.io.get() = OVERLAPPED { hEvent: self.event.raw(), ..Default::default() };
            ReadDirectoryChangesW(
                HANDLE(self.dir.as_raw_handle()),
                self.buf.as_mut_ptr().cast(),
                (self.buf.len() * 4) as u32,
                true,
                FILE_NOTIFY_CHANGE_FILE_NAME | FILE_NOTIFY_CHANGE_DIR_NAME | FILE_NOTIFY_CHANGE_ATTRIBUTES,
                None,
                Some(self.io.get()),
                None,
            )?;
        }
        self.pending = true;
        Ok(())
    }

    /// A zero-length/overflowed or malformed batch invalidates the drive.
    /// Only the parents need re-reading, including both ends of a rename.
    pub fn take(&mut self) -> Result<Option<HashSet<PathBuf>>> {
        let mut bytes = 0;
        let done = unsafe { GetOverlappedResult(HANDLE(self.dir.as_raw_handle()), self.io.get(), &mut bytes, true) };
        self.pending = false;
        let dirs = if done.is_ok() && bytes > 0 && bytes as usize <= self.buf.len() * 4 {
            let data = unsafe { std::slice::from_raw_parts(self.buf.as_ptr().cast::<u8>(), bytes as usize) };
            parents(&self.root, data)
        } else {
            None
        };
        self.arm()?;
        Ok(dirs)
    }
}

impl Drop for Watch {
    fn drop(&mut self) {
        if self.pending {
            unsafe {
                let dir = HANDLE(self.dir.as_raw_handle());
                let _ = CancelIoEx(dir, Some(self.io.get()));
                // Cancellation is asynchronous. Keep the buffer and event alive
                // through completion even if the notification won the race.
                let _ = GetOverlappedResult(dir, self.io.get(), &mut 0, true);
            }
        }
    }
}

/// Query wake-ups take precedence. There can be at most 26 drive letters.
pub(super) fn wait(event: &Event, drives: &[Watch], timeout: u32) -> Option<usize> {
    let handles: Vec<_> = std::iter::once(event.raw()).chain(drives.iter().map(|d| d.event.raw())).collect();
    let result = unsafe { WaitForMultipleObjects(&handles, false, timeout) };
    let i = result.0.checked_sub(WAIT_OBJECT_0.0 + 1)? as usize;
    (i < drives.len()).then_some(i)
}

fn parents(root: &Path, mut data: &[u8]) -> Option<HashSet<PathBuf>> {
    let mut dirs = HashSet::new();
    loop {
        let next = u32::from_le_bytes(data.get(..4)?.try_into().ok()?) as usize;
        let n = u32::from_le_bytes(data.get(8..12)?.try_into().ok()?) as usize;
        let end = 12usize.checked_add(n)?;
        if n == 0 || n % 2 != 0 || next != 0 && (next < end || next % 4 != 0) {
            return None;
        }
        let name: Vec<u16> = data.get(12..end)?.as_chunks::<2>().0.iter().copied().map(u16::from_le_bytes).collect();
        let relative = PathBuf::from(OsString::from_wide(&name));
        if !relative.components().all(|c| matches!(c, Component::Normal(_))) {
            return None;
        }
        dirs.insert(root.join(relative.parent()?));
        if next == 0 {
            return Some(dirs);
        }
        data = data.get(next..)?;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn both_parents_are_dirty_and_incomplete_events_invalidate() {
        fn record(path: &str, last: bool) -> Vec<u8> {
            let name: Vec<u8> = path.encode_utf16().flat_map(u16::to_le_bytes).collect();
            let mut out = vec![0; (12 + name.len()).next_multiple_of(4)];
            let len = if last { 0 } else { out.len() as u32 };
            out[..4].copy_from_slice(&len.to_le_bytes());
            out[8..12].copy_from_slice(&(name.len() as u32).to_le_bytes());
            out[12..12 + name.len()].copy_from_slice(&name);
            out
        }
        let root = Path::new("D:\\");
        let batch = [record(r"原目录\旧.txt", false), record(r"资料\新.txt", true)].concat();
        assert_eq!(parents(root, &batch), Some(HashSet::from([root.join("原目录"), root.join("资料")])));
        for bad in [&batch[..3], &batch[..batch.len() - 4], &record(r"..\x", true), &record(r"\\server\share\x", true)] {
            assert!(parents(root, bad).is_none());
        }
    }
}
