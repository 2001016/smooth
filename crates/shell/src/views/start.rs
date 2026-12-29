//! Start and search are one panel: typing turns the first into the second.
use crate::state::*;
use crate::ui::*;
use smooth_core::i18n::tr;
use smooth_core::{rect, Rect};

const PAD: f32 = 18.0;
const COLS: usize = 6;
const TILE: f32 = 92.0;
pub const ROWS: usize = 8;
const FILTERS: f32 = 42.0;
const ROW: f32 = 50.0;
/// The card next to the results: its picture, names and button, and a line for everything else that can be done.
// 32 px vertical insets plus picture, caption, folder and Open.
const CARD: f32 = 210.0;
const LINE: f32 = 34.0;

/// What is pinned in Start: the user's choice, or else the taskbar's pins.
pub fn pinned(st: &State) -> Vec<String> {
    match &st.cfg.bar.start_pins {
        Some(p) => p.clone(),
        None => st.pins().to_vec(),
    }
}
/// The apps listed below the pins.
fn listed(st: &State) -> &[smooth_platform::apps::App] {
    if st.cfg.search.all_apps {
        &st.apps
    } else {
        &[]
    }
}
pub fn searching(st: &State) -> bool {
    !st.within.is_empty() || !st.draft(Field::Search).trim().is_empty()
}

pub fn size(st: &State, ctx: Ctx) -> (f32, f32) {
    if searching(st) {
        let list = (st.results.len().min(ROWS) as f32 * ROW).max(CARD + 3.0 * LINE);
        // Enough for any of them, so that it stays as it is while going through the list.
        let list = st.results.iter().map(|h| CARD + h.more.len() as f32 * LINE).fold(list, f32::max);
        let extra = if st.scope == Scope::Files || !st.within.is_empty() { FILTERS } else { 0.0 };
        return (860.0f32.min(ctx.w - 24.0), PAD + FILTERS + extra + 48.0 + 12.0 + list + 12.0 + 20.0 + PAD);
    }
    let pins = pinned(st).len().div_ceil(COLS).clamp(1, 3) as f32;
    let recent = if st.cfg.search.recent { st.recent.len().min(6).div_ceil(2) as f32 } else { 0.0 };
    // Pins, recent files and the beginning of all apps, so that it is clear there is more below.
    let apps = if listed(st).is_empty() { 0.0 } else { 34.0 + 2.4 * TILE };
    let list = 30.0 + pins * TILE + if recent > 0.0 { 34.0 + recent * 48.0 } else { 0.0 } + apps;
    (640.0, (PAD + 48.0 + 12.0 + list + 10.0 + 40.0 + PAD).min(ctx.h - 24.0))
}

