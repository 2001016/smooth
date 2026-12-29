//! Doing what was asked for.
use crate::app::{App, Tick};
use crate::jobs;
use crate::overlay::{grows_from, panel_owner, Slot};
use crate::state::*;
use crate::surface::{Poke, STEP};
use crate::views::topic;
use crate::workspace;
use smooth_core::config::Island;
use smooth_core::edit::TextBox;
use smooth_core::i18n::tr;
use smooth_core::removal::Remove;
use smooth_core::stash::StashKind;
use smooth_core::store::{OwnEvent, Todo};
use smooth_core::{quickadd, Rect};
use smooth_platform::bridge::{self, Tool};
use smooth_platform::{apps, audio, clipboard, media, net, notify, power, taskbar, tray, util, wallpaper, wins};
use std::time::{Duration, Instant};
use windows::Win32::Foundation::RECT;

/// Where an action was started.
#[derive(Clone, Copy)]
pub struct At {
    pub monitor: isize,
    pub slot: Slot,
    pub from: Rect,
    pub x: f32,
    pub y: f32,
}

impl App {
    pub fn show_desktop(&mut self) {
        self.close(false);
        if !taskbar::toggle_desktop() {
            self.say(tr("Show desktop"), tr("That did not work"));
        }
    }
    pub fn act(&mut self, a: Act, at: At) {
        // A menu is gone once something was chosen from it.
        if at.slot == Slot::Menu {
            self.close_menu();
        }
        match a {
            Act::None | Act::Slide(_) => {}
            Act::Agent(_) | Act::Claude(_) | Act::Town(_) | Act::Update | Act::LookForUpdate if crate::privacy::ENABLED => {}
            Act::Url(ref u) if crate::privacy::ENABLED && crate::privacy::web_url(u) => {}
            Act::Open(What::Menu(m)) => {
                // A menu of the bar has nothing to do with the panel that is open next to it.
                if matches!(at.slot, Slot::Bar(i) if self.panel().is_some_and(|p| grows_from(&self.st, p) != Some(i))) {
                    self.close(false);
                }
                self.open_menu(What::Menu(m), at.monitor, at.x, at.y)
            }
            // It must not take the keyboard from whatever the screenshot is for.
            Act::Open(What::Shot) => self.open_soft(What::Shot, at.monitor, at.from),
            Act::Open(w) => {
                // An alert can refer to the same widget currently showing history.
                if self.st.load_window != 0 && matches!(w, What::Widget(Island::Cpu | Island::Memory | Island::Disk | Island::Network | Island::Gpu)) {
                    self.st.load_window = 0;
                    self.dirty |= topic::STATS | topic::VIEW;
                    self.later(Tick::Stats, 0);
                }
                let from = match &w {
                    What::Windows(_) => Some(at.from),
                    // Keep the original bar anchor when switching tabs, including unpinned metrics.
                    What::Widget(Island::Cpu | Island::Memory | Island::Gpu | Island::Disk | Island::Network) => self
                        .shown
                        .panel
                        .as_ref()
                        .filter(|p| p.monitor == at.monitor && matches!(p.what, What::Widget(Island::Cpu | Island::Memory | Island::Gpu | Island::Disk | Island::Network)))
                        .map(|p| p.from),
                    _ => None,
                };
                self.open(w, Some(at.monitor), from)
            }
            Act::Toggle(w) => {
                if self.is_open(&w, at.monitor) && !self.soft {
                    self.close(true)
                } else {
                    let from = (self.st.cfg.bar.floating_panels && panel_owner(&w).is_some() || matches!(w, What::Widget(smooth_core::config::Island::Apps))).then_some(at.from);
                    self.open(w, Some(at.monitor), from)
                }
            }
            Act::Close => self.close(true),

            Act::App(id) => self.app(&id, at),
            Act::Windows(id) => self.open(What::Windows(id), Some(at.monitor), Some(at.from)),
            Act::Launch(id) => self.launch(id, false),
            Act::Admin(id) => self.launch(id, true),
            Act::NewWindow(id) => self.launch(id, false),
            Act::Pin(id) => {
                let mut v = self.st.pins().to_vec();
                if !v.contains(&id) {
                    v.push(id);
                }
                self.set(|c| c.bar.pins = Some(v));
            }
            Act::Unpin(id) => {
                let mut v = self.st.pins().to_vec();
                v.retain(|p| *p != id);
                self.set(|c| c.bar.pins = Some(v));
            }
            Act::StartPin(id, on) => {
                let mut v = crate::views::start::pinned(&self.st);
                v.retain(|p| *p != id);
                if on {
                    v.push(id);
                }
                self.set(|c| c.bar.start_pins = Some(v));
            }
            Act::Uninstall(id) => {
                self.expect();
                self.close(false);
                if let Some(a) = self.st.app(&id).cloned() {
                    if matches!(a.remove, Remove::Package(_)) {
                        self.say(&tr("Uninstalling {}").replace("{}", &a.name), "");
                    }
                    jobs::uninstall(&self.link, a);
                }
            }
            Act::HideApp(id) => self.set(|c| c.bar.hidden_apps.push(id)),
            Act::ChooseIcon(id) => {
                self.close(false);
                jobs::choose_icon(&self.link, id);
            }
            Act::ResetIcon(id) => self.set(|c| {
                c.bar.icons.remove(&id);
            }),
            Act::CloseApp(id) => {
                for h in self.windows_of(&id, at.monitor) {
                    wins::close(h);
                }
            }
            Act::EndTask(id) => {
                let mut pids: Vec<u32> = self.st.wins.iter().filter(|w| self.st.owner.get(&w.hwnd) == Some(&id)).map(|w| w.pid).collect();
                pids.sort_unstable();
                pids.dedup();
                let failed = pids.into_iter().filter(|p| !wins::end_task(*p)).count();
                if failed > 0 {
                    self.say(tr("Windows did not allow it"), &self.st.app_name(&id));
                }
            }
            Act::EndProcess(pid) => {
                if !wins::end_task(pid) {
                    self.say(tr("Windows did not allow it"), "");
                }
            }
            Act::Window(h) => {
                self.close(false);
                wins::activate(h);
            }
            Act::ShowDesktop => self.show_desktop(),
            Act::CloseWindow(h) => {
                wins::close(h);
                self.st.wins.retain(|x| x.hwnd != h);
                self.st.switch.retain(|x| *x != h);
                self.switch_all.retain(|x| *x != h);
                self.st.selected = self.st.selected.min(self.st.switch.len().saturating_sub(1));
                self.dirty |= topic::ALL;
                self.after(Tick::Windows, 200);
            }

            Act::Media(c) => {
                if c == media::Cmd::Toggle {
                    // Do not wait for the player to answer.
                    if let Some(t) = &mut self.st.track {
                        (t.position, t.at, t.playing) = (t.now(), Instant::now(), !t.playing);
                        self.dirty |= topic::MEDIA;
                    }
                }
                if let Some(to) = &self.to.media {
                    let _ = to.send(c);
                }
            }
            Act::Timer(s) => self.timer(s, false),
            Act::Focus => self.timer(self.st.cfg.home.focus_minutes * 60, true),
            Act::TimerPause => {
                if let Some(t) = &mut self.st.timer {
                    match t.paused.take() {
                        Some(left) => t.ends = Instant::now() + left,
                        None => t.paused = Some(t.left()),
                    }
                }
                self.cancel(Tick::Second);
                self.dirty |= topic::TIMER;
            }
            Act::TimerStop => {
                self.st.timer = None;
                self.cancel(Tick::Second);
                self.dirty |= topic::TIMER;
            }

            Act::Tab(t) => {
                self.set_field(None);
                self.st.tab = t;
                self.dirty |= topic::VIEW;
            }
            Act::Paste(id) => self.paste(id),
            Act::StashCopy(id) => self.copy_item(id),
            Act::Sort(s) => self.sort_clips(s),
            Act::Edit(p) => self.draw_on(p),
            Act::StashPin(id) => {
                if let Some(i) = self.st.stash.items.iter_mut().find(|i| i.id == id) {
                    i.pinned ^= true;
                }
                self.forget_pictures(vec![]);
            }
            Act::StashDelete(id) => {
                let gone = self.st.stash.remove(id);
                self.forget_pictures(gone);
            }
            Act::StashClear => {
                let gone = self.st.stash.clear();
                self.forget_pictures(gone);
            }
            Act::TodoDone(i) => {
                if let Some(t) = self.st.todos.get_mut(i) {
                    t.done ^= true;
                }
                self.todos_changed();
            }
            Act::TodoDelete(i) => {
                if i < self.st.todos.len() {
                    self.st.todos.remove(i);
                }
                self.todos_changed();
            }
            Act::Agent(id) => {
                if self.st.toast.as_ref().is_some_and(|t| t.to == To::Thread(id.clone())) {
                    self.st.toast = None;
                    self.dirty |= topic::NOTES;
                }
                if let Some(link) = smooth_platform::agents::root().and_then(|r| smooth_platform::agents::link(&r, &id)) {
                    self.act(Act::Url(link), at);
                }
            }
            Act::WeChat(pid, until) => {
                let Some(toast) = self.st.toast.as_ref().filter(|t| t.accepts_click(pid, until, Instant::now())) else {
                    return;
                };
                let target = toast.preview.as_ref().and_then(|p| p.target.clone());
                self.wechat_selection = None;
                self.dismiss(0);
                if self.run.hands_off || !util::process_path(pid).is_some_and(|path| smooth_core::wechat::executable(&path)) {
                    return;
                }
                let main = smooth_platform::wechat::Source::main(pid);
                if let Some(s) = main.filter(|s| s.on_desktop()) {
                    self.close(false);
                    wins::activate(s.hwnd);
                } else if let Some(index) = self.st.tray.iter().position(|icon| tray::owner_pid(icon) == pid) {
                    self.tray_icon(index, at, tray::Click::Double);
                } else if let Some(w) = self.st.wins.iter().find(|w| w.pid == pid && wins::pid(util::hwnd(w.hwnd)) == pid) {
                    let h = w.hwnd;
                    self.close(false);
                    wins::activate(h);
                    return;
                } else {
                    return;
                }
                if let (Some(target), Some(main)) = (target, main) {
                    let ticket = std::sync::Arc::new(());
                    target.select_after_open(main, std::sync::Arc::downgrade(&ticket));
                    self.wechat_selection = Some(ticket);
                }
            }
            Act::NoteOpen(id) => {
                let note = self.st.notes.iter().find(|n| n.id == id).or(self.st.toast.as_ref().map(|t| &t.note)).cloned();
                self.dismiss(id);
                match note {
                    Some(notify::Note { link: Some(l), .. }) => self.act(Act::Url(l), at),
                    Some(n) if !n.aumid.is_empty() => self.show(&self.st.sender(&n)),
                    _ => {}
                }
            }
            Act::NoteDismiss(id) => self.dismiss(id),
            Act::NotesClear => {
                self.to.notes(notify::Cmd::Clear);
                self.st.notes.clear();
                self.st.toast = None;
                self.dirty |= topic::NOTES;
            }
            Act::CopyCode => {
                if let Some(c) = self.st.code.clone() {
                    if self.copy(&c.digits) {
                        self.st.code = Some(Code { copied: true, until: Instant::now() + Duration::from_millis(1800), ..c });
                        self.dirty |= topic::PILL;
                    }
                }
            }

            Act::Day(d) => {
                self.st.day = d;
                self.dirty |= topic::VIEW;
            }
            Act::Month => {
                self.st.month ^= true;
                self.dirty |= topic::VIEW;
            }
            Act::EventDelete(i) => {
                if i < self.st.own.len() {
                    self.st.own.remove(i);
                }
                self.events_changed();
            }
            Act::Field(f) => self.set_field(Some(f)),
            Act::Submit(f) => self.submit(f),
            Act::QuickPreview(path) => {
                self.close(false);
                util::thread("local preview", move || smooth_platform::preview::show(&path));
            }
            Act::PinWorkspace(root) => {
                if !workspace::pinned(&self.st.cfg.search, &root) && self.st.cfg.search.workspaces.len() >= 10 {
                    self.say(tr("Workspaces"), tr("Unpin a workspace first."));
                    return;
                }
                self.set(|c| workspace::pin(&mut c.search, root));
                self.refresh_search();
                self.dirty |= topic::VIEW | topic::SEARCH;
            }
            Act::ChooseGroup(group) => {
                self.st.workspace.group = group;
                self.focus = None;
                self.set_field(Some(Field::Search));
                self.edited(Field::Search);
            }
            Act::MarkFile(path, id) => {
                if id != 0 && self.st.cfg.search.grouped_files.len() >= 512 && workspace::grouped(&self.st.cfg.search, &path) == 0 {
                    self.say(tr("File group"), tr("Remove a saved file first."));
                    return;
                }
                self.set(|c| workspace::mark(&mut c.search, path, id));
                self.refresh_search();
                self.dirty |= topic::VIEW | topic::SEARCH;
            }
            Act::BindTool(tool) => {
                let link = self.link.clone();
                util::thread("choose local program", move || {
                    if let Some(path) = crate::pick::executable(tool == Tool::Arke) {
                        let res = bridge::fingerprint(tool, &path).map(|sha256| smooth_core::config::LocalTool { path, sha256 });
                        link.send(jobs::Msg::ToolBound(tool, res));
                    }
                });
            }
            Act::UnbindTool(tool) => {
                self.set(|c| {
                    *workspace::binding(&mut c.search, tool) = Default::default();
                    if tool == Tool::Arke {
                        c.search.auto_arke = false;
                    }
                });
            }
            Act::LocateArke(path) => {
                let tool = self.st.cfg.search.arke.clone();
                let link = self.link.clone();
                util::thread("locate file", move || link.send(jobs::Msg::ToolOpened(Tool::Arke, bridge::locate(&tool.path, &tool.sha256, &path))));
            }
            Act::OpenFolder(path) => {
                self.expect();
                self.close(false);
                let tool = self.st.cfg.search.arke.clone();
                let link = self.link.clone();
                util::thread("open folder", move || link.send(jobs::Msg::ToolOpened(Tool::Arke, bridge::open_folder(&tool.path, &tool.sha256, &path))));
            }
            Act::ResourceMonitor => {
                self.expect();
                self.close(false);
                util::thread("resource monitor", || {
                    if let Some(root) = std::env::var_os("SystemRoot") {
                        let exe = std::path::PathBuf::from(root).join("System32").join("resmon.exe");
                        if exe.is_absolute() && exe.is_file() {
                            util::open(&exe.to_string_lossy());
                        }
                    }
                });
            }
            Act::ArkeHome => {
                self.close(false);
                let tool = self.st.cfg.search.arke.clone();
                let link = self.link.clone();
                util::thread("open file manager", move || match bridge::arke_home(&tool.path, &tool.sha256) {
                    Ok(true) => {}
                    Ok(false) => {
                        util::run("explorer.exe", "", false);
                    }
                    Err(e) => link.send(jobs::Msg::ToolOpened(Tool::Arke, Err(e))),
                });
            }
            Act::LoadWindow(hours) => {
                if matches!(hours, 0 | 1 | 24) {
                    self.st.load_window = hours;
                    self.st.top.clear();
                    self.dirty |= topic::STATS | topic::VIEW;
                    self.later(Tick::Stats, 0);
                }
            }
            Act::ArgusPage(page) => {
                self.expect();
                self.close(false);
                let tool = self.st.cfg.search.argus.clone();
                let link = self.link.clone();
                util::thread("monitor page", move || match bridge::start_argus(&tool.path, &tool.sha256, Some(page)) {
                    Ok(true) => link.send(jobs::Msg::ArgusHint(page)),
                    Ok(false) => {}
                    Err(e) => link.send(jobs::Msg::ToolOpened(Tool::Argus, Err(e))),
                });
            }
            Act::LaunchArgus => {
                let tool = self.st.cfg.search.argus.clone();
                let link = self.link.clone();
                util::thread("open monitor", move || link.send(jobs::Msg::ToolOpened(Tool::Argus, bridge::launch_argus(&tool.path, &tool.sha256))));
            }
            Act::SearchArke => self.request_arke(false),
            Act::FileUsage(path) => {
                self.close(false);
                let tool = self.st.cfg.search.argus.clone();
                util::thread("file usage", move || smooth_platform::file_usage::show_with_argus(&path, tool.configured().then_some(&tool)));
            }
            Act::SearchHere(root) => {
                if self.st.cfg.search.files && self.panel() == Some(&What::Start) {
                    self.focus = None;
                    self.set_field(Some(Field::Search));
                    let previous = self.st.drafts.insert(Field::Search, TextBox::default()).unwrap_or_default();
                    self.st.workspace.enter();
                    self.st.within.push(ProjectScope { root, previous, scope: self.st.scope, kind: self.st.file_kind });
                    self.st.file_kind = FileKind::All;
                    self.st.scope = Scope::All;
                    self.edited(Field::Search);
                    self.dirty |= topic::VIEW | topic::EDIT;
                }
            }
            Act::LeaveProject => {
                if let Some(project) = self.st.within.pop() {
                    self.st.workspace.leave();
                    self.to.files.leave_project();
                    self.focus = None;
                    self.set_field(Some(Field::Search));
                    self.st.drafts.insert(Field::Search, project.previous);
                    self.st.scope = project.scope;
                    self.st.file_kind = project.kind;
                    self.edited(Field::Search);
                    self.dirty |= topic::VIEW | topic::EDIT;
                }
            }
            Act::FilterFiles(kind) => {
                self.focus = None;
                self.set_field(Some(Field::Search));
                if self.st.file_kind != kind {
                    self.st.file_kind = kind;
                    self.edited(Field::Search);
                }
            }
            Act::Scope(scope) => {
                let files_before = crate::search::needs_files(&self.st);
                let filtered = self.st.file_kind != FileKind::All || (self.st.cfg.search.auto_arke && self.st.scope != scope);
                self.st.file_kind = FileKind::All;
                self.st.scope = scope;
                if filtered || crate::search::needs_files(&self.st) != files_before {
                    self.schedule_files();
                }
                self.set_field(Some(Field::Search));
                self.st.results = crate::search::results(&self.st, self.st.draft(Field::Search));
                self.st.selected = 0;
                self.dirty |= topic::SEARCH;
            }
            Act::ResultsPage(next) => {
                let rows = crate::views::start::ROWS;
                let old = self.st.selected;
                self.st.selected = if next { (old + rows).min(self.st.results.len().saturating_sub(1)) } else { old.saturating_sub(rows) };
                self.dirty |= topic::SEARCH;
            }
            Act::Result(i) => {
                if let Some(h) = self.st.results.get(i).cloned() {
                    self.act(h.act, at);
                }
            }

            Act::Session(s) => {
                self.close(false);
                self.save();
                match s {
                    Session::Lock => util::session::lock(),
                    Session::Sleep => util::session::sleep(),
                    Session::SignOut => util::session::sign_out(),
                    Session::Restart => util::session::restart(),
                    Session::ShutDown => util::session::shut_down(),
                }
            }

            Act::Wifi(on) => {
                self.st.net.wifi = Some(on);
                let _ = self.to.net.send(net::Cmd::WifiPower(on));
                if on {
                    self.after(Tick::Rescan, 0);
                }
                self.dirty |= topic::NET;
            }
            Act::RefreshWifi => self.after(Tick::Rescan, 0),
            Act::Bluetooth(on) => {
                self.st.net.bluetooth = Some(on);
                let _ = self.to.net.send(net::Cmd::BluetoothPower(on));
                self.dirty |= topic::NET;
            }
            Act::Connect(ssid, ask) => {
                if ask {
                    self.st.drafts.insert(Field::WifiPassword, TextBox::default());
                    self.st.wifi_ask = Some(ssid);
                    self.set_field(Some(Field::WifiPassword));
                    self.dirty |= topic::VIEW;
                } else {
                    self.st.wifi_ask = None;
                    let _ = self.to.net.send(net::Cmd::Connect(ssid, None));
                }
            }
            Act::Disconnect => {
                let _ = self.to.net.send(net::Cmd::Disconnect);
            }
            Act::Output(id) => {
                self.st.sound.device.clone_from(&id);
                let _ = self.to.audio.send(audio::Cmd::Device(id));
                self.dirty |= topic::SOUND;
            }
            Act::Mixer => {
                self.st.mixer ^= true;
                let _ = self.to.audio.send(audio::Cmd::Watch(self.st.mixer));
                self.dirty |= topic::SOUND;
            }
            Act::Mute => {
                self.st.sound.muted ^= true;
                let _ = self.to.audio.send(audio::Cmd::ToggleMute);
                self.dirty |= topic::SOUND;
            }
            Act::MuteApp(exe, on) => {
                for s in self.st.sound.sessions.iter_mut().filter(|s| s.exe == exe) {
                    s.muted = on;
                }
                let _ = self.to.audio.send(audio::Cmd::SessionMute(exe, on));
                self.dirty |= topic::SOUND;
            }
            Act::Mode(m) => {
                self.st.mode = Some(m);
                let _ = self.to.power.send(power::Pick::Mode(m));
                self.dirty |= topic::POWER;
            }
            Act::Plan(id) => {
                self.st.plans.iter_mut().for_each(|p| p.active = p.id == id);
                let _ = self.to.power.send(power::Pick::Plan(id));
                self.dirty |= topic::POWER;
            }

            Act::Tray(i) => {
                let again = self.tray_click.take().is_some_and(|(k, t)| k == i && t.elapsed() < tray::double_click_time());
                if !again {
                    self.tray_click = Some((i, Instant::now()));
                    self.later(Tick::TrayClick, tray::double_click_time().as_millis() as u64);
                }
                self.tray_icon(i, at, if again { tray::Click::Double } else { tray::Click::Left });
            }
            Act::TrayMenu(i) => self.tray_icon(i, at, tray::Click::Right),

            Act::Wallpaper(p) => util::thread("set wallpaper", move || {
                wallpaper::set(&p);
            }),
            Act::ScreenDay(d) => {
                self.st.screen_day = d.clamp(-59, 0);
                self.dirty |= topic::VIEW | topic::SCREEN;
            }
            Act::Url(u) => {
                self.expect();
                self.close(false);
                let shot = u.starts_with("ms-screenclip:");
                util::thread("open", move || {
                    if shot {
                        // Our own panel should not be in the picture.
                        std::thread::sleep(Duration::from_millis(350));
                    }
                    util::open(&u);
                });
            }
            Act::Reveal(p) => {
                self.expect();
                self.close(false);
                let tool = self.st.cfg.search.arke.clone();
                let link = self.link.clone();
                util::thread("show in folder", move || link.send(jobs::Msg::ToolOpened(Tool::Arke, bridge::reveal(&tool.path, &tool.sha256, &p))));
            }
            Act::Copy(t) => {
                if self.copy(&t) {
                    self.close(true);
                    self.say(tr("Copied"), &t);
                }
            }
            Act::Town(t) => {
                self.st.drafts.insert(Field::Town, TextBox::default());
                self.set_field(None);
                self.set(|c| c.weather.town = Some(t));
            }
            Act::Set(f) => self.set(|c| f(c)),
            Act::Autostart(on) => {
                if let Err(e) = crate::install::set_autostart(on) {
                    self.say(tr("That did not work"), &e.message());
                }
                self.st.autostart = crate::install::autostart();
                self.dirty |= topic::VIEW;
            }
            Act::Claude(to) => {
                let done = if to == Claude::Code { crate::install::claude_setup() } else { crate::install::claude_undo() };
                match &done {
                    Ok(()) if to == Claude::Code => self.say("Claude Code", tr("Connected. The limits appear after its next answer.")),
                    Ok(()) => {}
                    Err(e) => self.say(tr("That did not work"), e),
                }
                if done.is_ok() || to == Claude::Off {
                    self.set(|c| c.ai.claude = to != Claude::Off);
                }
                self.after(Tick::Limits, 0);
                self.st.claude_ready = crate::install::claude_ready();
                self.dirty |= topic::VIEW | topic::LIMITS;
            }
            Act::LookForUpdate => self.look_for_update(),
            Act::Update => {
                if let (Some(r), false) = (self.st.update.newer().cloned(), self.st.update.busy()) {
                    self.st.update.stage = Stage::Fetching(0.0);
                    self.dirty |= topic::UPDATE;
                    crate::update::fetch(&self.link, r, self.run.trial);
                }
            }
            Act::ColorPicker => {
                self.close(false);
                crate::pick::colour(&self.link);
            }
            Act::Quit => self.quit(),
            Act::RestartExplorer => util::thread("explorer", || {
                let mut pids: Vec<u32> = taskbar::explorer_bars().into_iter().map(wins::pid).collect();
                pids.dedup();
                for p in pids {
                    wins::end(p);
                }
                // Windows usually starts it again by itself.
                std::thread::sleep(Duration::from_secs(3));
                if taskbar::explorer_bars().is_empty() {
                    util::run("explorer.exe", "", false);
                }
            }),
        }
    }

