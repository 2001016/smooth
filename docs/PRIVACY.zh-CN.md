# Smooth Privacy 使用与隐私说明

## 怎么确认正在使用隐私版

打开设置，左上角显示 **Smooth Privacy**，在「关于」中能看到「隐私增强版」。命令行运行 `smooth.exe --version` 可看到 `Smooth 0.6.0 (Privacy)`。上游发布的同版本号程序不包含本分支的隐私限制。

从「设置 → 隐私」能看到已关闭的功能、微信消息预览状态和配置目录。更改「微信消息预览」不会开启 Windows 通知中心读取。

## 微信只提醒一次

在「设置 → 通知」打开「在胶囊中显示」和「微信」。托盘图标闪烁检测依赖「设置 → 常规 → 替换任务栏」。开启勿扰或专注计时后，胶囊会保持安静。

- **微信主窗口在后台且会话列表可用。** 可选的「微信消息预览」读取本机微信聊天列表的局部图像，仅在唯一匹配到新未读行时展示头像、会话名和摘要。点击后会重新核对未读行，再尝试进入会话。进入后微信可能将其标为已读。关闭预览后仍保留简短提醒。
- **最小化或关闭到托盘。** Smooth 不再模拟鼠标悬停，不主动请求微信显示未读浮窗。胶囊只显示「微信 · 有新消息，点击查看」。点击才打开微信，不猜测联系人。此时不显示旧版从弹窗取出的头像和未读数字。
- **多路信号。** 微信窗口闪烁、同一托盘图标连续变化和受支持的微信旧式气泡会按进程合并。连续闪烁可能合并多条来信。回到微信或安静约 4 秒后可重新提醒。微信不闪烁、关闭全部提示、客户端布局变化或未读行不在可识别范围内，都可能影响提醒或预览。
- **如果还有横幅。** Smooth 管理托盘时，会为已识别的微信旧式气泡保留图标更新、去掉气泡内容，并将提醒交给胶囊。其他应用的气泡保持原样。微信自身弹窗和 Windows 独立通知横幅由对应程序控制。在「设置 → 通知 → 打开设置」中，若系统列出了微信，可只取消微信的「显示通知横幅」，保留通知中心。若是微信客户端自己的弹窗，在微信设置中查找相应的弹窗选项，保留消息提醒与托盘闪烁。无需全局关掉 Windows 通知。

预览识别沿用 Windows 微信 4.2.1.57 的标准布局。它不访问聊天数据库，不注入微信进程，不保存预览图或上传内容。新配置默认关闭消息预览。旧配置中已开启的「微信消息预览」会保留。「微信托盘预览」始终关闭。共享屏幕前可关闭消息预览以隐藏摘要。

## 项目和应用搜索

按 Win 后输入项目名称、局部名称或拼音首字母。`qystkxm`、`QYSTKXM` 和「云山铜矿」均可匹配「2026-12-5 青云山铜矿项目」。不同目录的同名项目分别展示。按 Ctrl + Tab 切换分类，按 Enter 打开，Ctrl + Enter 可以定位文件或目录。桌面直接保存的便携 EXE 仍可忽略大小写搜索。

项目目录来自配置中的 `[search]`。如需修改，先退出 Smooth，编辑现有的区段，避免重复添加。

```toml
[search]
files = true
project_roots = ['D:\Projects']
```

项目目录扫描只收集本地普通文件夹名称和路径，结果保留在内存中。跳过隐藏、系统、链接、离线及云端占位目录，最多 12 层、30,000 个目录。应用与窗口搜索依赖本地开始菜单、桌面便携程序、固定应用、正在运行的窗口标题和进程路径。通用文件搜索向 Windows 已有索引查询名称。关闭「搜索文件」将同时停用项目目录和文件索引查询。

## 隐私边界