pub fn draw(ui: &mut Ui) {
    let (st, c) = (ui.st, ui.c);
    let mut a = ui.p.area().inset(PAD, PAD);
    let mut top = a.cut_top(48.0);
    let prompt = if let Some(p) = st.within.last() {
        let folder = std::path::Path::new(&p.root).file_name().and_then(|n| n.to_str()).unwrap_or(&p.root);
        let mut crumb = top.cut_left((ui.p.measure(folder, 13.0, 600) + 61.0).max(115.0).min(top.w * 0.44));
        ui.p.fill(crumb, 14.0, c.track);
        ui.spot(crumb, &format!("{} · {folder}", tr("Back")), 14.0, Act::LeaveProject).tip = Some(p.root.clone());
        crumb.cut_left(11.0);
        ui.p.icon(g::BACK, crumb.cut_left(19.0), 14.0, c.accent);
        crumb.cut_left(9.0);
        crumb.cut_right(10.0);
        ui.text(folder, crumb, 13.0, 600, c.text);
        top.cut_left(10.0);
        tr("Search in this folder")
    } else if !crate::privacy::ENABLED {
        tr("Search apps, files and the web")
    } else if st.cfg.search.files {
        tr("Search apps, files and folders")
    } else {
        tr("Apps")
    };
    ui.field(top, Field::Search, prompt, Some(g::SEARCH), 15.0);
    a.cut_top(12.0);
    if searching(st) {
        return results(ui, a);
    }
    let mut foot = a.cut_bottom(40.0);
    a.cut_bottom(10.0);
    let list = 30.0
        + pinned(st).len().div_ceil(COLS).max(1) as f32 * TILE
        + if recent(st) > 0 { 34.0 + recent(st).div_ceil(2) as f32 * 48.0 } else { 0.0 }
        + if listed(st).is_empty() { 0.0 } else { 34.0 + listed(st).len().div_ceil(COLS) as f32 * TILE };
    ui.out.body = Some((a, list));

    let me = foot.cut_left(260.0);
    let pic = rect(me.x, me.cy() - 15.0, 30.0, 30.0);
    ui.p.fill(pic, 15.0, c.accent);
    let name = if st.user.is_empty() { &st.cfg.general.name } else { &st.user };
    let name = if crate::privacy::ENABLED && name.is_empty() { "Smooth Privacy" } else { name };
    let initial: String = name.chars().next().unwrap_or('S').to_uppercase().collect();
    ui.center(&initial, pic, 13.5, 600, c.on_accent);
    ui.text(name, rect(pic.right() + 10.0, me.y, me.w - 40.0, me.h), 13.0, 600, c.text);
    ui.spot(me.inset(-4.0, 1.0), tr("Account settings"), 16.0, Act::Url("ms-settings:yourinfo".into()));
    if st.cfg.search.files {
        let label = tr("Workspaces");
        let w = (ui.p.measure(label, 13.0, 600) + 52.0).min(foot.w - 128.0);
        ui.button(foot.cut_left(w).inset(0.0, 3.0), Some(g::FOLDER), label, Kind::Normal, Act::Open(What::Menu(Menu::Workspaces)));
    }
    for (gl, l, act) in [
        // Behind a menu, so that no single click turns the computer off.
        (g::POWER, tr("Power"), Act::Open(What::Menu(Menu::Power))),
        (g::LOCK, tr("Lock"), Act::Session(Session::Lock)),
        (g::SETTINGS, tr("Windows settings"), Act::Url("ms-settings:".into())),
    ] {
        let b = foot.cut_right(40.0);
        ui.icon_button(b.center(36.0, 36.0), gl, l, act).tip = Some(l.into());
    }
}
fn recent(st: &State) -> usize {
    if st.cfg.search.recent {
        st.recent.len().min(6)
    } else {
        0
    }
}

fn tile(ui: &mut Ui, r: Rect, id: &str) {
    let name = ui.st.app_name(id);
    let q = r.inset(4.0, 3.0);
    ui.spot(q, &name, 16.0, Act::Launch(id.into())).alt = Act::Open(What::Menu(Menu::StartApp(id.into())));
    let key = ui.st.cfg.bar.icons.get(id).map_or(id, |s| s.as_str());
    ui.picture(&IconRef::App(key.into()), rect(q.cx() - 20.0, q.y + 12.0, 40.0, 40.0));
    ui.center(&name, rect(q.x + 5.0, q.bottom() - 28.0, q.w - 10.0, 20.0), 12.0, 400, ui.c.text);
}

