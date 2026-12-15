// The desktop app's overview page, rebuilt for the website's first screen.
//
// It runs on the same made-up data as the screenshots further down the page
// (31 daily snapshots of a fictional C:\Users\you) and follows
// desktop/ui/app.js: the same wording, the same size formatting, the same
// rule for which snapshots are compared and how many bars are drawn.
//
// The build script calls renderOverview() to put the 7-day view into the
// page, and the page loads this file to redraw it when a period is clicked.
// It returns HTML strings and touches no DOM, so both can use it.

/** Sizes in bytes at each of the 31 snapshots, oldest first. */
export const SAMPLE = {
  root: 'C:\\Users\\you',
  latest: { files: 433283, dirs: 61931, tookMs: 3710 },
  total: [
    152686087376, 154198527665, 154128004847, 154510828729, 156219939891, 157188611555, 157147562810,
    158020062622, 159563548462, 160134290001, 160358732178, 161512371781, 162733062708, 163150319306,
    163710504630, 164893493043, 165807175056, 166302461116, 167105967240, 168131189932, 168890176201,
    169587765053, 170444660790, 171261820930, 173516678760, 176523155868, 180173878069, 184576219547,
    189515431936, 195313637787, 202078211277,
  ],
  folders: {
    '.cargo': [
      2899102925, 2925330213, 2924107274, 2930745838, 2960383604, 2977181379, 2976469551, 2991599605,
      3018365256, 3028262508, 3032154569, 3052159880, 3073327930, 3080563594, 3090277790, 3110792040,
      3126636237, 3135225013, 3149158645, 3166937073, 3180098685, 3192195601, 3207055065, 3221225472,
      3449068249, 3752858619, 4121746925, 4566582823, 5065667002, 5651548430, 6335076761,
    ],
    AppData: [
      63887638530, 64613260171, 64579425525, 64763092474, 65583070662, 66047809089, 66028115183,
      66446713358, 67187229686, 67461053662, 67568734013, 68122214285, 68707863689, 68908050380,
      69176809812, 69744370728, 70182726839, 70420349630, 70805846788, 71297716635, 71661854555,
      71996535912, 72407647740, 72799695669, 74245318807, 76172816326, 78513349026, 81335756106,
      84502359171, 88219675813, 92556545230,
    ],
    Documents: [
      15998753178, 16051207754, 16048761876, 16062039005, 16121314537, 16154910086, 16153486430,
      16183746539, 16237277840, 16257072344, 16264856466, 16304867088, 16347203189, 16361674516,
      16381102909, 16422131409, 16453819802, 16470997354, 16498864618, 16534421474, 16560744698,
      16584938531, 16614657458, 16642998272, 16572288445, 16478008675, 16363526097, 16225473577,
      16070585383, 15888760113, 15676630630,
    ],
    Downloads: [
      16535624090, 16727957537, 16718989317, 16767672123, 16985015739, 17108199419, 17102979347,
      17213933081, 17410214517, 17482794366, 17511336145, 17658041760, 17813274132, 17866335665,
      17937573105, 18088010938, 18204201714, 18267186068, 18369366038, 18499741178, 18596259663,
      18684970384, 18793939784, 18897856102, 19463534722, 20217772881, 21133633503, 22238053665,
      23477159212, 24931761377, 26628797235,
    ],
    Music: new Array(31).fill(3435973837),
    Pictures: [
      9234179686, 9277891834, 9275853602, 9286917876, 9336314152, 9364310443, 9363124063, 9388340821,
      9432950238, 9449445658, 9455932426, 9489274611, 9524554696, 9536614135, 9552804463, 9586994879,
      9613401874, 9627716500, 9650939220, 9680569934, 9702505953, 9722667481, 9747433253, 9771050598,
      9818190483, 9881043663, 9957365382, 10049400395, 10152659191, 10273876038, 10415295693,
    ],
    Videos: [
      26843545600, 27184500348, 27168602140, 27254903478, 27640194433, 27858565502, 27849311739,
      28046002448, 28393955903, 28522620181, 28573216972, 28833286015, 29108470676, 29202534302,
      29328818855, 29595504104, 29801478661, 29913132744, 30094269963, 30325389529, 30496490480,
      30653750395, 30846923422, 31031138714, 31235411549, 31507775328, 31838502775, 32237321167,
      32684775948, 33210048952, 33822867456,
    ],
    source: [
      13851269530, 13982405971, 13976291276, 14009484098, 14157672927, 14241661800, 14238102660,
      14313752933, 14447581185, 14497067445, 14516527750, 14616554305, 14722394559, 14758572877,
      14807143859, 14909715108, 14988936092, 15031879970, 15101548131, 15190440272, 15256248330,
      15316732912, 15391030231, 15461882266, 15296892668, 15076906539, 14809780524, 14487657977,
      14126252192, 13701993227, 13207024435,
    ],
  },
};

