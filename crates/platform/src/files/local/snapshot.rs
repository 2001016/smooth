//! A compact, versioned directory tree per drive. Child positions are implicit
//! in breadth-first order. No on-disk node IDs, paths or pointers are trusted.
use super::journal::{Cursor, Identity};
use super::query::Page;
use super::{Catalog, Node};
use std::collections::{HashSet, VecDeque};
use windows::Win32::UI::Shell::IsUserAnAdmin;

// A corrupt or extremely large file must not cause unbounded allocations.
// This limit applies to the optional disk cache, not the live catalog.
pub(super) const LIMIT: usize = 256 * 1024 * 1024;
const MAX_DIRS: usize = 2_000_000;
const MAX_ITEMS: usize = 8_000_000;

pub(super) struct Snapshot {
    pub cursor: Cursor,
    pub pages: Vec<Page>,
}

impl Snapshot {
    pub fn write(catalog: &Catalog, root: usize, identity: Identity, cursor: Cursor) -> Option<Vec<u8>> {
        let mut out = Vec::new();
        out.extend(identity.serial.to_le_bytes());
        out.extend(identity.id.to_le_bytes());
        out.push(unsafe { IsUserAnAdmin() }.as_bool() as u8);
        out.extend(cursor.journal.to_le_bytes());
        out.extend(cursor.next.to_le_bytes());
        let mut queue = VecDeque::from([root]);
        let (mut count, mut items) = (0, 0);
        while let Some(id) = queue.pop_front() {
            let node = &catalog.nodes[id];
            items += node.page.len();
            count += 1;
            if !node.loaded || count > MAX_DIRS || items > MAX_ITEMS || node.page.directory_id == 0 && node.page.len() != 0 {
                return None;
            }
            node.page.encode(&mut out);
            if out.len() > LIMIT {
                return None;
            }
            queue.extend(node.page.folders().map(|(_, child)| child));
        }
        Some(out)
    }

    pub fn read(mut data: &[u8], expected: Identity) -> Option<Self> {
        let serial = u32::from_le_bytes(data.split_off(..4)?.try_into().ok()?);
        let id = u64::from_le_bytes(data.split_off(..8)?.try_into().ok()?);
        let admin = data.split_off_first()?;
        if serial != expected.serial || id != expected.id || *admin != unsafe { IsUserAnAdmin() }.as_bool() as u8 {
            return None;
        }
        let journal = u64::from_le_bytes(data.split_off(..8)?.try_into().ok()?);
        let next = i64::from_le_bytes(data.split_off(..8)?.try_into().ok()?);
        let mut pages = vec![];
        let mut expected_pages = 1;
        let mut items = 0;
        while pages.len() < expected_pages {
            let page = Page::decode(&mut data)?;
            items += page.len();
            expected_pages += page.folders().count();
            if items > MAX_ITEMS || expected_pages > MAX_DIRS || pages.is_empty() && page.directory_id != id {
                return None;
            }
            pages.push(page);
        }
        data.is_empty().then_some(Self { cursor: Cursor { journal, next }, pages })
    }

    pub fn install(self, catalog: &mut Catalog, root: usize, changes: Option<HashSet<u64>>) {
        catalog.todo.retain(|&i| i != root);
        let mut queue = VecDeque::from([root]);
        for mut page in self.pages {
            // The decoder checked that the number of children matches exactly.
            let id = queue.pop_front().unwrap();
            if changes.as_ref().is_some_and(|dirs| dirs.contains(&page.directory_id)) {
                catalog.dirty.insert(id);
            }
            page.link(|slot, _| {
                let child = catalog.nodes.len();
                catalog.nodes.push(Node::new(id, slot, false));
                queue.push_back(child);
                child
            });
            catalog.nodes[id].page = page;
            catalog.nodes[id].loaded = true;
        }
        if changes.is_none() {
            catalog.invalid.insert(root);
        }
    }
}