    fn windows_of(&self, id: &str, monitor: isize) -> Vec<isize> {
        self.st.windows_on(id, monitor).iter().map(|w| w.hwnd).collect()
    }
    /// A click on an app: start it, bring it forward, put it away, or go to its next window.
    fn app(&mut self, id: &str, at: At) {
        let w = self.windows_of(id, at.monitor);
        // Other callers also use Act::App (e.g. Win+number and notifications).
        if preview_click(at.slot, self.st.cfg.bar.click_shows_windows, w.len()) {
            let panel = What::Windows(id.to_owned());
            if self.is_open(&panel, at.monitor) && !self.soft {
                self.close(true);
            } else {
                self.open(panel, Some(at.monitor), Some(at.from));
            }
            return;
        }
        let front = w.iter().position(|h| *h == self.st.active);
        let away = front.is_some_and(|i| self.st.wins.iter().any(|x| x.hwnd == w[i] && x.minimized));
        let Some(first) = w.first().copied() else {
            return self.launch(id.to_string(), false);
        };
        match front.filter(|_| !away) {
            Some(i) if w.len() == 1 => {
                self.close(false);
                self.poke(id, Poke::Dip);
                wins::minimize(w[i]);
            }
            Some(_) => {
                self.close(false);
                self.poke(id, Poke::Hop(STEP));
                // The one at the very back comes next, so clicking again goes through all of them.
                wins::activate(*w.last().unwrap());
            }
            None => {
                self.close(false);
                self.poke(id, Poke::Hop(STEP));
                wins::activate(first);
            }
        }
    }
    /// A click on something an app said: bring it forward. Unlike a click on its icon, this never puts it away.
    fn show(&mut self, id: &str) {
        // On whatever screen it is.
        let all: Vec<isize> = self.st.wins.iter().filter(|w| self.st.owner.get(&w.hwnd).is_some_and(|o| o == id)).map(|w| w.hwnd).collect();
        let Some(w) = smooth_core::tasks::to_show(&all, self.st.active) else {
            return self.launch(id.to_string(), false);
        };
        self.close(false);
        self.poke(id, Poke::Hop(STEP));
        wins::activate(w);
    }
    fn launch(&mut self, id: String, admin: bool) {
        if !admin && self.st.cfg.search.arke.configured() && id.eq_ignore_ascii_case("Microsoft.Windows.Explorer") {
            return self.act(Act::ArkeHome, self.keyboard());
        }
        self.expect();
        self.close(false);
        self.starts(&id);
        util::thread("launch", move || {
            apps::launch(&id, admin);
        });
    }
    fn timer(&mut self, secs: i64, focus: bool) {
        self.st.timer = Some(Timer { total: secs, ends: Instant::now() + Duration::from_secs(secs.max(1) as u64), paused: None, focus });
        self.cancel(Tick::Second);
        self.dirty |= topic::TIMER;
        if self.panel() == Some(&What::Start) {
            self.close(true);
        }
    }
    fn dismiss(&mut self, id: u32) {
        if id != 0 {
            self.to.notes(notify::Cmd::Remove(id));
            self.st.notes.retain(|n| n.id != id);
        }
        if self.st.toast.as_ref().is_some_and(|t| t.note.id == id) {
            self.st.toast = None;
        }
        self.dirty |= topic::NOTES;
    }
    fn tray_icon(&mut self, i: usize, at: At, c: tray::Click) {
        // Keyboard users can have their pointer on an entirely different monitor.
        if let (Some(t), Some(screen)) = (self.st.tray.get(i).cloned(), self.screen(at.monitor)) {
            let point = |x: f32, y: f32| (screen.m.x + (x * screen.scale).round() as i32, screen.m.y + (y * screen.scale).round() as i32);
            let (x, y) = point(at.x, at.y);
            let ((left, top), (right, bottom)) = (point(at.from.x, at.from.y), point(at.from.right(), at.from.bottom()));
            // Some programs open their menu with the left button too.
            if c == tray::Click::Right || self.shown.panel.is_none() {
                self.begin_tray_menu(screen.input, t.hwnd, tray::owner_pid(&t));
            }
            tray::click(&t, c, x, y, RECT { left, top, right, bottom });
        }
    }
    pub fn copy(&self, t: &str) -> bool {
        // Automatic checks leave the user's clipboard alone.
        if self.run.hands_off {
            return true;
        }
        clipboard::write(self.link_host(), &clipboard::Clip::Text(t.into()))
    }
    fn todos_changed(&mut self) {
        self.unsaved.todos = true;
        self.after(Tick::Save, 500);
        self.dirty |= topic::LISTS;
    }
    fn events_changed(&mut self) {
        self.unsaved.own = true;
        self.after(Tick::Save, 500);
        self.dirty |= topic::AGENDA;
    }