| 项目 | 本分支默认行为 |
| --- | --- |
| 外部请求 | 不检查或下载更新，不请求天气、城市、GitHub 贡献、订阅日历和远程 AI 数据。禁用网页搜索和网址建议。程序的 HTTP 请求在建立连接前直接拒绝，更新程序的 GitHub 命令行后备路径也已禁用。 |
| 账户与使用记录 | 不读取 Windows 显示名、AI 账户和会话记录，不读取最近文件、Windows 通知中心、使用时长、媒体播放信息及麦克风和摄像头使用状态。跳过 Steam 库、历史游戏清单及卸载命令的枚举。 |
| 剪贴板和截图 | 不注册剪贴板监听器，不收集历史、截图和验证码，不接收拖入暂存。保留输入框主动粘贴文字、复制搜索结果路径等操作。Win+V 和 Win+N 交还给系统。 |
| 本地桌面功能 | 保留任务栏、Win 搜索、Alt+Tab、音量、亮度、时钟、壁纸和已启用的资源组件。保留 Wi-Fi 与蓝牙控制，打开对应列表时才请求附近网络或已配对设备。保留本地待办、计时和自建日程。 |
| 范围限制 | 这些限制适用于本构建内的 Smooth 功能，不是系统级断网。Windows 服务、微信、浏览器、由用户打开的应用，以及网络或云端文件的系统处理仍遵循各自设置。 |

## 迁移和回退

1. 旧版退出后再启动本分支程序。默认新目录为 `%LOCALAPPDATA%\Smooth\Privacy`。设置了 `SMOOTH_HOME` 时，目录为该路径下的 `Privacy`。两个版本共享同一基础目录的单实例保护。
2. 隐私配置不存在时，程序只从旧版的 `config.toml` 导入设置，保留外观、快捷键、项目目录和微信选项，清除订阅地址、AI 账户及不再使用的功能开关。旧文件不移动，不删除。旧版剪贴板、时长、订阅缓存、待办和自建日程不复制。此前的数据仍在原目录内。
3. 只想初始化配置时，运行 `smooth.exe --init-privacy`。这不会接管任务栏，也不会启动微信预览。已有的隐私配置不会被重新导入。旧配置被锁定或编码无效时，原件保持不变，隐私模式仍生效。恢复文件后可重试。
4. 运行 `smooth.exe --try` 可以在原任务栏旁预览，不接管快捷键和托盘。托盘闪烁与气泡转交需在正常模式下验证。运行 `smooth.exe --quit` 退出。回退时先退出隐私版，再运行保留的旧版。旧版会使用原配置及其联网和历史记录偏好。

## 构建与检查

在 Windows 环境中使用 Rust 工具链和项目锁文件。

```powershell
cargo build --release --locked -p smooth-shell --features privacy
cargo test --workspace --locked
cargo clippy --workspace --all-targets --locked -- -D warnings
.\target\release\smooth.exe --version
.\target\release\smooth.exe --render settings-privacy privacy.png zh-cn
.\target\release\smooth.exe --render settings-alerts alerts.png zh-cn
.\target\release\smooth.exe --render pill-wechat wechat.png zh-cn
.\target\release\smooth.exe --render projects projects.png zh-cn
```

默认功能包含 `privacy`。`--no-default-features` 用于检查兼容构建，会恢复普通功能，不能用于交付隐私版。分享自编译文件前可用 Rust 的 `--remap-path-prefix` 清除调试和报错位置中的本机用户路径。示例图使用模拟数据，不能代替微信真实来信验收。

## 代码入口

- [配置和功能限制](../crates/shell/src/privacy.rs)与[配置清理](../crates/core/src/config.rs)
- [HTTP 请求控制](../crates/platform/src/web.rs)与[后台任务](../crates/shell/src/jobs.rs)
- [托盘通知转交](../crates/platform/src/tray.rs)、[微信信号合并](../crates/core/src/wechat.rs)与[本机微信预览](../crates/platform/src/wechat.rs)
- [搜索排序](../crates/shell/src/search.rs)与[本地项目目录](../crates/platform/src/files/projects.rs)