pub fn body(ui: &mut Ui) {
    let (st, c) = (ui.st, ui.c);
    let mut a = ui.p.area();
    ui.text(tr("Pinned"), a.cut_top(30.0).inset(6.0, 0.0), 13.0, 600, c.dim);
    let pins = pinned(st);
    if pins.is_empty() {
        ui.text(tr("Right-click an app to pin it here"), a.cut_top(TILE).inset(6.0, 0.0), 13.0, 400, c.faint);
    }
    for row in pins.chunks(COLS) {
        for (id, r) in row.iter().zip(a.cut_top(TILE).columns(COLS, 0.0)) {
            tile(ui, r, id);
        }
    }
    if recent(st) > 0 {
        ui.text(tr("Recent"), a.cut_top(34.0).inset(6.0, 0.0), 13.0, 600, c.dim);
        for row in st.recent[..recent(st)].chunks(2) {
            for ((name, path), mut r) in row.iter().zip(a.cut_top(48.0).columns(2, 6.0)) {
                r = r.inset(2.0, 2.0);
                ui.spot(r, name, 12.0, Act::Url(path.clone())).alt = Act::Open(What::Menu(Menu::File(path.clone(), false)));
                r.cut_left(8.0);
                ui.picture(&IconRef::File(path.clone()), r.cut_left(28.0).center(26.0, 26.0));
                r.cut_left(10.0);
                ui.text(name, r, 12.5, 400, c.text);
            }
        }
    }
    // The list takes a moment after the start.
    if !listed(st).is_empty() {
        ui.text(tr("All apps"), a.cut_top(34.0).inset(6.0, 0.0), 13.0, 600, c.dim);
    }
    for row in listed(st).chunks(COLS) {
        for (app, r) in row.iter().zip(a.cut_top(TILE).columns(COLS, 0.0)) {
            tile(ui, r, &app.id);
        }
    }
}

fn result_icon(h: &Hit, preview: bool) -> IconRef {
    let IconRef::File(path) = &h.icon else { return h.icon.clone() };
    if crate::privacy::ENABLED {
        let kind = if h.kind == tr("Folder") {
            "/".to_string()
        } else {
            std::path::Path::new(&h.title).extension().and_then(|e| e.to_str()).filter(|e| e.len() <= 16 && e.bytes().all(|b| b.is_ascii_alphanumeric())).unwrap_or_default().to_ascii_lowercase()
        };
        IconRef::File(format!("file-type:{kind}"))
    } else if preview {
        IconRef::File(format!("preview:{path}"))
    } else {
        h.icon.clone()
    }
}

#[cfg(all(test, feature = "privacy"))]
#[test]
fn privacy_file_icons_never_ask_for_the_document_or_thumbnail() {
    for (name, folder, expected) in [("笔记.TXT", false, "txt"), ("照片.png", false, "png"), ("资料.zip", true, "/"), ("清单", false, "")] {
        let hit = crate::search::file_hit(&smooth_platform::files::Hit { name: name.into(), path: format!(r"D:\示例\{name}"), folder });
        for preview in [true, false] {
            assert!(matches!(result_icon(&hit, preview), IconRef::File(key) if key == format!("file-type:{expected}")));
        }
    }
}

fn type_filters(ui: &mut Ui, mut filters: Rect, options: &[FileKind]) {
    let max = (filters.w / options.len() as f32 - 5.0).max(1.0);
    for &kind in options {
        let title = match kind {
            FileKind::All => tr("All"),
            FileKind::Excel => "Excel",
            FileKind::Word => "Word",
            FileKind::Pdf => "PDF",
            FileKind::Image => tr("Pictures"),
            FileKind::Folder => tr("Folder"),
        };
        let w = (ui.p.measure(title, 13.0, 600) + 30.0).clamp(66.0, 174.0).min(max);
        let selected = kind == ui.st.file_kind;
        ui.button(filters.cut_left(w), None, title, if selected { Kind::Primary } else { Kind::Quiet }, Act::FilterFiles(kind)).role = Role::Radio(selected);
        filters.cut_left(5.0);
    }
}