    /// Enter in a field, or the button next to it.
    pub fn submit(&mut self, f: Field) {
        let text = self.st.draft(f).trim().to_string();
        let clear = |a: &mut App| {
            a.st.drafts.insert(f, TextBox::default());
            a.dirty |= topic::EDIT;
        };
        match f {
            Field::Search | Field::Filter | Field::Clips => {}
            Field::Todo | Field::Agenda => {
                let today = self.st.today();
                // On another day's page a day has to be named only to mean a different one.
                let page = if f == Field::Agenda { self.st.day } else { today };
                let Some(e) = quickadd::parse(&text, today, page) else { return };
                let day = e.day;
                match (f, e.minutes) {
                    (Field::Todo, None) => {
                        self.st.todos.push(Todo { text: e.title, done: false, day });
                        self.todos_changed();
                    }
                    (_, m) => {
                        self.st.own.push(OwnEvent { title: e.title, start: day.at(m.unwrap_or(0)) });
                        self.events_changed();
                        if f == Field::Todo {
                            self.st.day = day;
                        }
                    }
                }
                clear(self);
            }
            Field::Timer => {
                if let Some(s) = quickadd::duration(&text) {
                    clear(self);
                    self.set_field(None);
                    self.timer(s, false);
                }
            }
            Field::WifiPassword => {
                if let Some(ssid) = self.st.wifi_ask.take() {
                    let _ = self.to.net.send(net::Cmd::Connect(ssid, Some(self.st.draft(f).to_string())));
                }
                clear(self);
                self.set_field(None);
                self.dirty |= topic::VIEW;
            }
            Field::Town => {
                if let Some(t) = self.st.towns.first().cloned() {
                    clear(self);
                    self.set_field(None);
                    self.set(|c| c.weather.town = Some(t));
                }
            }
            Field::Calendar => {
                let url = text.replacen("webcal://", "https://", 1);
                if url.starts_with("http://") {
                    self.say(tr("Only addresses that start with https:// work"), "");
                } else if url.starts_with("https://") {
                    clear(self);
                    self.set_field(None);
                    self.set(|c| {
                        if !c.feeds.calendars.contains(&url) {
                            c.feeds.calendars.push(url)
                        }
                    });
                }
            }
            Field::Limits => {
                // Explorer copies paths in quotes.
                let from = text.trim().trim_matches('"').to_string();
                if from.starts_with("http://") {
                    self.say(tr("Only addresses that start with https:// work"), "");
                } else if from.starts_with("https://") || std::path::Path::new(&from).is_file() {
                    clear(self);
                    self.set_field(None);
                    self.set(|c| {
                        if !c.ai.sources.contains(&from) {
                            c.ai.sources.push(from)
                        }
                    });
                } else if !from.is_empty() {
                    self.say(tr("There is no such file"), &from);
                }
            }
            Field::Name | Field::Font | Field::Github => self.set_field(None),
        }
    }
    /// Fields that hold a setting take effect when they are left.
    pub fn commit_field(&mut self) {
        let Some(f) = self.st.field else { return };
        let t = self.st.draft(f).trim().to_string();
        match f {
            Field::Name => self.set(|c| c.general.name = t),
            Field::Font => self.set(|c| c.look.font = t),
            Field::Github => {
                // A pasted address of the profile is fine too.
                let name = t.trim_end_matches('/').rsplit(['/', '@']).next().unwrap_or("").to_string();
                self.set(|c| c.feeds.github = name)
            }
            _ => {}
        }
    }