/** The snapshot each period starts from (index into the arrays above). */
export const PERIODS = { '24h': 29, '7d': 23, '30d': 0 };
const LAST = SAMPLE.total.length - 1;
const MAX_STEPS = 14; // desktop/src/overview.rs

// The app's own wording (desktop/ui/i18n.js), Chinese and English.
const TEXT = {
  en: {
    periods: { '24h': '24 hours', '7d': '7 days', '30d': '30 days' },
    periodGroup: 'Period',
    today: 'Today',
    yesterday: 'Yesterday',
    lastSnapshot: 'Last snapshot: {when}',
    past: 'Past {words}',
    pair: 'Snapshot #{a} ({whenA}) → #{b} ({whenB})',
    up: 'Up ',
    down: 'Down ',
    grewFromTo: ' grew from {before} to {after}',
    ofWhich: ', of which ',
    grewBy: ' grew by {size}',
    stop: '.',
    chartCaption: 'Change at each snapshot since the one before ({unit})',
    chartCapped: ' · only the last {shown} of {total} in this period',
    chartLabel: 'Change at each of {n} snapshots: ',
    listJoin: ', ',
    grewTitle: 'Folders that grew',
    shrankTitle: 'Folders that shrank',
    folder: 'Folder',
    before: 'Before',
    now: 'Now',
    change: 'Change',
    count: (n, delta) => `${n} ${n === 1 ? 'folder' : 'folders'} · ${delta}`,
    footSnapshot: 'Snapshot #{id} · {when} · took {time}',
    seconds: '{s} s',
    footCounts: '{dirs} folders · {files} files',
  },
  zh: {
    periods: { '24h': '24 小时', '7d': '7 天', '30d': '30 天' },
    periodGroup: '时间范围',
    today: '今天',
    yesterday: '昨天',
    lastSnapshot: '上次快照：{when}',
    past: '过去 {words}',
    pair: '快照 #{a}（{whenA}）→ #{b}（{whenB}）',
    up: '多了 ',
    down: '少了 ',
    grewFromTo: ' 从 {before} 增长到 {after}',
    ofWhich: '，其中 ',
    grewBy: ' 多了 {size}',
    stop: '。',
    chartCaption: '每次快照相比上一次的变化（{unit}）',
    chartCapped: ' · 只画最近 {shown} 次，这段时间共 {total} 次',
    chartLabel: '{n} 次快照的变化：',
    listJoin: '，',
    grewTitle: '变大的目录',
    shrankTitle: '变小的目录',
    folder: '目录',
    before: '之前',
    now: '现在',
    change: '变化',
    count: (n, delta) => `${n} 个 · ${delta}`,
    footSnapshot: '快照 #{id} · {when} · 用时 {time}',
    seconds: '{s} 秒',
    footCounts: '{dirs} 个目录 · {files} 个文件',
  },
};