fn results(ui: &mut Ui, mut a: Rect) {
    let (st, c) = (ui.st, ui.c);
    let mut filters = a.cut_top(FILTERS);
    filters.cut_bottom(12.0);
    let first = st.selected / ROWS * ROWS;
    if st.results.len() > ROWS {
        let b = filters.cut_right(32.0);
        if first + ROWS < st.results.len() {
            ui.button(b, None, "›", Kind::Normal, Act::ResultsPage(true));
        }
        let pages = filters.cut_right(66.0);
        ui.center(&format!("{} / {}", 1 + first / ROWS, st.results.len().div_ceil(ROWS)), pages, 12.0, 500, c.dim);
        let b = filters.cut_right(32.0);
        if first > 0 {
            ui.button(b, None, "‹", Kind::Normal, Act::ResultsPage(false));
        }
    }
    if !st.within.is_empty() {
        type_filters(ui, filters, crate::search::PROJECT_TYPES);
        let mut row = a.cut_top(FILTERS);
        row.cut_bottom(12.0);
        if st.cfg.search.arke.configured() && st.workspace.group.id() == 0 {
            let title = if st.workspace.pending { tr("Waiting for Arke…") } else { tr("Search with Arke") };
            let w = (ui.p.measure(title, 13.0, 600) + 34.0).min(row.w * 0.3);
            ui.button(row.cut_right(w), None, title, Kind::Normal, Act::SearchArke).tip = Some(tr("Search this folder only").into());
            row.cut_right(6.0);
        }
        let max = (row.w / 5.0 - 4.0).max(1.0);
        for mode in crate::workspace::Group::ALL {
            let title = mode.title();
            let w = (ui.p.measure(title, 13.0, 600) + 24.0).min(max);
            let active = mode == st.workspace.group;
            ui.button(row.cut_left(w), None, title, if active { Kind::Normal } else { Kind::Quiet }, Act::ChooseGroup(mode)).role = Role::Radio(active);
            row.cut_left(4.0);
        }
    } else {
        let options = crate::search::scopes(st);
        let max = (filters.w / options.len() as f32 - 5.0).max(1.0);
        for &scope in options {
            let title = match scope {
                Scope::All => tr("All"),
                Scope::Apps => tr("Apps"),
                Scope::Windows => tr("Open window"),
                Scope::Files => tr("Files"),
                Scope::Folders => tr("Folder"),
            };
            let width = (ui.p.measure(title, 13.0, 600) + 30.0).clamp(66.0, 174.0).min(max);
            let selected = scope == st.scope;
            ui.button(filters.cut_left(width), None, title, if selected { Kind::Primary } else { Kind::Quiet }, Act::Scope(scope)).role = Role::Radio(selected);
            filters.cut_left(5.0);
        }
        if st.scope == Scope::Files {
            let mut types = a.cut_top(FILTERS);
            types.cut_bottom(12.0);
            type_filters(ui, types, crate::search::FILE_TYPES);
        }
    }
    let mut foot = a.cut_bottom(20.0);
    let alt = st.results.get(st.selected).and_then(|h| {
        h.more.iter().find_map(|m| match m.2 {
            Act::Admin(_) => Some(tr("As administrator")),
            Act::Reveal(_) => Some(tr("Show in folder")),
            _ => None,
        })
    });
    for (key, what) in [("Enter", tr("Open")), ("Ctrl + Enter", alt.unwrap_or("")), ("↑ ↓", tr("Choose")), ("Esc", if st.within.is_empty() { tr("Close") } else { tr("Back") })] {
        if what.is_empty() {
            continue;
        }
        let w = ui.p.measure(key, 11.0, 600) + 12.0;
        let k = foot.cut_left(w);
        ui.p.fill(k, 6.0, c.track);
        ui.center(key, k, 11.0, 600, c.dim);
        foot.cut_left(7.0);
        let w = ui.p.measure(what, 11.5, 400) + 18.0;
        ui.text(what, foot.cut_left(w), 11.5, 400, c.faint);
    }
    a.cut_bottom(12.0);
    let pending = tr("Searching files…");
    let note = if st.workspace.pending { Some(tr("Arke · searching…")) } else { st.workspace.notice };
    if let Some(text) = note {
        ui.right(text, foot, 11.5, 400, c.dim);
    }
    if st.results.is_empty() {
        ui.empty(a, g::SEARCH, if st.file_pending || st.workspace.pending || st.workspace.scheduled { pending } else { tr("Nothing found") }, st.draft(Field::Search));
        return;
    }
    if note.is_none() && st.file_pending && foot.w > ui.p.measure(pending, 11.5, 400) + 10.0 {
        ui.right(pending, foot, 11.5, 400, c.dim);
    }
    let mut side = a.cut_right(a.w * 0.4);
    a.cut_right(14.0);
    for (i, h) in st.results.iter().enumerate().skip(first).take(ROWS) {
        let r = a.cut_top(ROW);
        let q = r.inset(0.0, 1.5);
        if i == st.selected {
            ui.out.ring = Some((q, 13.0));
        }
        let s = ui.spot(q, &format!("{}. {}", h.title, h.kind), 13.0, Act::Result(i));
        s.role = Role::Radio(i == st.selected);
        if let IconRef::File(path) = &h.icon {
            s.tip = Some(path.clone());
        }
        s.alt = match (&h.act, &h.icon) {
            (Act::Launch(id), _) => Act::Open(What::Menu(Menu::StartApp(id.clone()))),
            (_, IconRef::File(p)) => Act::Open(What::Menu(Menu::File(p.clone(), h.kind == tr("Folder")))),
            _ => Act::None,
        };
        let mut r = q.inset(10.0, 0.0);
        ui.picture(&result_icon(h, false), r.cut_left(30.0).center(28.0, 28.0));
        r.cut_left(12.0);
        let tag = if !st.within.is_empty() {
            match &h.icon {
                IconRef::File(path) => match crate::workspace::grouped(&st.cfg.search, path) {
                    1 => tr("Starred files"),
                    2 => tr("To review"),
                    _ => h.kind,
                },
                _ => h.kind,
            }
        } else {
            h.kind
        };
        let w = ui.p.measure(tag, 11.5, 400) + 4.0;
        ui.right(tag, r.cut_right(w), 11.5, 400, if tag == h.kind { c.faint } else { c.accent });
        r.cut_right(8.0);
        if h.sub.is_empty() {
            ui.text(&h.title, r, 13.5, 600, c.text);
        } else {
            ui.text(&h.title, rect(r.x, r.y + 5.0, r.w, 20.0), 13.5, 600, c.text);
            ui.text(&h.sub, rect(r.x, r.y + 24.0, r.w, 17.0), 11.5, 400, c.dim);
        }
    }
    let Some(h) = st.results.get(st.selected) else { return };
    ui.card(side);
    side = side.inset(14.0, 16.0);
    let file = matches!(h.icon, IconRef::File(_));
    let pic = side.cut_top(if file { 76.0 } else { 62.0 });
    let bounds = if file && !crate::privacy::ENABLED { pic.center(110.0, 72.0) } else { pic.center(58.0, 58.0) };
    ui.picture(&result_icon(h, true), bounds);
    side.cut_top(10.0);
    ui.center(&h.title, side.cut_top(24.0), 16.0, 600, c.text);
    ui.center(if h.sub.is_empty() { h.kind } else { &h.sub }, side.cut_top(20.0), 12.0, 400, c.dim);
    side.cut_top(12.0);
    ui.button(side.cut_top(36.0), None, tr("Open"), Kind::Primary, Act::Result(st.selected));
    for (gl, l, act) in &h.more {
        if side.h < LINE {
            break;
        }
        side.cut_top(2.0);
        let mut r = side.cut_top(32.0);
        let bad = *gl == g::DELETE;
        let shortcut = matches!(act, Act::SearchHere(_) | Act::FileUsage(_));
        ui.spot(r, l, 10.0, act.clone());
        if matches!(act, Act::QuickPreview(_)) {
            ui.right("F3", r.cut_right(38.0).inset(6.0, 0.0), 11.0, 400, c.faint);
        }
        if shortcut && r.w > ui.p.measure(l, 13.0, 400) + 180.0 {
            ui.right("Ctrl+Shift+Enter", r.cut_right(110.0).inset(6.0, 0.0), 11.0, 400, c.faint);
        }
        r.cut_left(10.0);
        ui.p.icon(*gl, r.cut_left(18.0), 14.0, if bad { c.bad } else { c.dim });
        r.cut_left(10.0);
        ui.text(l, r, 13.0, 400, if bad { c.bad } else { c.text });
    }
}