    /// The colour under the pointer, and the click that takes it.
    pub fn picked(&mut self, p: Option<(smooth_core::color::Color, i32, i32, bool)>) {
        self.shown.picker = None;
        self.dirty |= topic::VIEW;
        let Some((c, x, y, taken)) = p else { return };
        let hex = c.hex();
        if taken {
            self.copy(&hex);
            self.keep(StashKind::Text(hex.clone()));
            self.say(tr("Copied"), &hex);
        } else {
            self.cursor_tip(hex, x, y);
        }
    }

    /// To-dos ticked off before today have done their duty.
    pub fn tidy(&mut self) {
        let today = self.st.today();
        self.st.todos.retain(|t| !(t.done && t.day < today));
        let old = self.st.now - 90 * 86400;
        self.st.own.retain(|e| e.start > old);
    }
}

fn preview_click(slot: Slot, enabled: bool, windows: usize) -> bool {
    enabled && windows > 1 && slot == Slot::Bar(Island::Apps)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_grouped_app_icons_open_the_picker() {
        let icon = Slot::Bar(Island::Apps);
        assert!(preview_click(icon, true, 2));
        assert!(!preview_click(icon, false, 3));
        assert!(!preview_click(icon, true, 0));
        assert!(!preview_click(icon, true, 1));
        assert!(!preview_click(Slot::Pop, true, 2));
        assert!(!preview_click(Slot::Bar(Island::Pill), true, 2));
    }
}
