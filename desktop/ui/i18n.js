'use strict';

// The interface in Simplified Chinese or English.
//
// The Chinese wording is the key: the pages are written in Chinese, and
// `t('快照 #{id} 已保存', { id })` gives the English from EN when English is
// on. `{name}` marks where a value goes; an English entry may be a function
// of the values, for plurals. The text of index.html is translated the same
// way, node by node, by `applyStaticText`.

const I18N = {
  lang: 'zh', // 'zh' | 'en'
  statics: null, // [{ node, text } | { node, attr, text }]: index.html's own wording
};

const many = (n, one, other) => (Number(n) === 1 ? one : other);

/** English for each Chinese key; a missing key stays Chinese. */
const EN = {
  // ── time and sizes ──
  '24 小时': '24 hours',
  '7 天': '7 days',
  '30 天': '30 days',
  '今天': 'Today',
  '昨天': 'Yesterday',
  '{s} 秒': '{s} s',
  '{m} 分钟': '{m} min',
  '{m} 分 {s} 秒': '{m} min {s} s',
  '{n} 分钟': (p) => many(p.n, '{n} minute', '{n} minutes'),
  '{n} 小时': (p) => many(p.n, '{n} hour', '{n} hours'),
  '{n} 天': (p) => many(p.n, '{n} day', '{n} days'),
  '{n} 年': (p) => many(p.n, '{n} year', '{n} years'),
  '，': ', ',
  '、': ', ',
  '。': '.',
  '{ids} 等': '{ids} and more',

  // ── window and navigation ──
  '最小化': 'Minimize',
  '最大化': 'Maximize',
  '向下还原': 'Restore down',
  '关闭': 'Close',
  '主导航': 'Main navigation',
  '磁盘': 'Drives',
  '概览': 'Overview',
  '空间占用': 'Space',
  '回放这个目录': 'Replay this folder',
  '幽灵模式': 'Ghost mode',
  '正在读取快照…': 'Reading snapshots…',
  '逐目录扫描': 'Folder scan',
  '{n} 张快照': (p) => many(p.n, '{n} snapshot', '{n} snapshots'),
  '快照分段': 'Snapshot range',
  '第 {i} 段，共 {n} 段': 'Range {i} of {n}',
  '跟随上一张快照': 'Compare with the preceding snapshot',
  '本次未见': 'No longer seen',
  '尚未出现': 'Not yet seen',
  '参考快照未记录': 'Not in reference',
  '无变化': 'Unchanged',
  '这张快照没有记录此目录。': 'This snapshot has no record of this folder.',
  '这个目录没有占用空间。': 'This folder takes up no space.',
  '原有 {size}': 'Previously {size}',
  '与参考快照相比没有变化': 'No change since the reference snapshot',
  '只有一张同类快照，再拍一张即可回放。': 'Take one more snapshot with the same scan method to start playback.',
  '当前与参考快照重合': 'Showing the reference snapshot',
  '变化最大': 'Largest change',
  '参考快照': 'Reference',
  '暂停': 'Pause',
  '回放': 'Replay',
  '播放': 'Play',
  '前往快照 #{id}': 'Go to #{id}',
  '跳到峰值': 'Jump to peak',
  '上一张': 'Previous',
  '明细中仅参考快照有的目录（{n}）': 'Reference-only folders in the list ({n})',
  '只看参考快照有、当前快照未记录的目录': 'Only show folders recorded in the reference but absent from the current snapshot',
  '没有符合条件的目录。': 'No matching folders.',
  '所在磁盘剩余 {size}': '{size} free on drive',
  '当前快照': 'Current snapshot',
  '选择参考快照': 'Select reference snapshot',
  '目录大小回放': 'Folder size playback',
  '快照回放': 'Snapshot playback',
  '拖动选择快照': 'Drag to select a snapshot',
  '拖动调整参考快照': 'Drag to change the reference snapshot',
  '上一张快照': 'Previous snapshot',
  '下一张快照': 'Next snapshot',
  '回放速度': 'Playback speed',
  '重试': 'Retry',
  '变大': 'Grew',
  '变小': 'Shrank',
  '固定当前快照': 'Pin current',
  '目录变化明细': 'Folder changes',
  '目录下钻': 'Drill down',
  '快照': 'Snapshots',
  '设置': 'Settings',
  '关闭提示': 'Dismiss',
  '正在读取…': 'Reading…',
  '这个页面要在 DiskDrift 应用里打开。': 'Open this page in the DiskDrift app.',
  '当前位置': 'Where you are',
  '追踪的目录': 'Tracked folders',
  '切换追踪的目录，当前 {root}': 'Switch the tracked folder, now {root}',
  '{count} 个快照 · 上次 {when} · {size}': (p) =>
    many(p.n, '{count} snapshot · last {when} · {size}', '{count} snapshots · last {when} · {size}'),
  '添加其他目录…': 'Add another folder…',
  '选一个目录，拍下它的第一张快照': 'Choose a folder and take its first snapshot',

  // ── first run ──
  '继续': 'Continue',
  '现在是 {name}': 'Now {name}',
  'DiskDrift 更新了': 'DiskDrift has been updated',
  '有几项新的设置，一页一项。': 'There are a few new settings, one per page.',
  '开始': 'Start',
  '跳过': 'Skip',
  '上一步': 'Back',
  '第 {n} 步，共 {total} 步': 'Step {n} of {total}',
  '开启快速扫描': 'Turn on fast scan',
  '速度': 'Speed',
  '直接读磁盘索引，整个 C 盘几秒扫完': 'Reads the disk index directly: all of drive C in seconds',
  '权限': 'Permission',
  '需要管理员权限，Windows 只问这一次': 'Needs administrator rights; Windows asks only this once',
  '只读': 'Read-only',
  '只读索引，不改动任何文件': 'Only reads the index and changes no file',
  '等待 Windows 确认…': 'Waiting for Windows…',
  '再试一次': 'Try again',
  '要追踪哪个目录？': 'Which folder should DiskDrift track?',
  '要追踪的目录': 'Folder to track',
  '我的用户文件夹': 'My user folder',
  '文档、下载、桌面和各个程序的数据都在这里。推荐从这里开始。':
    'Documents, downloads, the desktop and the data of your programs are all here. A good place to start.',
  '整个 {letter} 盘': 'All of drive {letter}',
  '最全面，第一次扫描会久一些。': 'The most complete; the first scan takes a little longer.',
  '其他目录': 'Another folder',
  '点下面的按钮后，从文件夹选择框里挑一个。': 'Press the button below, then pick one in the folder dialog.',
  '拍第一张快照': 'Take the first snapshot',
  '正在拍第一张快照': 'Taking the first snapshot',
  '正在扫描': 'Scanning',
  '第一张快照拍好了 · ': 'First snapshot taken · ',
  ' · {size} · 用时 {time}': ' · {size} · took {time}',
  '每天自动拍一张？': 'Take one every day?',
  '每天自动拍一张': 'Take a snapshot every day',
  '，09:00': ', at 09:00',
  '进入概览': 'Go to the overview',

  // ── scanning ──
  '已扫描 {count} 个文件和目录': 'Scanned {count} files and folders',
  '正在取消…': 'Cancelling…',
  '{path}：{counted}…': '{path}: {counted}…',
  '正在扫描 {path}…': 'Scanning {path}…',
  '正在扫描…': 'Scanning…',
  '上次快照：{when}': 'Last snapshot: {when}',
  '正在快照…': 'Taking snapshot…',
  '立即快照': 'Snapshot now',
  '{counted}。': '{counted}.',
  '正在读取磁盘索引…': 'Reading the disk index…',
  '取消': 'Cancel',
  '自选的两张快照已经不能用了，改回按时间范围对比。':
    'The two snapshots you picked are no longer there; comparing by time range again.',
  '打不开选择目录的窗口：{err}': 'Could not open the folder dialog: {err}',
  '已取消，这次快照没有保存。': 'Cancelled; this snapshot was not saved.',
  '快照 #{id} 已保存：{size}，{dirs} 个目录，用时 {time}。': (p) =>
    many(p.n, 'Snapshot #{id} saved: {size}, {dirs} folder, took {time}.', 'Snapshot #{id} saved: {size}, {dirs} folders, took {time}.'),
  '快照没有成功：{err}': 'The snapshot did not work: {err}',

  // ── overview ──
  '读不了数据': 'Cannot read the data',
  '时间范围': 'Time range',
  '自选两个快照': 'Two snapshots of your choice',
  '多了 ': 'Up ',
  '少了 ': 'Down ',
  '没有变化': 'No change',
  '只有一张快照 · #{id} · {when}': 'Only one snapshot · #{id} · {when}',
  '现在 {size}': 'Now {size}',
  ' 只有这一张快照，还比不出变化。过一段时间再点“立即快照”，这里就会列出变大和变小的目录。':
    ' has only this snapshot, so there is nothing to compare yet. Press “Snapshot now” again later and the folders that grew and shrank will be listed here.',
  '快照 #{id} · {when}': 'Snapshot #{id} · {when}',
  ' 还比不出变化。再拍一张快照，这里就会列出变大和变小的目录。':
    ': nothing to compare yet. Take another snapshot and the folders that grew and shrank will be listed here.',
  '自选的两张快照': 'Two snapshots of your choice',
  '记录还不到 {words}，从最早的一张算起': 'Less than {words} recorded, counted from the earliest',
  '过去 {span}（{words}前没有快照，取了更早的一张）': 'Past {span} (no snapshot from {words} ago, so an earlier one)',
  '上次快照之前的 {span}（{words}前没有快照，取了更早的一张）':
    '{span} before the last snapshot (no snapshot from {words} before it, so an earlier one)',
  '过去 {words}': 'Past {words}',
  '上次快照之前的 {words}': '{words} before the last snapshot',
  '快照 #{a}（{whenA}）→ #{b}（{whenB}）': 'Snapshot #{a} ({whenA}) → #{b} ({whenB})',
  ' · 两张快照的扫描方式不同': ' · the two were read different ways',
  ' 现在 {after}': ' is now {after}',
  ' 从 {before} 增长到 {after}': ' grew from {before} to {after}',
  '，其中 ': ', of which ',
  ' 多了 {size}': ' grew by {size}',
  ' 从 {before} 减少到 {after}': ' shrank from {before} to {after}',
  ' 少了 {size}': ' shrank by {size}',
  ' 还是 {after}': ' is still {after}',
  '，里面有增有减，正好抵消': ', its growth and shrinkage cancelling out',
  '每次快照相比上一次的变化（{unit}）': 'Change at each snapshot since the one before ({unit})',
  ' · 只画最近 {shown} 次，这段时间共 {total} 次': ' · only the last {shown} of {total} in this period',
  '{delta}，共 {size}': '{delta}, {size} in all',
  '{n} 次快照的变化：': (p) => many(p.n, 'Change at {n} snapshot: ', 'Change at {n} snapshots: '),
  '变大的目录': 'Folders that grew',
  '变小的目录': 'Folders that shrank',
  '目录': 'Folder',
  '之前': 'Before',
  '现在': 'Now',
  '变化': 'Change',
  '这段时间没有变大的目录。': 'No folder grew in this period.',
  '这段时间没有变小的目录。': 'No folder shrank in this period.',
  '{count} 个 · {delta}': (p) => many(p.n, '{count} folder · {delta}', '{count} folders · {delta}'),
  '新增': 'New',
  '已删除': 'Deleted',
  '只看前几个': 'Show only the first few',
  '显示全部 {count} 个': 'Show all {count}',
  '快照 #{id} · {when} · 用时 {time}': 'Snapshot #{id} · {when} · took {time}',
  '{dirs} 个目录 · {files} 个文件': (p) =>
    `${many(p.dirCount, '{dirs} folder', '{dirs} folders')} · ${many(p.fileCount, '{files} file', '{files} files')}`,
  '{count} 项读取不了，未计入': (p) =>
    many(p.n, '{count} item could not be read and is not counted', '{count} items could not be read and are not counted'),

  // ── drives ──
  '读不了磁盘': 'Cannot read the drives',
  '按多长时间的速度预测': 'Forecast from how long a period',
  '所有磁盘': 'All drives',
  '添加目录': 'Add folder',
  '7 天变化': '7-day change',
  '占这个盘': 'Share of drive',
  '可移动磁盘 ({drive})': 'Removable disk ({drive})',
  '本地磁盘 ({drive})': 'Local disk ({drive})',
  '这台电脑上读不到磁盘的容量。': 'The size of the drives cannot be read on this computer.',
  '{drive} · 按最近 {n} 天的速度': '{drive} · at the rate of the last {n} days',
  '大约 ': 'Full in about ',
  '后满': '',
  '剩余空间从 {from} 降到 {to}，平均每天少 {perDay}。': 'Free space fell from {from} to {to}, {perDay} a day on average. ',
  '按这个速度，{letter} 盘会在 {day}前后用完。': 'At this rate drive {letter} will be full around {day}.',
  '暂时不会满': 'Not filling up',
  '最近 {n} 天，剩余空间多了 {size}，现在还剩 {free}。': 'Free space grew by {size} in the last {n} days; {free} is free now.',
  '最近 {n} 天，剩余空间没有变少，现在还剩 {free}。': 'Free space did not shrink in the last {n} days; {free} is free now.',
  '还剩 ': 'Free: ',
  '一共 {size}。要再拍几次快照，才估计得出多久会满。': '{size} in all. A few more snapshots and DiskDrift can tell when it will be full.',
  '追踪的 {n} 个目录': '{n} tracked folders',
  '不在追踪的目录里': 'Outside the tracked folders',
  '已用': 'Used',
  '剩余': 'Free',
  '{drive} {size}：': '{drive} {size}: ',
  '追踪整个 {letter} 盘': 'Track all of drive {letter}',
  '{letter} 盘剩余空间（{unit}）': 'Free space on drive {letter} ({unit})',
  '{letter} 盘剩余空间从 {from} 变到 {to}': 'Free space on drive {letter} went from {from} to {to}',
  '，按同样速度约 {day}用完': ', full around {day} at the same rate',
  '约 {day} 满': 'Full ~{day}',
  '已用 {pct}%': '{pct}% used',
  '已用 {size}': '{size} used',
  '没有记录': 'Not recorded',
  '剩余 {size}': '{size} free',
  '未连接': 'Not connected',
  '上次连接：{day}': 'Last connected: {day}',
  '{n} 天 剩余 {delta}': '{n} days: free {delta}',
  '约 {number}后满': 'Full in ~{number}',
  '还没有追踪任何目录。': 'No folder is tracked yet.',

  // ── space ──
  '颜色表示': 'What the colours show',
  '按 7 天变化着色': 'Colour by 7-day change',
  '按 30 天变化着色': 'Colour by 30-day change',
  '不着色': 'No colour',
  '返回上一级': 'Up one level',
  '返回上一级（Alt+↑）': 'Up one level (Alt+↑)',
  '在目录下钻中查看': 'View in Drill down',
  '还没有快照。': 'No snapshots yet.',
  ' · 和 {day} 相比': ' · compared with {day}',
  '一共 ': 'In all ',
  ' 里没有子目录。': ' has no subfolders.',
  '{name} 占了 ': '{name} takes up ',
  ' 一共 {size}，其中 ': ' holds {size} in all, of which ',
  '，过去 {days} 天多了 {size}': ', up {size} in the last {days} days',
  '，过去 {days} 天少了 {size}': ', down {size} in the last {days} days',
  '直接放在这里的文件': 'Files directly in here',
  '其他 {n} 个目录': (p) => many(p.n, '{n} other folder', '{n} other folders'),
  '其他 {n} 项': (p) => many(p.n, '{n} other item', '{n} other items'),
  '{dir} 的空间分布：块的面积是大小': 'How {dir} is used: the area of a block is its size',
  '，颜色是过去 {days} 天的变化': ', its colour the change in the last {days} days',
  '{name}，{size}': '{name}, {size}',
  '，{days} 天 {change}': ', {days} days {change}',
  '{days} 天 {change}': '{days} days {change}',
  '最大的文件': 'Largest files',
  '文件': 'File',
  '所在目录': 'Folder',
  '大小': 'Size',
  '修改时间': 'Modified',
  '操作': 'Actions',
  '这里没有文件。': 'There are no files here.',
  '这张快照拍于更新之前，没有记录文件；下次快照之后就有了。':
    'This snapshot was taken before the update and recorded no files; the next one will.',
  '（就在这个目录里）': '(right in this folder)',
  '已移到回收站': 'Moved to the Recycle Bin',
  '已不在原处': 'No longer there',
  '{name} 已经不在原处了，但没能确认它进了回收站。请到回收站里看一下。':
    '{name} is no longer there, but it could not be confirmed that it went to the Recycle Bin. Please look in the Recycle Bin.',
  '这里有 {count} 个文件，都没有大到被这次快照记下来。': (p) =>
    many(
      p.n,
      'There is {count} file here, not big enough to be recorded by this snapshot.',
      'There are {count} files here, none big enough to be recorded by this snapshot.',
    ),
  '在资源管理器中显示 {name}': 'Show {name} in File Explorer',
  '在资源管理器中显示': 'Show in File Explorer',
  '{name} 的更多操作': 'More actions for {name}',
  '更多操作': 'More actions',
  '只看前 {n} 个': 'Show only the first {n}',
  '显示前 {n} 个': 'Show the first {n}',
  '进入这一层': 'Go in',
  '在资源管理器中打开': 'Open in File Explorer',
  '复制路径': 'Copy path',
  '移到回收站…': 'Move to the Recycle Bin…',
  '已复制：{path}': 'Copied: {path}',
  '把 {name} 移到回收站？': 'Move {name} to the Recycle Bin?',
  '位置': 'Location',
  '（上次快照时）': ' (at the last snapshot)',
  '移到回收站后还能还原。要真正腾出这 {size}，还要清空回收站。':
    'It can still be restored from the Recycle Bin. To really free these {size}, empty the Recycle Bin too.',
  '移到回收站': 'Move to the Recycle Bin',
  '已移到回收站：{name}': 'Moved to the Recycle Bin: {name}',
  '没有删除 {name}。': '{name} was not deleted.',

  // ── drill down ──
  '对比哪两张快照': 'Which two snapshots to compare',
  '是哪些子目录在变': 'Which subfolders are changing',
  '子目录': 'Subfolder',
  '状态': 'Status',
  '{path} 不在这次对比的两张快照里，已回到根目录。': '{path} is in neither of the two snapshots compared; back at the root.',
  '{root} 还比不出变化。再拍一张快照之后，这里可以一层一层看是哪个子目录在变。':
    'There is nothing to compare in {root} yet. After the next snapshot, you can see here, level by level, which subfolder is changing.',
  '对比 #{a}（{dayA}）→ #{b}（{dayB}）': 'Comparing #{a} ({dayA}) → #{b} ({dayB})',
  '这个目录 · {covered}': 'This folder · {covered}',
  '从 {before} 增长到 {after}': 'Grew from {before} to {after}',
  '从 {before} 减少到 {after}': 'Shrank from {before} to {after}',
  '还是 {after}': 'Still {after}',
  ' 一个子目录就多了 {size}': ' alone grew by {size}',
  ' 一个子目录就少了 {size}': ' alone shrank by {size}',
  '每次快照时这个目录的大小（{unit}）': 'The size of this folder at each snapshot ({unit})',
  '{n} 次快照的大小：': (p) => many(p.n, 'Size at {n} snapshot: ', 'Size at {n} snapshots: '),
  '柱高从 {size} 起算': 'Bars start at {size}',
  '有变化': 'Changed',
  '直接放在这个目录里的文件': 'Files directly in this folder',
  '显示全部 {n} 个子目录': 'Show all {n} subfolders',
  '整个根目录': 'The whole root folder',
  '整个 {name} 目录': 'The whole {name} folder',
  '自选两个快照…': 'Two snapshots of your choice…',
  '到快照页勾选两个': 'Tick two on the Snapshots page',

  // ── snapshots ──
  '全部快照': 'All snapshots',
  '对比': 'Compare',
  '时间': 'Time',
  '总大小': 'Total size',
  '较上次': 'Since the last',
  '清理预览': 'Clean-up preview',
  '保留策略': 'What to keep',
  '这么多天以内的快照全部保留': 'Keep every snapshot from the last',
  '这么多天以内每天留一个': 'Keep one a day from the last',
  '这么多天以内每周留一个': 'Keep one a week from the last',
  '天': 'days',
  '少一天': 'One day fewer',
  '多一天': 'One day more',
  '确定清理': 'Clean up',
  '数据库': 'Database',
  '清理快照后文件不会自己变小，压缩一次才会释放空间。':
    'Cleaning up does not shrink the file by itself; compacting frees the space.',
  '开始压缩': 'Compact',
  '{count} 个快照': (p) => many(p.n, '{count} snapshot', '{count} snapshots'),
  '最早是 {first}，最近一次是{last}。': 'The first is from {first}, the latest from {last}.',
  '只有{when}这一张。': 'Only the one from {when}.',
  '快照 #{id} 已选中用于对比': 'Snapshot #{id} is picked for comparing',
  '选择快照 #{id} 用于对比': 'Pick snapshot #{id} for comparing',
  '将清理': 'To clean up',
  '保留': 'Kept',
  '对比选中的 #{from} 和 #{to}': 'Compare #{from} and #{to}',
  '先勾选两个快照': 'Tick two snapshots first',
  '只删除 DiskDrift 自己的快照记录，不会动你的文件。': " Only DiskDrift's own snapshot records are deleted, never your files.",
  '三个天数要一个比一个大，而且第一个至少是 1。':
    'Each of the three day counts must be larger than the one before, and the first must be at least 1.',
  '清理快照': 'Clean up snapshots',
  '所有 {n} 个追踪的目录合计：': 'All {n} tracked folders together: ',
  '按这个策略，{keep} 个快照全部保留，现在没有要清理的。': (p) =>
    many(p.n, 'With this policy the {keep} snapshot is kept; nothing to clean up now.', 'With this policy all {keep} snapshots are kept; nothing to clean up now.'),
  '按这个策略会保留 {keep} 个快照，清理 {count} 个（{ids}）。': (p) =>
    many(p.n, 'With this policy {keep} snapshot is kept and {count} cleaned up ({ids}).', 'With this policy {keep} snapshots are kept and {count} cleaned up ({ids}).'),
  '正在清理…': 'Cleaning up…',
  '没有要清理的快照': 'Nothing to clean up',
  '清理 {count} 个快照': (p) => many(p.n, 'Clean up {count} snapshot', 'Clean up {count} snapshots'),
  '确定清理这 {count} 个快照吗？（{ids}）删除后不能恢复。': (p) =>
    many(p.n, 'Clean up this {count} snapshot ({ids})? It cannot be restored.', 'Clean up these {count} snapshots ({ids})? They cannot be restored.'),
  '正在压缩…': 'Compacting…',
  '压缩数据库': 'Compact database',
  '压缩时要另外占用和数据库差不多大的临时空间（现在是 {size}），数据多的话要等一会儿，这期间不能拍快照。压缩不会删除任何快照。':
    'Compacting needs temporary space about the size of the database (now {size}) and may take a while with a lot of data; no snapshot can be taken meanwhile. Compacting deletes no snapshot.',
  '已清理 {count} 个快照。数据库文件要压缩一次才会变小。': (p) =>
    many(p.n, 'Cleaned up {count} snapshot. Compact the database to make the file smaller.', 'Cleaned up {count} snapshots. Compact the database to make the file smaller.'),
  '数据库已压缩：{before} → {after}。': 'Database compacted: {before} → {after}.',
  '数据库已压缩，大小没有变化（{size}）：没有可以释放的空间。': 'Database compacted; its size did not change ({size}): there was no space to free.',

  // ── junk cleaning ──
  '正在检查可以清理的文件…': 'Checking what can be cleaned…',
  '可以清理 ': 'Can free ',
  '和': ' and ',
  '{names}这 7 天多了 {size}': '{names} grew {size} in 7 days',
  '{when} 清理过': 'Cleaned {when}',
  '腾出了 ': 'Freed ',
  '清理 {size}？': 'Clean {size}?',
  '{name} 正在运行，关掉后才能清理': '{name} is running; close it to clean this',
  '永久删除 {size}': 'Delete {size} for good',
  '已停止，腾出了 {size}': 'Stopped. Freed {size}',
  '腾出了 {size}': 'Freed {size}',
  '剩下的 {size} 没有动。': 'The remaining {size} was left alone.',
  '跳过了 {n} 个正在使用或刚改过的文件，共 {size}。': (p) => many(p.n, 'Skipped {n} file in use or just changed ({size}).', 'Skipped {n} files in use or just changed ({size}).'),
  '{name}没有清理：浏览器开着。': '{name} was not cleaned: the browser is open.',
  '上次清理：{when}，腾出了 {size}。': 'Last cleaned {when}, freed {size}.',
  '清理…': 'Clean…',
  '清理': 'Clean-up',
  '拍完快照后检查可以清理的文件': 'Check what can be cleaned after each snapshot',
  '算作可以清理的': 'Counts as junk',
  '类别': 'Kind',
  '永久删除，不进回收站，删了不能恢复。': 'Deleted for good, not moved to the Recycle Bin. This cannot be undone.',
  '停止': 'Stop',
  '完成': 'Done',

  // ── updates ──
  'DiskDrift {version} 已发布。': 'DiskDrift {version} is out.',
  '正在下载 {version}…': 'Downloading {version}…',
  '{version} 已经下载好，重启 DiskDrift 就完成更新。': '{version} is downloaded; restart DiskDrift to finish the update.',
  '更新没有成功。现在的版本不受影响。': 'The update did not work. The version you have is not affected.',
  '查看更新': 'See the update',
  '重启并更新': 'Restart and update',
  '以后': 'Later',
  '正在检查…': 'Checking…',
  '{version} 已发布。': '{version} is out.',
  '已是最新版本 · 上次检查：{when}': 'Up to date · last checked {when}',
  '上次检查：{when}': 'Last checked {when}',
  '更新到 DiskDrift {version}？': 'Update to DiskDrift {version}?',
  '自动检查新版本？': 'Check for new versions?',
  '联网': 'Network',
  '只向 GitHub 查最新的版本号，不发送你的任何数据': 'Only asks GitHub for the newest version number; sends nothing of yours',
  '多久一次': 'How often',
  '打开 DiskDrift 时，最多一天一次': 'When DiskDrift opens, at most once a day',
  '你决定': 'Your call',
  '有新版本只会提示，你点了才下载和安装': 'A new version is only announced; it downloads and installs when you say so',
  '不用': 'No thanks',
  '自动检查': 'Check automatically',
  '自动检查新版本': 'Check for new versions',
  '，打开时最多一天一次': ', at most once a day when it opens',
  '检查更新': 'Check for updates',
  '发布': 'Released',
  '更新内容': "What's new",
  '在 GitHub 上看完整说明': 'Read the full notes on GitHub',
  '更新时 DiskDrift 会关掉再打开，快照和设置都会留着。': 'DiskDrift closes and opens again to update; your snapshots and settings stay.',
  '以后再说': 'Not now',
  '下载并更新': 'Download and update',
  '下一步': 'Next',

  // ── settings ──
  '扫描方式': 'How to scan',
  '快速扫描': 'Fast scan',
  '，读磁盘索引': ', from the disk index',
  '授权': 'Allow',
  '已关闭，逐个目录扫描。': 'Off; snapshots scan folder by folder.',
  '还需要管理员授权一次。授权之前仍逐个目录扫描。': 'Needs administrator permission once. Until then, snapshots scan folder by folder.',
  '已授权。': 'Allowed.',
  '上次快速扫描：{when}，{root} 用了 {secs} 秒。': ' Last fast scan: {when}, {root} took {secs} s.',
  '快速扫描组件是旧版本，重新授权就会更新。': ' The fast-scan component is out of date; allowing it again updates it.',
  '重新授权': 'Allow again',
  '{roots} 不在本机的 NTFS 磁盘上，仍逐个目录扫描。': (p) =>
    many(p.n, '{roots} is not on an NTFS drive of this computer and is still scanned folder by folder.', '{roots} are not on an NTFS drive of this computer and are still scanned folder by folder.'),
  '快速扫描还没开启：整个 C 盘几秒就能扫完，现在逐个目录要几十秒。':
    'Fast scan is not on yet: it scans all of drive C in seconds, where folder by folder takes tens of seconds.',
  '没有获得授权，仍逐个目录扫描。': 'Permission was not given; snapshots still scan folder by folder.',
  '快速扫描已开启，下次快照就会用上。': 'Fast scan is on; the next snapshot uses it.',
  '开启': 'Turn on',
  '{count} 个快照 · 上次是{when}': (p) => many(p.n, '{count} snapshot · last {when}', '{count} snapshots · last {when}'),
  '自动拍': 'Automatic',
  '{root} 的更多操作': 'More actions for {root}',
  '在空间占用中查看': 'View in Space',
  '移除…': 'Remove…',
  '这是唯一追踪的目录': 'The only tracked folder',
  '{root} 已经没有快照了。': '{root} has no snapshots any more.',
  '不再追踪 {root}？': 'Stop tracking {root}?',
  '占用': 'Takes',
  '{count} 个': '{count}',
  '数据库里约 {size}': 'About {size} of the database',
  '这些快照会从 DiskDrift 的数据库里删除，不能恢复。目录里的文件不受影响。':
    "These snapshots are deleted from DiskDrift's database and cannot be restored. The files in the folder are not touched.",
  '移除': 'Remove',
  '已不再追踪 {root}，删除了 {count} 个快照。压缩数据库后文件才会变小。': (p) =>
    many(
      p.n,
      'Stopped tracking {root} and deleted its {count} snapshot. Compact the database to make the file smaller.',
      'Stopped tracking {root} and deleted its {count} snapshots. Compact the database to make the file smaller.',
    ),
  '自动快照': 'Automatic snapshots',
  '自动拍快照': 'Take snapshots automatically',
  '多久拍一次': 'How often',
  '每天': 'Daily',
  '每周': 'Weekly',
  '几点拍': 'At',
  '选择时间': 'Choose a time',
  '时': 'Hour',
  '分': 'Minute',
  '这台电脑上不能自动拍：需要 Windows 的任务计划。': 'Automatic snapshots are not possible on this computer: they need Windows Task Scheduler.',
  '每周在周一拍。': 'Weekly means on Mondays.',
  '上次自动运行是{when}': 'Last automatic run: {when}',
  '拍了 {n} 个目录': (p) => many(p.n, 'took {n} folder', 'took {n} folders'),
  '跳过 {n} 个': 'skipped {n}',
  '{n} 个没成功': '{n} failed',
  '{line}（{note}）。': '{line} ({note}).',
  '{line}。': '{line}.',
  '这是开发版：任务指向 {program}，这个文件被挪动或删掉后任务就会失效。安装版会指向安装位置。':
    'This is a development build: the task points at {program} and stops working if that file is moved or deleted. An installed copy points at where it is installed.',
  '已经设好：每天 {time} 自动拍。': 'All set: a snapshot every day at {time}.',
  '外观与语言': 'Appearance and language',
  '主题': 'Theme',
  '跟随系统': 'Use the system setting',
  '浅色': 'Light',
  '深色': 'Dark',
  '语言': 'Language',
  '跟随系统（{name}）': 'System ({name})',
  '托盘': 'Tray',
  '关掉窗口后留在托盘': 'Keep running in the tray after closing the window',
  '开机时启动到托盘': 'Start in the tray when Windows starts',
  '，不弹出窗口': ', without opening the window',
  '这是开发版：开机启动项指向 {program}，这个文件被挪动或删掉后就不会启动了。':
    'This is a development build: the start-up entry points at {program} and stops working if that file is moved or deleted.',
  '数据': 'Data',
  '数据保存在': 'The data is kept in',
  '打开这个文件夹': 'Open this folder',
  '数据库现在占': 'The database takes up',
  '去快照页清理和压缩': 'Clean up and compact on the Snapshots page',
  '关于': 'About',
  '开发：': 'Made by ',
  '与 Claude（AI）': 'and Claude (AI)',
  '在浏览器里打开 github.com/Hakka128/diskdrift': 'Open github.com/Hakka128/diskdrift in the browser',
};