const fill = (template, values) => template.replace(/\{(\w+)\}/g, (_, key) => values[key]);
const esc = (text) => String(text).replace(/&/g, '&amp;').replace(/</g, '&lt;').replace(/"/g, '&quot;');

// ── formatting (base 1024, one decimal, as the app and the CLI do) ──

const UNITS = ['B', 'KB', 'MB', 'GB', 'TB', 'PB'];

function unitIndex(bytes) {
  let value = bytes;
  let unit = 0;
  while (value >= 1024 && unit < UNITS.length - 1) {
    value /= 1024;
    unit += 1;
  }
  return unit;
}

function formatSize(bytes) {
  if (bytes < 1024) return `${bytes} B`;
  const unit = unitIndex(bytes);
  return `${(bytes / 1024 ** unit).toFixed(1)} ${UNITS[unit]}`;
}

function formatDelta(delta) {
  if (delta === 0) return '0 B';
  return `${delta > 0 ? '+' : '−'}${formatSize(Math.abs(delta))}`;
}

/** `bytes` in the unit `like` would be shown in: a figure that counts up keeps one unit. */
export function formatSizeAs(bytes, like) {
  const unit = unitIndex(like);
  if (unit === 0) return `${Math.round(bytes)} B`;
  return `${(bytes / 1024 ** unit).toFixed(1)} ${UNITS[unit]}`;
}

const pad2 = (n) => String(n).padStart(2, '0');

/** The day of snapshot `index`: the last one is "today", as in the screenshots (14 December). */
function formatDay(index, T) {
  const ago = LAST - index;
  if (ago === 0) return T.today;
  if (ago === 1) return T.yesterday;
  const date = new Date(Date.UTC(2026, 11, 14 - ago));
  return `${pad2(date.getUTCMonth() + 1)}/${pad2(date.getUTCDate())}`;
}

const formatWhen = (index, T) => `${formatDay(index, T)} 02:00`;

// ── the comparison ──

function compare(period) {
  const from = PERIODS[period];
  const changes = Object.entries(SAMPLE.folders)
    .map(([name, sizes]) => ({ name, before: sizes[from], after: sizes[LAST], delta: sizes[LAST] - sizes[from] }))
    .filter((entry) => entry.delta !== 0);
  const steps = [];
  for (let index = from + 1; index <= LAST; index += 1) {
    steps.push({ index, delta: SAMPLE.total[index] - SAMPLE.total[index - 1] });
  }
  return {
    from,
    before: SAMPLE.total[from],
    after: SAMPLE.total[LAST],
    delta: SAMPLE.total[LAST] - SAMPLE.total[from],
    grew: changes.filter((e) => e.delta > 0).sort((a, b) => b.delta - a.delta),
    shrank: changes.filter((e) => e.delta < 0).sort((a, b) => a.delta - b.delta),
    steps: steps.slice(-MAX_STEPS),
    totalSteps: steps.length,
  };
}

// ── the pieces ──

function heroText(result, period, T) {
  const caption =
    `${fill(T.past, { words: T.periods[period] })} · ` +
    fill(T.pair, { a: result.from + 1, whenA: formatWhen(result.from, T), b: LAST + 1, whenB: formatWhen(LAST, T) });
  const top = result.grew[0];
  const summary =
    `<span class="app-mono">${esc(SAMPLE.root)}</span>` +
    fill(T.grewFromTo, { before: formatSize(result.before), after: formatSize(result.after) }) +
    T.ofWhich +
    `<strong>${esc(top.name)}</strong>` +
    fill(T.grewBy, { size: formatSize(top.delta) }) +
    T.stop;
  return (
    `<div class="app-hero-text">` +
    `<div class="app-quiet">${esc(caption)}</div>` +
    `<p class="app-title">${T.up}<span class="app-grow" data-count data-zero="${formatSizeAs(0, result.delta)}">${formatSize(result.delta)}</span></p>` +
    `<p class="app-summary">${summary}</p>` +
    `</div>`
  );
}

function chart(result, T) {
  const steps = result.steps;
  const maxUp = Math.max(0, ...steps.map((s) => s.delta));
  const maxDown = Math.max(0, ...steps.map((s) => -s.delta));
  const unit = unitIndex(Math.max(maxUp, maxDown));
  const divisor = 1024 ** unit;

  let caption = fill(T.chartCaption, { unit: UNITS[unit] });
  if (result.totalSteps > steps.length) {
    caption += fill(T.chartCapped, { shown: steps.length, total: result.totalSteps });
  }

  // Share the height between growth and shrinkage by what each needs.
  const height = 108;
  const least = 16;
  let up = height - least;
  let down = least;
  if (maxUp > 0 && maxDown > 0) {
    down = Math.min(height - least, Math.max(least, Math.round((height * maxDown) / (maxUp + maxDown))));
    up = height - down;
  } else if (maxDown > 0) {
    up = least;
    down = height - least;
  }
  const scale = Math.min(maxUp > 0 ? (up - 4) / maxUp : Infinity, maxDown > 0 ? (down - 4) / maxDown : Infinity);

  const label = (delta) => {
    if (delta === 0) return '0';
    const value = Math.abs(delta) / divisor;
    const digits = unit === 0 || value >= 100 ? 0 : 1;
    return `${delta > 0 ? '+' : '−'}${value.toFixed(digits)}`;
  };

  // --i and --row (in the tables) only number the pieces, for the order they grow in.
  const columns = steps
    .map((step, i) => {
      const tone = step.delta > 0 ? 'app-grow' : step.delta < 0 ? 'app-shrink' : '';
      const bar = `<div class="app-chart-bar ${tone}" style="height:${Math.max(2, Math.round(Math.abs(step.delta) * scale))}px"></div>`;
      return (
        `<div class="app-chart-col" style="--i:${i}">` +
        `<div class="app-chart-value ${tone}">${label(step.delta)}</div>` +
        `<div class="app-chart-up">${step.delta > 0 ? bar : ''}</div>` +
        `<div class="app-chart-down">${step.delta < 0 ? bar : ''}</div>` +
        `<div class="app-chart-label">${formatDay(step.index, T)}</div>` +
        `</div>`
      );
    })
    .join('');

  const spoken =
    fill(T.chartLabel, { n: steps.length }) +
    steps.map((s) => `${formatDay(s.index, T)} ${formatDelta(s.delta)}`).join(T.listJoin);

  return (
    `<div class="app-chart-block">` +
    `<div class="app-quiet">${esc(caption)}</div>` +
    `<div class="app-chart${steps.length > 8 ? ' is-dense' : ''}" role="img" aria-label="${esc(spoken)}" ` +
    `style="--up:${up}px;--down:${down}px">${columns}</div>` +
    `</div>`
  );
}

function table(kind, entries, T) {
  const tone = kind === 'grew' ? 'app-grow' : 'app-shrink';
  const total = entries.reduce((sum, entry) => sum + entry.delta, 0);
  const biggest = Math.abs(entries[0].delta);
  const rows = entries
    .map((entry, row) => {
      const share = Math.max(2, Math.round((Math.abs(entry.delta) / biggest) * 100));
      return (
        `<tr style="--row:${row}">` +
        `<th scope="row"><div class="app-dir"><span class="app-dir-name">${esc(entry.name)}</span>` +
        `<div class="app-track"><div class="app-fill ${tone}" style="width:${share}%"></div></div></div></th>` +
        `<td>${formatSize(entry.before)}</td>` +
        `<td>${formatSize(entry.after)}</td>` +
        `<td class="app-delta ${tone}">${formatDelta(entry.delta)}</td>` +
        `</tr>`
      );
    })
    .join('');
  return (
    `<section class="app-card">` +
    `<div class="app-card-head">` +
    `<h3 class="app-card-title">${kind === 'grew' ? T.grewTitle : T.shrankTitle}</h3>` +
    `<span class="app-num ${tone}">${T.count(entries.length, formatDelta(total))}</span>` +
    `</div>` +
    `<table class="app-t"><thead><tr>` +
    `<th scope="col" class="app-col-dir">${T.folder}</th>` +
    `<th scope="col" class="app-col-size">${T.before}</th>` +
    `<th scope="col" class="app-col-size">${T.now}</th>` +
    `<th scope="col" class="app-col-delta">${T.change}</th>` +
    `</tr></thead><tbody>${rows}</tbody></table>` +
    `</section>`
  );
}

/** Everything under the toolbar: it changes with the period. */
export function renderBody(lang, period) {
  const T = TEXT[lang];
  const result = compare(period);
  const foot =
    `<span>${esc(
      fill(T.footSnapshot, {
        id: LAST + 1,
        when: formatWhen(LAST, T),
        time: fill(T.seconds, { s: Math.round(SAMPLE.latest.tookMs / 1000) }),
      }),
    )}</span>` +
    `<span>${fill(T.footCounts, {
      dirs: SAMPLE.latest.dirs.toLocaleString('en-US'),
      files: SAMPLE.latest.files.toLocaleString('en-US'),
    })}</span>`;
  return (
    `<div class="app-hero">${heroText(result, period, T)}${chart(result, T)}</div>` +
    `<div class="app-tables">${table('grew', result.grew, T)}${table('shrank', result.shrank, T)}</div>` +
    `<div class="app-foot">${foot}</div>`
  );
}

/**
 * What the page needs to count the big figure up in step with the bars:
 * the change over the period, in bytes, and the change each drawn bar stands for.
 */
export function growth(period) {
  const result = compare(period);
  return { delta: result.delta, label: formatSize(result.delta), bars: result.steps.map((step) => step.delta) };
}

/** One sentence for screen readers when the period changes. */
export function describe(lang, period) {
  const T = TEXT[lang];
  const result = compare(period);
  const top = result.grew[0];
  return (
    `${fill(T.past, { words: T.periods[period] })}${T.listJoin}${T.up}${formatSize(result.delta)}${T.ofWhich.trim()} ` +
    `${top.name}${fill(T.grewBy, { size: formatSize(top.delta) })}${T.stop}`
  );
}

/** The whole page: toolbar and body, with `period` chosen. */
export function renderOverview(lang, period = '7d') {
  const T = TEXT[lang];
  const buttons = Object.keys(PERIODS)
    .map(
      (id) =>
        `<button type="button" data-period="${id}" aria-pressed="${id === period}">${T.periods[id]}</button>`,
    )
    .join('');
  return (
    `<div class="app-toolbar">` +
    `<div class="app-root">` +
    `<svg width="16" height="16" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" stroke-linejoin="round" aria-hidden="true"><path d="M3 6h6l2 2h10v11H3z"/></svg>` +
    `<span class="app-mono">${esc(SAMPLE.root)}</span>` +
    `</div>` +
    `<div class="app-segmented" role="group" aria-label="${T.periodGroup}">${buttons}</div>` +
    `<span class="app-quiet app-toolbar-right">${esc(fill(T.lastSnapshot, { when: formatWhen(LAST, T) }))}</span>` +
    `</div>` +
    `<div class="app-body" data-app-body>${renderBody(lang, period)}</div>`
  );
}
