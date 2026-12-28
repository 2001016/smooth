<p align="center"><img src="docs/images/banner.webp" width="100%" alt="The bar over three wallpapers: its glass takes their colours while the pill shows music, a message and the volume"></p>
<h1 align="center">Smooth</h1>
<p align="center">A shell for Windows 11: a floating bar of glass islands, and one pill that grows into whatever you need.</p>
<p align="center"><a href="https://github.com/fursonek/smooth/releases/latest">Download</a> · <a href="https://discord.gg/ypYdthMUR6">Discord</a> · <a href="CHANGELOG.md">What is new</a></p>

## Smooth 超级搜索 · Windows 11 x64

按 **Ctrl + F** 或双击平时显示的胶囊打开双栏文件搜索。微信消息、验证码和截图保留各自的操作。按 Win 仍打开原来的开始菜单。在「设置 → 开始和搜索」中开启「搜索文件」和「超级搜索」。Smooth 运行时也可执行 `smooth.exe --super-search`。

**修改全局快捷键**　点击搜索框右上角的「快捷键」，或打开「设置 → 开始和搜索 → 超级搜索快捷键 → 修改」。直接按下新组合键，点「保存快捷键」立即应用。支持 Ctrl 或 Alt 搭配字母、数字、空格或 F1–F11，可叠加 Shift。也可选择「关闭快捷键」后保存，保留双击胶囊入口。

默认的 Ctrl + F 会优先打开超级搜索，影响浏览器和 Office 的页内查找。若 Windows 已将 Ctrl + F 分配给其他程序，Smooth 会使用已有的键盘处理逻辑响应此组合键。想保留页内查找可改为 Ctrl + Shift + F 或 Alt + 空格。配置保存在 `[search]` 下的 `super_shortcut`，空字符串表示关闭。

| 操作 | 用法 |
| --- | --- |
| 查找 | 输入文件名、2 至 12 个连续拼音首字母（如 `tkcbcs` 匹配“铜矿成本测算”），或 Everything 原生表达式（如 `ext:xlsx 铜矿`、`size:>10mb`）。高级语法和拼音检索需要 Everything 桌面端及就绪的索引，无法连接时回退到 Windows 文件名搜索。 |
| 筛选与排序 | 点击文件、文件夹、Excel、Word、PDF 或图片。排序可选相关度、修改时间、大小和名称。每次显示 100 条，可增至 500 条。 |
| 预览 | 单击或上下键选中，Tab 放大或还原，PageUp / PageDown 翻 PDF 或切换工作表。DOCX 预览正文，XLSX 显示最多 32 行 × 12 列的已保存值，未重算公式。Office、图片和 PDF 单文件预览上限 32 MB。旧版 DOC 和 XLS 可用关联软件打开。 |
| 使用文件 | 双击或 Enter 打开，Ctrl + Enter 定位，Ctrl + C 在未选中文字时复制路径。拖到支持文件的目标窗口可复制文件。程序、脚本和未列入支持范围的文件只定位。 |
| 首页 | Ctrl + P 切换置顶。空查询合并置顶、常用和最近项目。关闭「显示最近文件」只显示置顶，不再新增使用记录。清除使用记录会保留置顶和 Windows 自身的最近项目。 |

程序通过本机管道连接搜索界面。搜索模块不把查询和文档内容写进历史。置顶路径、最近打开的路径与次数保存在 `%LOCALAPPDATA%\Smooth\supersearch.json`。预览不启动 Office，不执行宏，跳过远程链接和云端占位文件。

在 Windows 11 x64 上用 `cargo build --release --locked -p smooth-shell` 编译。构建脚本使用系统 .NET Framework 4.8 的 C# 编译器和 Windows 元数据。**发行时把 `smooth.exe` 和 `Smooth.Search.exe` 放在同一目录**，启动前者。后者由 Smooth 按需调用。上游自动更新可能替换此分支的功能。

## 微信增强版 · 办公功能

此分支保留微信胶囊，另外集成下列社区改动。上方 Download 和应用内的上游更新仍指向原版。请保留当前分支编译的程序，以便在安装原版后切回。