/** The wording for `text` in the language on, with `{name}` values filled in. */
function t(text, params) {
  let out = text;
  if (I18N.lang === 'en' && Object.prototype.hasOwnProperty.call(EN, text)) {
    const entry = EN[text];
    out = typeof entry === 'function' ? entry(params || {}) : entry;
  }
  if (!params) return out;
  return out.replace(/\{(\w+)\}/g, (whole, name) => (name in params ? String(params[name]) : whole));
}

const HAS_CHINESE = /[　-〿一-鿿＀-￯]/;
const STATIC_ATTRS = ['aria-label', 'title', 'placeholder'];

/**
 * Put index.html's own wording into the language on. The first call notes
 * every Chinese text node and attribute as written; later calls translate
 * from those notes, so switching back and forth never compounds.
 */
function applyStaticText() {
  if (!I18N.statics) {
    I18N.statics = [];
    const walker = document.createTreeWalker(document.body, NodeFilter.SHOW_ELEMENT | NodeFilter.SHOW_TEXT);
    for (let node = walker.currentNode; node; node = walker.nextNode()) {
      if (node.nodeType === Node.TEXT_NODE) {
        if (HAS_CHINESE.test(node.nodeValue)) I18N.statics.push({ node, text: node.nodeValue });
        continue;
      }
      if (node.tagName === 'SCRIPT' || node.tagName === 'STYLE') continue;
      for (const attr of STATIC_ATTRS) {
        const value = node.getAttribute(attr);
        if (value && HAS_CHINESE.test(value)) I18N.statics.push({ node, attr, text: value });
      }
    }
  }
  for (const item of I18N.statics) {
    const [, lead, core, trail] = item.text.match(/^(\s*)([\s\S]*?)(\s*)$/);
    const text = lead + t(core) + trail;
    if (item.attr) item.node.setAttribute(item.attr, text);
    else item.node.nodeValue = text;
  }
  document.documentElement.lang = I18N.lang === 'en' ? 'en' : 'zh-CN';
}
