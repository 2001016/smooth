//! Check what changed while Smooth was closed. Only the unprivileged NTFS
//! change feed is used. It supplies IDs, not names. We resolve those IDs
//! against directories the current user has already been able to list.
use std::collections::HashSet;
use std::fs::{File, OpenOptions};
use std::os::windows::fs::OpenOptionsExt;
use std::os::windows::io::AsRawHandle;
use std::path::Path;
use std::time::{Duration, Instant};
use windows::Win32::Foundation::HANDLE;
use windows::Win32::Storage::FileSystem::*;
use windows::Win32::System::Ioctl::*;
use windows::Win32::System::IO::DeviceIoControl;

#[derive(Clone, Copy, Default, PartialEq, Eq)]
pub(super) struct Cursor {
    pub journal: u64,
    pub next: i64,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) struct Identity {
    pub serial: u32,
    pub id: u64,
}

fn directory(path: &Path) -> Option<File> {
    OpenOptions::new().access_mode(FILE_LIST_DIRECTORY.0).custom_flags((FILE_FLAG_BACKUP_SEMANTICS | FILE_FLAG_OPEN_REPARSE_POINT).0).open(path).ok()
}

fn identity(dir: &File) -> Option<Identity> {
    let mut info = BY_HANDLE_FILE_INFORMATION::default();
    unsafe { GetFileInformationByHandle(HANDLE(dir.as_raw_handle()), &mut info) }.ok()?;
    let id = (info.nFileIndexHigh as u64) << 32 | info.nFileIndexLow as u64;
    (id != 0 && info.dwFileAttributes & FILE_ATTRIBUTE_REPARSE_POINT.0 == 0).then_some(Identity { serial: info.dwVolumeSerialNumber, id })
}

pub(super) fn directory_id(path: &Path) -> Option<u64> {
    Some(identity(&directory(path)?)?.id)
}

pub(super) struct Volume {
    pub identity: Identity,
    pub cursor: Cursor,
    first: i64,
    dir: File,
}

impl Volume {
    pub fn open(root: &Path) -> Option<Self> {
        let dir = directory(root)?;
        let identity = identity(&dir)?;
        let mut data = USN_JOURNAL_DATA_V2::default();
        let mut size = 0;
        let queried =
            unsafe { DeviceIoControl(HANDLE(dir.as_raw_handle()), FSCTL_QUERY_USN_JOURNAL, None, 0, Some(std::ptr::from_mut(&mut data).cast()), size_of_val(&data) as u32, Some(&mut size), None) };
        let cursor = if queried.is_ok() && size >= 56 { Cursor { journal: data.UsnJournalID, next: data.NextUsn } } else { Cursor::default() };
        Some(Self { identity, cursor, first: data.FirstUsn.max(data.LowestValidUsn), dir })
    }

    /// Never create or modify a journal, request elevation or guess across a
    /// gap. If a journal wrapped, was reset, or is unavailable, the caller
    /// keeps valid cached matches usable during a background reconciliation.
    pub fn changes(&self, since: Cursor) -> Option<HashSet<u64>> {
        if since.journal == 0 || since.journal != self.cursor.journal || since.next < self.first || since.next > self.cursor.next {
            return None;
        }
        let mut changed = HashSet::new();
        if since.next == self.cursor.next {
            return Some(changed);
        }
        let start = Instant::now();
        let mut input = READ_USN_JOURNAL_DATA_V1 {
            StartUsn: since.next,
            ReasonMask: USN_REASON_FILE_CREATE
                | USN_REASON_FILE_DELETE
                | USN_REASON_RENAME_NEW_NAME
                | USN_REASON_RENAME_OLD_NAME
                | USN_REASON_BASIC_INFO_CHANGE
                | USN_REASON_HARD_LINK_CHANGE
                | USN_REASON_REPARSE_POINT_CHANGE
                | USN_REASON_SECURITY_CHANGE,
            UsnJournalID: since.journal,
            MinMajorVersion: 2,
            MaxMajorVersion: 2,
            ..Default::default()
        };
        let mut data = vec![0u8; 128 * 1024];
        for _ in 0..256 {
            let mut n = 0;
            unsafe {
                DeviceIoControl(
                    HANDLE(self.dir.as_raw_handle()),
                    FSCTL_READ_UNPRIVILEGED_USN_JOURNAL,
                    Some(std::ptr::from_ref(&input).cast()),
                    size_of_val(&input) as u32,
                    Some(data.as_mut_ptr().cast()),
                    data.len() as u32,
                    Some(&mut n),
                    None,
                )
            }
            .ok()?;
            let next = records(data.get(..n as usize)?, &mut changed)?;
            if next >= self.cursor.next {
                return Some(changed);
            }
            if next <= input.StartUsn || start.elapsed() > Duration::from_millis(160) {
                break;
            }
            input.StartUsn = next;
        }
        None
    }
}

fn records(data: &[u8], changed: &mut HashSet<u64>) -> Option<i64> {
    let (next, mut rows) = data.split_first_chunk::<8>()?;
    while !rows.is_empty() {
        let len = u32::from_le_bytes(*rows.first_chunk()?) as usize;
        if len < 60 || len % 8 != 0 || len > rows.len() || rows[4..6] != 2u16.to_le_bytes() {
            return None;
        }
        let parent = u64::from_le_bytes(rows[16..24].try_into().ok()?);
        if parent != 0 {
            changed.insert(parent);
        }
        if u32::from_le_bytes(rows[52..56].try_into().ok()?) & FILE_ATTRIBUTE_DIRECTORY.0 != 0 {
            // A directory can be replaced at the same path or become inaccessible.
            let id = u64::from_le_bytes(rows[8..16].try_into().ok()?);
            if id != 0 {
                changed.insert(id);
            }
        }
        rows = &rows[len..];
    }
    Some(i64::from_le_bytes(*next))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn changed_directories_and_bad_journal_blocks() {
        let mut data = 400i64.to_le_bytes().to_vec();
        for (id, parent, attr) in [(9u64, 5u64, 0u32), (13, 8, FILE_ATTRIBUTE_DIRECTORY.0)] {
            let mut row = [0u8; 64];
            row[..4].copy_from_slice(&64u32.to_le_bytes());
            row[4] = 2;
            row[8..16].copy_from_slice(&id.to_le_bytes());
            row[16..24].copy_from_slice(&parent.to_le_bytes());
            row[52..56].copy_from_slice(&attr.to_le_bytes());
            data.extend(row);
        }
        let mut dirs = HashSet::new();
        assert_eq!(records(&data, &mut dirs), Some(400));
        assert_eq!(dirs, HashSet::from([5, 8, 13]));
        for truncated in [&data[..4], &data[..55], &data[..data.len() - 1]] {
            assert!(records(truncated, &mut dirs).is_none());
        }
        data[12] = 3;
        assert!(records(&data, &mut dirs).is_none());
        data[12] = 2;
        data[8] = 0;
        assert!(records(&data, &mut dirs).is_none());
    }
}
