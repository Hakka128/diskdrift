# DiskDrift 使用手册

普通磁盘分析工具告诉你现在什么最大；DiskDrift 记录目录大小随时间的变化，告诉你什么变大了。

> v0.2.1 · Windows x86_64
> [English README](../README.md)

DiskDrift 有两种用法：

- **桌面应用**：有窗口，点几下就能用，还可以按时自动拍快照。大多数人用这个就够了。
- **命令行工具** `diskdrift.exe`：在 PowerShell 里运行，适合写脚本。

两者用同一个数据库，用哪个拍的快照，另一个都能看到。

## 桌面应用

概览页的样子（示例数据）：

![DiskDrift 桌面应用的概览页：C:\Users\you 过去 7 天里变大和变小的目录，以及每次快照的变化柱状图](images/desktop-overview.png)

### 安装

1. 打开[发布页](https://github.com/Hakka128/diskdrift/releases/latest)，下载 `DiskDrift_0.2.1_x64-setup.exe`。
2. 双击运行。安装包没有代码签名，Windows 可能提示“Windows 已保护你的电脑”：点“更多信息”，再点“仍要运行”。
3. 按提示装完。它只给当前用户安装，不需要管理员权限。

想确认下载的文件完好，可以在 PowerShell 里算它的 SHA-256，和旁边 `DiskDrift_0.2.1_x64-setup.sha256` 里的值比对：

```powershell
Get-FileHash .\DiskDrift_0.2.1_x64-setup.exe
```

### 第一次打开

还没有快照时，应用会带你拍第一张：

1. 选要追踪的目录：“我的用户文件夹”（推荐，文档、下载、桌面和各个程序的数据都在这里）、“整个 C 盘”（最全面，第一次扫描会久一些）或“其他目录”。
2. 点“拍第一张快照”。扫描期间可以照常用电脑，也可以点“取消”。
3. 拍好后可以勾选“每天自动拍一张”（默认不勾，以后可以在设置里改），然后点“进入概览”。

有了两张快照才能比较变化。没开自动快照的话，过一段时间回来点“立即快照”再拍一张。

### 磁盘

左边栏有五页：磁盘、概览、目录下钻、快照、设置。磁盘页列出这台电脑上的每个盘：

- 最上面是最快会满的那个盘：按最近 7 天、30 天或 90 天的速度，估计还有多少天会满，旁边是剩余空间的曲线，虚线是按同样速度往后推的样子。快照要拍过几次才估计得出来。
- 一条横条把这个盘分成三段：追踪的目录、没有追踪的部分、剩余空间。“追踪整个 C 盘”会给整个盘拍一张快照，查清没追踪的部分装了什么。
- 每个盘一张卡片：用了多少、还剩多少、这段时间剩余空间少了多少。以前追踪过、现在没插上的盘（比如移动硬盘）显示为“未连接”，以及上次连接的日期。
- 最下面是追踪的目录：现在多大、7 天变化、占所在盘的比例。点目录名进入它的概览。

网络映射盘暂时不列出来。

### 概览

概览列出一段时间里哪些目录变大了、哪些变小了。

- 时间范围可以选“24 小时”“7 天”“30 天”，或者选“自选两个快照”，到快照页勾选两张来比。
- 追踪了不止一个目录时，可以切换要看哪一个。
- “立即快照”马上拍一张，扫描期间可以取消。
- “变大的目录”和“变小的目录”两张表列出每个目录之前和现在的大小，以及变化量。点一个目录，就进入目录下钻。

### 目录下钻

一层一层往下看，找出是哪个子目录在变。

- 柱状图是这个目录每次快照时的大小，表格是它的各个子目录的变化。
- 点子目录继续往下看。“直接放在这个目录里的文件”这一行，是不在任何子目录里的那些文件的合计。
- “在资源管理器中打开”会打开这个目录。

### 快照

- 列出当前目录的全部快照，每张都有时间、总大小和比上一次多了或少了多少。
- 勾选两张后点“对比”，概览和目录下钻就改成比较这两张。
- 清理快照：设好三个天数（多少天以内的全部保留；多少天以内每天留一个；多少天以内每周留一个），先在“清理预览”里看哪些会清理、哪些保留，再点“确定清理”。追踪了多个目录时，所有目录一起清理。只删除 DiskDrift 自己的快照记录，不会动你的文件；删掉的快照不能恢复。
- 清理后数据库文件不会自己变小，点“压缩数据库”才会释放空间。压缩时要临时多占一份和数据库差不多大的磁盘空间，压缩期间不能拍快照。

### 设置

- **追踪的目录**：每个目录拍了几张、上次是什么时候。“添加目录”追踪一个新目录。每个目录有一个“自动拍”开关，关掉后自动快照会跳过它。
- **自动快照**：打开“自动拍快照”，再选每天或每周（每周在周一拍）和几点拍（默认 09:00）。快照由 Windows 的任务计划按时启动程序来拍，拍完就退出，不需要应用一直开着；到点时电脑没开机，开机后会补拍。关掉开关，任务计划里的这一项也会删掉。
- **托盘**：“关掉窗口后留在托盘”打开后，点关闭按钮只是把窗口收进托盘，托盘菜单里可以打开窗口或立即快照；“开机时启动到托盘”让应用开机时在托盘里启动，不弹出窗口。两项默认都是关的。托盘只是一个入口，不负责定时拍快照。
- **数据**：显示数据保存在哪个文件夹、数据库现在多大。“打开这个文件夹”在资源管理器里打开它。

### 升级和卸载

- 升级：直接运行新版本的安装包。安装程序发现已经装过时，会让你在“安装前卸载”和“请勿卸载”之间选，选“请勿卸载”。选了“安装前卸载”，自动快照和开机启动会被关掉，装完要到设置页重新打开。两种选法都不影响快照数据。
- 卸载：在 Windows 的“设置 → 应用 → 已安装的应用”里卸载 DiskDrift。卸载会删除程序、快捷方式、开机启动项和自动快照的计划任务，快照数据库会留下（命令行工具也用它）。卸载程序里“删除应用程序数据”的勾选只清理界面缓存，不删快照。要连快照一起删，卸载前先在设置页记下数据文件夹的位置，卸载后把它删掉。

### 从源码运行

```powershell
cargo run -p diskdrift-desktop
```

怎么构建安装包、代码怎么组织，见 [`desktop/README.md`](../desktop/README.md)（英文）。

## 命令行工具

### 快速开始

```powershell
.\diskdrift.exe snapshot D:\projects

# 过一段时间，目录里有了变化
.\diskdrift.exe snapshot D:\projects

.\diskdrift.exe diff
.\diskdrift.exe top
```

至少两个快照才能比较变化。先拍一张，隔一段时间再拍一张。

### 安装

从 [DiskDrift Releases](https://github.com/Hakka128/diskdrift/releases) 下载 Windows 压缩包：

```
diskdrift-v0.2.1-x86_64-pc-windows-msvc.zip
```

解压到任意目录，在该目录打开 PowerShell（`Shift` + 右键 → "在终端中打开"）：

```powershell
.\diskdrift.exe --version
.\diskdrift.exe --help
```

命令行程序没有界面，双击只会闪一下窗口就关闭，请在终端里运行。

### 数据目录

数据保存在本地数据库，默认在：

```
%APPDATA%\diskdrift\diskdrift.db
```

桌面应用默认也用这个数据库。需要换位置时，用 `--data-dir` 或环境变量 `DISKDRIFT_DATA_DIR`：

```powershell
.\diskdrift.exe --data-dir D:\disk-data status
$env:DISKDRIFT_DATA_DIR = "D:\disk-data"
.\diskdrift.exe status
```

### snapshot

记录一个目录的大小：

```powershell
.\diskdrift.exe snapshot D:\projects
```

### status

```powershell
.\diskdrift.exe status
```

显示数据目录、数据库大小、快照数量等。

### diff

比较两次快照，把变化归到顶层目录：

```powershell
.\diskdrift.exe diff
.\diskdrift.exe diff --since 7d
.\diskdrift.exe diff --from 1 --to 2
```

默认比较最近两次快照。`--since` 按时间回溯，例如 `7d`（也支持 `30m`、`24h`、`4w`）。`--from/--to` 用快照 ID。同时跟踪多个目录时，diff 只看最近一次快照所在的根目录；那个根目录只有一个快照时会报错，对同一个目录再拍一次就好。

### top

```powershell
.\diskdrift.exe top
.\diskdrift.exe top --since 7d
.\diskdrift.exe top --shrink
```

按变化量列出目录，`--shrink` 反过来按释放的空间排序。

### inspect

```powershell
.\diskdrift.exe inspect D:\projects\app
```

diff 只到顶层；想看某个目录内部时用这个，它列出该目录直接子目录的变化。

### history

```powershell
.\diskdrift.exe history
.\diskdrift.exe history D:\projects\app
```

显示某个目录历次快照的大小趋势。

### prune

```powershell
.\diskdrift.exe prune
.\diskdrift.exe prune --apply
```

清理 DiskDrift 自己的历史快照。默认只预览，加 `--apply` 才实际删除。只删快照记录，不碰你的文件。

### compact

```powershell
.\diskdrift.exe compact
```

删除快照后数据库文件不一定变小，用这个手动压缩。如果之前用过 0.1.0 的候选版（rc）或更早的源码构建，升级后也建议跑一次：正式版第一次打开旧数据库时会自动转换格式，转换后文件会暂时变大，压缩后才会变小。

完整参数看 `.\diskdrift.exe <命令> --help`。

### 命令速查

```powershell
.\diskdrift.exe snapshot D:\projects
.\diskdrift.exe status
.\diskdrift.exe diff
.\diskdrift.exe diff --since 7d
.\diskdrift.exe top
.\diskdrift.exe top --shrink
.\diskdrift.exe inspect D:\projects\app
.\diskdrift.exe history
.\diskdrift.exe prune
.\diskdrift.exe prune --apply
.\diskdrift.exe compact
```

## 扫描行为

- 记录的是目录级别的大小信息，不读取文件内容。
- 符号链接不跟随、不计入。
- Windows 联结（junction）不跟随、不计入。
- 权限不足或文件消失的条目会被跳过，不会中断整个扫描。
- 大小是逻辑大小（apparent byte），与磁盘实际占用可能略有差别。
- 被多次硬链接的文件会在每个目录里各计一次。

## 常见问题

问：双击 exe 一闪就没了？
答：那是命令行程序 `diskdrift.exe`，要在 PowerShell 里运行。想要窗口，请装桌面应用。

问：安装时 Windows 提示“Windows 已保护你的电脑”？
答：安装包没有代码签名，所以会有这个提示。点“更多信息”，再点“仍要运行”。

问：为什么比不出变化？
答：要比较的目录至少要有两个快照。再拍一次，或者打开自动快照。

问：桌面应用和命令行工具的快照通用吗？
答：通用，两者默认用同一个数据库。

问：会删我的文件吗？
答：不会。清理和 prune 只删 DiskDrift 自己的快照记录。

问：会联网或在后台运行吗？
答：不联网。命令行工具只在你运行时工作。桌面应用默认也不在后台运行：打开自动快照后，Windows 的任务计划会按时启动它拍一张快照，拍完就退出；打开托盘后，关掉窗口它会留在托盘里。这两项都要你自己打开。设置页“关于”里的链接会在浏览器里打开项目主页，这是应用唯一会打开网页的地方。
