// 中文页面。{{name}} 由 build.mjs 填入（版本信息、链接）；可以写 HTML。
// 标题里的 <span> 是不能拆开的词组：换行只发生在两个 <span> 之间。

export default {
  meta_title: 'DiskDrift：看清磁盘是被谁、在哪天占满的',
  meta_description:
    '免费开源的 Windows 应用：每天记录目录大小，告诉你哪个目录变大了、从哪天开始、磁盘大约哪天会满。数据只留在你的电脑上。',
  skip: '跳到正文',

  nav_label: '本页内容',
  nav_shows: '能看到什么',
  nav_how: '工作方式',
  nav_cli: '命令行',
  nav_faq: '常见问题',
  nav_download: '下载',

  hero_title: '看清磁盘是被谁、<br>在哪天占满的',
  hero_lede:
    '普通的磁盘分析工具只能告诉你现在什么最大。DiskDrift 每天记下每个目录的大小，等磁盘快满的时候，你能看到是哪个目录变大了，又是从哪天开始的。',
  hero_download: '下载 Windows 版',
  hero_source: '在 GitHub 上看源码',
  hero_note: '{{version}} 版，{{installerSize}}，适用于 64 位 Windows。免费，开源。',
  hero_caption: '这是应用的概览页，用的是示例数据。点一下 24 小时、7 天、30 天试试。',

  shot_open: '查看大图',

  film_title: '<span>45 秒</span><span>看完</span>',
  film_text:
    '一段用示例数据拍的短片：磁盘悄悄变满，DiskDrift 告诉你是哪个目录变大了、从哪天开始、现在是谁占着空间、磁盘哪天会满。',
  film_play: '播放短片',
  film_label: 'DiskDrift 短片：45 秒，用示例数据演示这个应用',
  film_fallback: '下载短片（MP4）',

  since_title: '<span>从哪天</span><span>开始的？</span>',
  since_text:
    '点开任何一个目录，都能看到它在每次快照时的大小。这份示例里，Docker 原本在 21 GB 上下慢慢涨，一周前开始明显加快。图下面的表再往下一层：涨的几乎全是 <span class="mono">wsl</span> 这个目录。',
  since_caption: '目录下钻页，示例数据。',
  since_alt:
    'DiskDrift 的目录下钻页，目录是 C:\\Users\\you\\AppData\\Local\\Docker。标题：过去 30 天多了 18.6 GB。每次快照一根柱子，从 20.3 GB 涨到 35.7 GB；下面的表里，子目录 wsl 多了 18.5 GB。',

  space_title: '<span>现在是谁</span><span>占着空间？</span>',
  space_text:
    '空间占用页把目录画成一张矩形树图，每一块按最近 7 天或 30 天的变化上色，又大又在涨的那一块一眼就能看到。点一块进入下一层；右键可以在资源管理器里打开，或者在确认之后移到回收站。',
  space_caption: '空间占用页，示例数据。',
  space_alt:
    'DiskDrift 的空间占用页，目录是 AppData\\Local。标题：Docker 占了 50%。矩形树图里 Docker 这一块 35.7 GB，7 天多了 14.2 GB；旁边是 Temp、Google、Microsoft、Packages、npm-cache 和 Programs 几个小块。',

  full_title: '<span>磁盘</span><span>哪天会满？</span>',
  full_text:
    '每次快照也会记下磁盘还剩多少空间。磁盘页把这条线画出来，按最近的速度往后延长，告诉你大约哪一天用完。',
  full_caption: '磁盘页，示例数据。',
  full_alt:
    'DiskDrift 的磁盘页。标题：大约 50 天后满。C 盘的剩余空间 30 天里从 108.3 GB 降到 63.7 GB，一条虚线按这个速度延长到零。',

  how_title: '<span>每天一张快照，</span><span>自动拍</span>',
  how_text:
    '一张快照就是某一刻所有目录的大小，DiskDrift 显示的一切都来自两张快照的对比。开启快速扫描后，它直接读磁盘的 NTFS 索引，不用逐个打开目录，整块系统盘几秒就能扫完。',
  how_1_title: '选好要追踪的目录',
  how_1_text: '你的用户目录、整块磁盘，或者别的任何目录。第一次打开时，点几下就能设好。',
  how_2_title: '让 Windows 按时拍',
  how_2_text:
    'Windows 任务计划程序在你定的时间拍一张快照，每天或每周一次，拍完就退出。应用不用开着，也没有常驻后台的服务。',
  how_3_title: '觉得空间紧了再来看',
  how_3_text: '对比过去 24 小时、7 天、30 天，或者任选两张快照，再一层层点进去，找到变大的那个目录。',

  keep_title: '<span>数据只留在</span><span>你的电脑上</span>',
  keep_1: '没有账号，没有云端，不收集使用数据。',
  keep_2: '只读文件名和大小，不读文件内容。',
  keep_3: '历史记录就是你磁盘上的一个 SQLite 文件。',
  keep_4: '它不会自己删任何东西。清理垃圾要你确认后才会永久删除；其他东西只会移到回收站，之后还能还原。',
  keep_5: '只有一件事会联网：检查新版本，而且要你允许才会去查。',
  keep_6: '代码以 MIT 许可证开源。<a href="{{repoUrl}}">在 GitHub 上查看</a>。',

  cli_title: '<span>在终端里也能</span><span>得到同样的答案</span>',
  cli_text:
    'DiskDrift 还有一个单文件的命令行工具 <span class="mono">diskdrift.exe</span>。它和桌面应用读写同一个数据库，每种报告都能输出 JSON，方便写脚本。',
  cli_download: '下载命令行工具',
  cli_docs: '查看全部命令',
  cli_term_label: '在示例数据上运行两条 diskdrift 命令的输出',

  faq_title: '安装之前',
  faq_1_q: '免费吗？',
  faq_1_a: '免费。DiskDrift 以 MIT 许可证开源，没有付费版，也不需要账号。',
  faq_2_q: '为什么 Windows 会对安装包弹出警告？',
  faq_2_a:
    '安装包没有代码签名，所以 Windows SmartScreen 会提示“Windows 已保护你的电脑”。点“更多信息”，再点“仍要运行”就可以。想先核对文件，可以把它的 SHA-256 和旁边发布的 <a href="{{installerShaUrl}}">.sha256 文件</a>比对。',
  faq_3_q: '需要管理员权限吗？',
  faq_3_a:
    '不需要，它只给当前用户安装。唯一的例外是快速扫描：读 NTFS 索引需要管理员权限，开启时 Windows 会问一次。不开的话，DiskDrift 就逐个目录读取。',
  faq_4_q: '历史记录占多少空间？',
  faq_4_a:
    '取决于目录的数量，和文件多少无关。在一个真实的用户目录上（约 32 万个目录、286 GB），第一张快照约 79 MB，之后每张约 5.5 MB。旧快照可以按你定的规则清理，清理前会先列出要删掉哪些。',
  faq_5_q: '它会帮我清理磁盘吗？',
  faq_5_a:
    '会帮你找，删不删由你决定。每次拍完快照，它会检查你用户目录里的临时文件和缓存（比如浏览器缓存、npm 缓存），告诉你能腾出多少、这周哪类涨得最多。你选好类别并确认后，它们会被永久删除；24 小时内改过的文件、正在使用的文件和开着的浏览器的缓存不会动。其他东西仍由你决定：在空间占用页，你可以在确认之后把文件或目录移到回收站。',
  faq_6_q: '支持哪些版本的 Windows？',
  faq_6_a: '它是为 64 位 Windows 做的。Windows 11 自带它需要的一切；如果系统里没有微软的 WebView2 运行时，安装程序会自动下载。',
  faq_7_q: '能在 macOS 或 Linux 上用吗？',
  faq_7_a:
    '桌面应用只有 Windows 版。命令行工具可以在 Linux 上从源码构建，那里也跑着兼容性测试，但正式支持的平台是 Windows。',
  faq_8_q: '界面有哪些语言？',
  faq_8_a: '简体中文和英文，各有浅色和深色两种主题。',

  get_title: '下载 DiskDrift',
  get_app_title: '桌面应用',
  get_app_text: '安装包只给当前用户安装。允许它检查更新之后，以后的新版本在应用里就能直接更新。',
  get_app_button: '下载安装包',
  get_cli_title: '命令行工具',
  get_cli_text: '一个压缩包，里面只有 <span class="mono">diskdrift.exe</span>。解压到任意位置，在 PowerShell 里运行。',
  get_cli_button: '下载压缩包',
  get_smartscreen: '安装包没有代码签名，Windows SmartScreen 会弹出警告：点“更多信息”，再点“仍要运行”。',
  get_version: '{{version}} 版，发布于 {{releaseDate}}。<a href="{{repoUrl}}/releases">更新说明和旧版本</a>',

  foot_label: '项目链接',
  foot_credit: '开发：Hakka 与 Claude（AI）。MIT 许可证。',
  foot_manual: '使用手册',
  foot_changelog: '更新记录',
  foot_issues: '反馈问题',
  foot_licence: '许可证',

  // 截图上墨线的位置，按截图自己的像素（1351 × 760）算，见 build.mjs。
  ink: {
    space: { from: 45, to: 137, y: 417 },
    full: { x: 174, y: 156, w: 153, h: 52 },
  },
};