| 功能 | 用法 | 原始贡献 |
| --- | --- | --- |
| 拼音搜索 | 在开始菜单或 Alt+Tab 中用 `wx`、`weixin` 搜索微信，也可以用首字母或混合拼音筛选中文窗口标题。 | [HappyOwl-Wen · #745](https://github.com/fursonek/smooth/pull/745) |
| 多窗口点选 | 在「设置 → 任务栏 → 应用」开启「单击显示应用的窗口」。单击有多个窗口的图标即可选择预览，再点收起。单窗口、通知和 Win+数字 保持原来的行为。 | [fernan-gonzalez · #1287](https://github.com/fursonek/smooth/pull/1287) |
| 拖动胶囊 | 关闭展开的面板，按住胶囊左右拖过其他组件的中心即可调整顺序。截图显示期间优先拖出图片。 | [MrCrafter32 · #1119](https://github.com/fursonek/smooth/pull/1119) |
| Everything 文件搜索 | 开启「搜索文件」后，优先通过本机 IPC 查询已就绪的 Everything 1.4.1+ 桌面端。仅运行索引服务时会改用 Windows 搜索。有效的空结果不会重复查询。 | [damian5602 · #462](https://github.com/fursonek/smooth/pull/462) |

配置文件中对应的开关为 `[bar]` 下的 `click_shows_windows = true` 及 `[search]` 下的 `files = true`、`super_search = true`。开始菜单的拼音匹配用于应用和窗口标题，文件首字母搜索请用超级搜索。多窗口点选默认关闭，可按需启用。

## 微信胶囊提醒

本分支在 Smooth 0.6.0 上增加了 Windows 微信提醒。上方 Download 链接指向原版。要体验本分支，请在 Windows 上运行 `cargo build --release --locked -p smooth-shell`，退出旧版后打开 `target\release\smooth.exe`。

- 在 **设置 → 通知** 中开启「在胶囊中显示」和「微信」。微信开关默认开启，也可在配置文件的 `[alerts]` 下设置 `wechat = false` 关闭补充提醒。Windows 原生通知仍沿用原有设置。
- 让微信退到后台，收到一条非免打扰消息时观察胶囊。Smooth 监听 `Weixin.exe` 和 `WeChat.exe` 的窗口闪烁或托盘图标连续变化。托盘检测需要 Smooth 接管任务栏，预览模式 `--try` 不接管托盘。
- 点击带头像的胶囊，Smooth 会尝试选中对应的未读会话。持续闪烁合并为一次提醒，勿扰和专注期间保持安静。如果微信既不发系统通知，也不闪烁，胶囊就收不到信号。

### 可选的头像、昵称和消息预览

在 **设置 → 通知** 中分别开启下面两个选项。它们默认关闭，适配 Windows 微信 4.2.1.57 的标准布局。预览可能被旁人或屏幕共享看到，演示前可关闭。

| 微信的状态 | 开关及对应的 `[alerts]` 配置 | 胶囊内容 |
| --- | --- | --- |
| 停在「聊天」页，窗口可被其他应用盖住 | 微信消息预览 · `wechat_preview = true` | 头像、会话名和列表第二行摘要 |
| 最小化或关闭到托盘 | 微信托盘预览 · `wechat_tray_preview = true` | 头像、会话名和微信原来的红色未读数字角标 |

- **聊天列表**。在窗口出现及离开微信时记录未读行的特征。微信闪烁时，只有列表可见范围内恰好一条带数字角标的会话更新才显示详情。私聊显示对方昵称或备注，群聊沿用群头像、群名及微信给出的发言人摘要。长消息、图片及语音以列表实际显示为准。
- **最小化和托盘**。需要 Smooth 接管任务栏。每轮闪烁只请求一次微信自己的托盘悬停提示。微信浮窗可能在鼠标附近短暂出现，Smooth 不移动鼠标、不点击、不恢复主窗口。该浮窗没有消息正文，不能据此显示正文。只有新出现且可确认是单个会话的提示才会显示头像和数字，不会使用上一次隐藏的提示或旧消息。
- **计时**。有可用来源时最多等待约 0.5 秒，优先直接显示详情。没有可用来源、遇到多个会话或无法识别时，只显示一次「微信 · 有新消息，点击查看」。迟到的预览不会替换它或重置时长。持续闪烁期间的多条消息可能合并。

### 点胶囊打开会话

只有点下带头像的胶囊后，Smooth 才会调出对应的微信主窗口，并在当前可见的未读列表中核对头像和昵称。私聊进入对方的会话，群聊进入消息所在的群。进入聊天后，微信可能将消息标为已读。

即使新消息改变了列表顺序，Smooth 也会重新查找。它最多等待 0.9 秒，连续两次找到同一个唯一匹配的未读行才会选中。不移动系统鼠标，不操作搜索框或输入框。若是普通提醒、列表已滚出可见范围、消息已读或无法唯一匹配，Smooth 只调出微信。若你已切走或提醒过期，则取消点选。

识别依据是微信显示的头像和昵称图像，不涉及账号 ID。相同头像、截短的昵称、非标准布局和客户端改版都可能影响匹配。所有图像处理都在本机内存中进行。Smooth 不读取微信聊天数据库、不修改微信进程、不保存截图、不上传内容，也不把补充预览加入通知历史。Windows 原生通知由原有通知功能处理。

可通过 `smooth.exe --render pill-wechat preview.png zh-cn` 预览样式。实际收信时请分别测试最小化窗口和缩到托盘两种状态。

![Dark theme: quick settings, home panel and Start above the bar](docs/images/dark.jpg)

Smooth takes the place of the taskbar, the Start menu, Alt+Tab and the quick settings. It is one native program
written in Rust, drawn by the compositor that Windows itself uses. No browser engine, no background service, no account.

> **State: 0.6, early.** It runs, and it is careful with your taskbar, but it is young, so expect
> rough edges. `smooth --try` starts it next to the normal taskbar and changes nothing.

<p align="center"><a href="https://discord.gg/ypYdthMUR6"><img src="docs/images/discord.webp" width="100%" alt="Join us on Discord: get help, show your desktop, talk to the people who build it"></a></p>

## What it does

**The bar** has one island per thing: apps, date and weather, memory, processor, disks, network, AI plan limits, GitHub
activity, screen time, wallpaper. Drag islands, including the pill, or individual app icons to reorder them. Icons grow under the pointer, windows show live
previews that can be dragged to where the window should go, a program that wants you turns amber. It appears on every
screen, at the bottom or at the top, and always in the middle, whatever is on it. It can hide by itself, always or only
while a window reaches it: touch the edge of the screen and it comes out from under the pointer, spreading to both
sides.

Hover over a player on the bar to play, pause or skip tracks from its window preview. Smooth shows the controls the
player offers to Windows when it can match the app to a single media session. Turn off *Settings → Home panel → Music*
to hide these controls.

**It answers to the touch.** Icons give way when pressed and hop when they open something, until its window is there. Buttons
light up from the point of the click, islands rise to meet the pointer. There is a calm style without the bounces, and
three speeds.

**The pill** in the middle shows what matters now: the music with a live sound wave, a running timer, the next event, a
notification, a volume change, a microphone or camera in use, a login code to copy. Click it and it becomes the home panel:

- player with seeking, timer and focus mode;
- stash: the last things you copied, and files you dropped on the pill, ready to be dragged out again into any program;
- to-do list, notifications, calendar. “Dentist at 3 pm tomorrow” is enough to add an event.

**What you copied** opens with <kbd>Win</kbd>+<kbd>V</kbd>: texts, links, colours, files, and pictures you can actually see.
Type to search, arrows to choose, and <kbd>Enter</kbd> puts it right where you were typing. What you use often can be kept for good.

**A screenshot** flies into the pill and waits there for a few seconds. Drag it straight into a chat or a folder, or point at it for a
closer look and draw on it. If you do nothing, it goes away by itself, and is in the list if you need it later.

![The clipboard list and a screenshot in the pill](docs/images/clipboard.jpg)

**Start and search** open with the Windows key: apps, Steam games, settings, files, sums, a few words with a meaning
of their own (`timer 10`, `yt lo-fi`, `gh rust`), and the web. A right click on an app pins it, runs it as administrator, shows where
its file is, or uninstalls it.

For files and folders, Smooth uses [Everything](https://www.voidtools.com/) 1.4.1 or later when its desktop app is running
and its index is ready. Smooth checks the unnamed instance first, then the default Everything 1.5a instance, through
local IPC. If neither index is available, Smooth uses the Windows index.
Turn off *Settings → Start and search → Find files* to disable both.

**Alt+Tab** shows live windows. Type to filter, press a number to jump, Delete to close.

**AI plan limits** of all your accounts are one small mark on the bar, a ring for each that empties as the plan is used,
quiet until little is left. A click shows how much of every limit is left, when it starts over, and whether it will last at
this pace. The numbers come from what other programs keep on your computer: [T3 Code](https://github.com/pingdotgg/t3code)
(every account you use in it), the Claude app, Claude Code, Codex, or [any file or address of your own](#limits-from-anywhere).

**Agents.** If you let several of them work in T3 Code, the pill can tell you when one is done, has a question or needs your
permission, and a click opens that thread. Off until you switch it on under *Notifications*.

**Quick settings** hold Wi-Fi, Bluetooth, sound output, a volume for every app, brightness (external monitors too), power
mode, colour picker, night light, and the icons other programs keep in the notification area.

![Light theme: weather, home panel and Start](docs/images/light.jpg)

Colours follow the wallpaper. There is a dark and a light theme, keyboard control everywhere, names and values for screen readers,
and no movement when Windows is told to show no animations.

**Languages:** English, Čeština, Deutsch, Español, Français, Italiano, Magyar, Polski, Português, Tiếng Việt, Türkçe, Русский, 日本語,
简体中文, 繁體中文 and 한국어. Smooth follows the display language of Windows, or the one you choose under *Settings → General*. A better word
or another language is [a small change](CONTRIBUTING.md#languages).

| Keys | |
|---|---|
| <kbd>Win</kbd> or <kbd>Ctrl</kbd>+<kbd>Esc</kbd> | Start and search |
| <kbd>Win</kbd>+<kbd>1</kbd>…<kbd>9</kbd> | that app on the bar; with <kbd>Shift</kbd> a new window |
| <kbd>Win</kbd>+<kbd>A</kbd> | quick settings |
| <kbd>Win</kbd>+<kbd>N</kbd> | notifications in the home panel |
| <kbd>Win</kbd>+<kbd>Ctrl</kbd>+<kbd>V</kbd> | volume of each app, and where the sound goes |
| <kbd>Win</kbd>+<kbd>B</kbd> | focus the first notification-area icon in quick settings. Use the arrows to choose one and <kbd>Shift</kbd>+<kbd>F10</kbd> or the Menu key to open its menu |
| <kbd>Win</kbd>+<kbd>V</kbd> | what you copied; <kbd>Ctrl</kbd>+<kbd>Enter</kbd> copies it without pasting, <kbd>Ctrl</kbd>+<kbd>P</kbd> keeps it, <kbd>Ctrl</kbd>+<kbd>Tab</kbd> shows only pictures, texts or files |
| <kbd>Alt</kbd>+<kbd>Tab</kbd> | windows |
| middle click on an app | new window by default. Turn on *Settings → Bar → Apps → Middle-click to close an app* to close all its windows instead |
| drag a window's preview | move the window there, also to another screen; <kbd>Esc</kbd> puts it back |
| right click | menu; <kbd>Shift</kbd>+right click on a notification-area icon to pin it, unpin it or end its program |

Each of these can be handed back to Windows in the settings.

Turn on *Settings → Bar → Floating panels* to open Start, search, quick settings and other panels above the bar without moving its icons.
If the bar is at the top, panels open below it. Turn the switch off to let the islands expand again.

To show the bar on the main monitor alone, turn off *Settings → Bar → On every screen*. With a bar on every screen, *Open apps* below it chooses
whether each shows all open apps or only those with a window on that screen.

Turn on *Settings → Bar → Islands → Show desktop* for a button in the corner that works like <kbd>Win</kbd>+<kbd>D</kbd>.
Click it to show the desktop and click again to bring your windows back. Drag it along the bar to move it.

To keep a notification-area icon on the bar, open quick settings and choose *Pin icons* beside *In the background*.
You can also use *Settings → Bar → Tray icons*. Pinned icons appear together while their apps are running.
Drag the group to move it. When space runs out, select the count to see the rest in quick settings.

## Your taskbar always comes back

Replacing a part of the system is only acceptable if it can never leave you without one.

- What the taskbar was like is written down **before** it is hidden.
- A second, tiny process waits for the first. When Smooth quits, crashes or is killed, even together with its process tree, that one
  puts the taskbar back. After a crash it also starts Smooth again, unless it had been running for less than a minute.
- No system file is touched, nothing is injected into other programs, no administrator rights are needed.
- If all else fails: `smooth --restore`.

## Getting it

Download `smooth.exe` from the [latest release](https://github.com/fursonek/smooth/releases/latest). It is one file:

```
smooth.exe --try        beside the Windows taskbar, no keys taken
smooth.exe              the real thing
smooth.exe --install    copies it to your programs, with a shortcut
```

The file is not signed, so Windows may warn about it the first time. To build it yourself, get [Rust](https://rustup.rs) and the
Visual Studio C++ build tools, and run `cargo build --release`; the program is then in `target\release`.

`--quit` ends it, and `--uninstall` (or *Installed apps* in Windows) removes it, with everything it added elsewhere. Settings, to-dos and the rest live in
`%LOCALAPPDATA%\Smooth`; `config.toml` can be edited by hand. They are only deleted if you say so.

Needs Windows 11 on x64. So far it has run on one build of Windows, 26300.

**Updates** come from inside. When there is a new version, the pill says so; a click shows what is new, and *Update now* brings
it. Smooth is back within a second or two, with the timer still running. If the new version does not start, the old one takes its place
again. Nothing is installed without that click, and *Settings → About* has a switch to stop looking.

## What it costs

Release build, Ryzen 7 9800X3D, Radeon RX 7900 XTX, Windows 11 build 26300, December 2026:

| | |
|---|---|
| Program file | 4.2 MB, nothing beside it |
| From starting it to seeing the bar | 120–150 ms |
| Private memory, one 1080p screen | 25 MB; 36 MB after Start has shown its apps |
| Private memory, three screens | 37 MB |
| Processor while nothing is touched | 0.4–0.9 % of one core (of sixteen), with the memory, processor and disk islands on |
| The guard process | under 1 MB |

The interface sleeps between events, and the compositor moves things at the refresh rate of each screen without it. Processor
time at rest comes from reading the load for the islands every two seconds, and from the sound wave while music plays.

## Privacy

There is no telemetry and no account. One thing is on from the start, and can be switched off under *Settings → About*: a few times a
day Smooth asks GitHub whether there is a new version. GitHub sees what it sees of every visitor, an address and the name of the program. Everything
else talks to the network only once you switch it on:

| | |
|---|---|
| New versions | nothing about you or your computer, to [GitHub](https://github.com/fursonek/smooth/releases) |
| Weather | what you type to find your town, then its coordinates, to [Open-Meteo](https://open-meteo.com) |
| GitHub activity | your public contributions page, once you enter a user name |
| Calendars | the `.ics` addresses you add |
| AI plan limits | the `https://` addresses you add, if any |

Login codes are found by looking at notifications on your computer, stay there, and are never written to the disk unless you
pin one. The clipboard list, pictures included, is a folder on your computer and nothing else. It can be switched off, and
leaves out what password managers mark as private. AI plan limits come from files T3 Code, the Claude app and Codex keep on
your computer and from the status line of Claude Code, which you can connect and disconnect in the settings; Smooth never
signs in anywhere for them. The pictures of people in notifications come from the list of notifications Windows keeps, which
is only read while the home panel, the pill or login codes need it.

## Limits from anywhere

*Settings → AI limits → Something else* takes the path of a JSON file or an `https://` address. Whatever can write this
can put a limit on the bar:

```json
{
  "name": "Budget",
  "windows": [{ "label": "Tokens", "used": 40, "of": 200, "resets_at": "2027-02-01", "minutes": 43200 }]
}
```

`used` is a percentage unless there is an `of`. `resets_at` is a date or Unix seconds, `minutes` is how long the limit runs; both
may be left out. For several accounts, give a list of these, or `{"accounts": [...]}`. The file is read again every few minutes.

## Known limits

- Virtual desktops and Win+Tab stay with Windows.
- Night light and casting have no public interface, so those tiles open the page Windows has for them.
- While a program that runs as administrator is in front, Windows keeps its keys from normal programs, so the Windows key and
  Alt+Tab behave as usual there.
- Some parts have only been tested with made-up data, because the computer they were written on does not have the hardware:
  battery, laptop brightness, joining a Wi-Fi network.
- Not tried at all: touch screens, input method editors, games in exclusive full screen, ARM64.

## The code

| | |
|---|---|
| [`crates/motion`](crates/motion) | springs that can be interrupted at any moment |
| [`crates/shapes`](crates/shapes) | colours, palettes from a wallpaper, rectangles |
| [`crates/compose`](crates/compose) | glass, shadows, text and springs on the Windows compositor |
| [`crates/core`](crates/core) | everything decided without asking Windows; fully unit-tested |
| [`crates/platform`](crates/platform) | windows, sound, media, notifications, network, taskbar |
| [`crates/shell`](crates/shell) | the program |

[docs/DESIGN.md](docs/DESIGN.md) explains how it works and why. [CONTRIBUTING.md](CONTRIBUTING.md) says how to change it.
The film and the banner above are code too: see [`film`](film).

## Licence

The program is free software under the [GNU GPL, version 3](LICENSE). `motion`, `shapes` and `compose` can be used in anything, under
MIT or Apache 2.0. Weather data by [Open-Meteo](https://open-meteo.com), CC BY 4.0.

Smooth is an independent project, not affiliated with or endorsed by Microsoft. Windows is a trademark of Microsoft.
