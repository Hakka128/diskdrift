'use strict';

// Drive overview page: every drive, how full it is, how fast it is filling
// up, and the tracked directories on it. Uses the helpers and `state` from
// app.js.

const DRIVE_WINDOWS = [7, 30, 90];
const STORE_DRIVE_WINDOW = 'diskdrift.driveWindow';
const DAY_MS = 86_400_000;
const SVG_NS = 'http://www.w3.org/2000/svg';

const drv = {
  page: null, // last `drives` document
  error: null,
  seq: 0,
  window: DRIVE_WINDOWS.includes(Number(recall(STORE_DRIVE_WINDOW))) ? Number(recall(STORE_DRIVE_WINDOW)) : 30,
};

async function loadDrives({ quiet = false } = {}) {
  const seq = ++drv.seq;
  if (!quiet) $('dr-content').classList.add('is-busy');
  try {
    const page = await tauri.core.invoke('drives', { windowDays: drv.window });
    if (seq !== drv.seq) return;
    drv.page = page;
    drv.error = null;
  } catch (err) {
    if (seq !== drv.seq) return;
    drv.error = String(err);
  }
  $('dr-content').classList.remove('is-busy');
  renderDrives();
}

function chooseDriveWindow(days) {
  drv.window = days;
  remember(STORE_DRIVE_WINDOW, String(days));
  renderDriveWindow();
  loadDrives();
}

function renderDriveWindow() {
  for (const button of $('dr-window').querySelectorAll('button')) {
    button.setAttribute('aria-pressed', String(Number(button.dataset.days) === drv.window));
  }
}

// ── wording ──────────────────────────────────────────────────────────

function driveName(drive) {
  if (drive.label) return `${drive.label} (${drive.drive})`;
  if (drive.kind === 'removable') return t('可移动磁盘 ({drive})', { drive: drive.drive });
  return t('本地磁盘 ({drive})', { drive: drive.drive });
}

/** `C` for drive `C:`, as in "C 盘". */
function driveLetter(drive) {
  return drive.drive.replace(/:$/, '');
}

function daysUntil(iso, now) {
  return Math.max(0, Math.round((new Date(iso) - now) / DAY_MS));
}

function monthDay(iso) {
  return formatDate(iso, new Date());
}

function shortDay(iso) {
  const date = new Date(iso);
  return `${date.getMonth() + 1}/${date.getDate()}`;
}

/** "约 46 天后满" / "约 5 年后满", or null when it is not filling up. */
function fullIn(drive, now) {
  const at = drive.forecast && drive.forecast.full_at;
  if (!at) return null;
  const days = daysUntil(at, now);
  return days <= 730
    ? { number: t('{n} 天', { n: days }), days }
    : { number: t('{n} 年', { n: Math.round(days / 365) }), days };
}

/** Free space at the start and the end of the drive's line. */
function freeChange(drive) {
  const h = drive.history;
  if (h.length < 2) return null;
  return { first: h[0].free_bytes, last: h[h.length - 1].free_bytes, from: h[0].at };
}

/** The drive the page leads with: the one that fills up soonest, else the first one. */
function leadDrive(drives, now) {
  const connected = drives.filter((d) => d.connected);
  const filling = connected
    .filter((d) => fullIn(d, now))
    .sort((a, b) => new Date(a.forecast.full_at) - new Date(b.forecast.full_at));
  return filling[0] || connected[0] || null;
}

// ── rendering ────────────────────────────────────────────────────────

function renderDrives() {
  const { page, error } = drv;
  const lead = page ? leadDrive(page.drives, new Date(page.now)) : null;
  $('dr-error').hidden = !error && Boolean(lead);
  $('dr-content').hidden = Boolean(error) || !lead;
  if (error) {
    $('dr-error-text').textContent = error;
    return;
  }
  if (!page) return;
  if (!lead) {
    $('dr-error-text').textContent = t('这台电脑上读不到磁盘的容量。');
    return;
  }
  const now = new Date(page.now);
  renderDriveWindow();
  renderLead(lead, now);
  renderSplit(lead);
  renderFreeChart(lead);
  renderDriveCards(page.drives, now);
  renderTrackedRows(page.drives);
}

function renderLead(drive, now) {
  $('dr-caption').textContent = t('{drive} · 按最近 {n} 天的速度', { drive: driveName(drive), n: drv.window });
  const full = fullIn(drive, now);
  const change = freeChange(drive);
  const title = $('dr-title');
  if (full) {
    title.replaceChildren(t('大约 '), el('span', { class: 'grow', text: full.number }), t('后满'));
    const perDay = formatSize(Math.round(-drive.forecast.free_bytes_per_day));
    $('dr-summary').textContent =
      t('剩余空间从 {from} 降到 {to}，平均每天少 {perDay}。', {
        from: formatSize(change.first),
        to: formatSize(change.last),
        perDay,
      }) +
      t('按这个速度，{letter} 盘会在 {day}前后用完。', {
        letter: driveLetter(drive),
        day: monthDay(drive.forecast.full_at),
      });
  } else if (drive.forecast) {
    title.textContent = t('暂时不会满');
    const grew = change.last - change.first;
    const free = formatSize(drive.free_bytes);
    $('dr-summary').textContent =
      grew > 0
        ? t('最近 {n} 天，剩余空间多了 {size}，现在还剩 {free}。', { n: drv.window, size: formatSize(grew), free })
        : t('最近 {n} 天，剩余空间没有变少，现在还剩 {free}。', { n: drv.window, free });
  } else {
    title.replaceChildren(t('还剩 '), el('span', { class: 'grow', text: formatSize(drive.free_bytes) }));
    $('dr-summary').textContent = t('一共 {size}。要再拍几次快照，才估计得出多久会满。', {
      size: formatSize(drive.total_bytes),
    });
  }
}

/** One bar for the lead drive: tracked directories, the rest in use, free. */
function renderSplit(drive) {
  const total = drive.total_bytes || 0;
  const free = drive.free_bytes || 0;
  const used = Math.max(0, total - free);
  const tracked = Math.min(used, drive.tracked_bytes);
  const other = used - tracked;
  $('dr-split').hidden = total === 0;
  if (total === 0) return;

  const trackedName =
    drive.tracked.length === 1 ? drive.tracked[0].root : t('追踪的 {n} 个目录', { n: drive.tracked.length });
  const parts = [
    { bytes: tracked, tone: 'split-tracked', name: trackedName, mono: drive.tracked.length === 1 },
    { bytes: other, tone: 'split-other', name: drive.tracked.length ? t('不在追踪的目录里') : t('已用') },
    { bytes: free, tone: 'split-free', name: t('剩余') },
  ].filter((p) => p.bytes > 0);

  const bar = $('dr-split-bar');
  bar.replaceChildren(
    ...parts.map((p) => {
      const segment = el('div', { class: `split-part ${p.tone}` });
      segment.style.flexGrow = String(p.bytes);
      return segment;
    }),
  );
  bar.setAttribute(
    'aria-label',
    t('{drive} {size}：', { drive: driveName(drive), size: formatSize(total) }) +
      parts.map((p) => `${p.name} ${formatSize(p.bytes)}`).join(t('，')),
  );
  $('dr-split-legend').replaceChildren(
    ...parts.map((p) =>
      el(
        'span',
        { class: 'split-key' },
        el('span', { class: `split-swatch ${p.tone}` }),
        el('span', { class: p.mono ? 'mono' : null, text: p.name }),
        el('span', { class: 'num', text: formatSize(p.bytes) }),
      ),
    ),
  );

  const button = $('dr-track-drive');
  button.hidden = drive.whole_drive_tracked || !drive.connected;
  button.textContent = t('追踪整个 {letter} 盘', { letter: driveLetter(drive) });
  button.dataset.root = drive.root;
}

function svg(tag, attrs) {
  const node = document.createElementNS(SVG_NS, tag);
  for (const [name, value] of Object.entries(attrs)) node.setAttribute(name, String(value));
  return node;
}

/** Free space over the window as a line, and where it heads at the same rate. */
function renderFreeChart(drive) {
  const history = drive.history;
  const block = $('dr-chart-block');
  block.hidden = history.length < 2;
  if (block.hidden) return;

  const times = history.map((p) => new Date(p.at).getTime());
  const start = times[0];
  const last = times[times.length - 1];
  const lastFree = history[history.length - 1].free_bytes;
  const span = Math.max(last - start, DAY_MS);
  const fullAt = drive.forecast && drive.forecast.full_at ? new Date(drive.forecast.full_at).getTime() : null;
  // Show the way to "full" only when it is not far beyond the history shown.
  const end = fullAt ? Math.min(fullAt, last + Math.max(span, drv.window * DAY_MS)) : last;
  const reachesFull = fullAt !== null && end === fullAt;

  const top = Math.max(...history.map((p) => p.free_bytes)) * 1.15 || 1;
  const unit = unitIndex(top);
  const divisor = 1024 ** unit;
  $('dr-chart-caption').textContent = t('{letter} 盘剩余空间（{unit}）', { letter: driveLetter(drive), unit: UNITS[unit] });

  const x = (t) => ((t - start) / (end - start || 1)) * 300;
  const y = (free) => 100 - (free / top) * 100;
  const line = history.map((p, i) => `${i ? 'L' : 'M'}${x(times[i]).toFixed(2)},${y(p.free_bytes).toFixed(2)}`).join(' ');

  const chart = $('dr-chart');
  const plot = svg('svg', { viewBox: '0 0 300 100', preserveAspectRatio: 'none', class: 'free-plot', 'aria-hidden': 'true' });
  plot.append(
    svg('path', { d: `${line} L${x(last).toFixed(2)},100 L0,100 Z`, class: 'free-area' }),
    svg('path', { d: line, class: 'free-line', 'vector-effect': 'non-scaling-stroke' }),
  );
  if (end > last) {
    const perMs = drive.forecast.free_bytes_per_day / DAY_MS;
    const endFree = Math.max(0, lastFree + perMs * (end - last));
    plot.append(
      svg('path', {
        d: `M${x(last).toFixed(2)},${y(lastFree).toFixed(2)} L${x(end).toFixed(2)},${y(endFree).toFixed(2)}`,
        class: 'free-projection',
        'vector-effect': 'non-scaling-stroke',
      }),
      svg('path', { d: `M${x(last).toFixed(2)},0 L${x(last).toFixed(2)},100`, class: 'free-today', 'vector-effect': 'non-scaling-stroke' }),
    );
  }

  const scaleLabel = (value, at) => {
    const label = el('div', { class: 'free-scale num', text: (value / divisor).toFixed(value / divisor >= 100 ? 0 : 1) });
    label.style.top = at;
    return label;
  };
  const badge = el('div', { class: 'free-badge num', text: formatSize(lastFree) });
  badge.style.left = `${(x(last) / 3).toFixed(2)}%`;
  badge.style.top = `${y(lastFree).toFixed(2)}%`;
  chart.replaceChildren(
    el('div', { class: 'free-mid' }),
    plot,
    scaleLabel(top, '0'),
    scaleLabel(top / 2, 'calc(50% - 18px)'),
    badge,
  );
  chart.setAttribute('role', 'img');
  chart.setAttribute(
    'aria-label',
    t('{letter} 盘剩余空间从 {from} 变到 {to}', {
      letter: driveLetter(drive),
      from: formatSize(history[0].free_bytes),
      to: formatSize(lastFree),
    }) + (reachesFull ? t('，按同样速度约 {day}用完', { day: monthDay(drive.forecast.full_at) }) : ''),
  );

  const axis = $('dr-chart-axis');
  const today = el('span', { class: 'free-axis-today', text: end > last ? t('今天') : '' });
  today.style.left = `${(x(last) / 3).toFixed(2)}%`;
  axis.replaceChildren(
    el('span', { class: 'free-axis-start', text: shortDay(history[0].at) }),
    today,
    el('span', {
      class: `free-axis-end${reachesFull ? ' grow' : ''}`,
      text: reachesFull
        ? t('约 {day} 满', { day: shortDay(drive.forecast.full_at) })
        : end > last
          ? shortDay(new Date(end).toISOString())
          : t('今天'),
    }),
  );
}

function renderDriveCards(drives, now) {
  $('dr-cards').replaceChildren(
    ...drives.map((drive) => {
      const total = drive.total_bytes;
      const free = drive.free_bytes;
      const used = total != null && free != null ? total - free : null;
      const share = used != null && total ? used / total : 0;
      const full = drive.connected ? fullIn(drive, now) : null;
      const tight = share >= 0.85 || (full && full.days <= 90);
      const change = freeChange(drive);

      const head = el(
        'div',
        { class: 'drive-head' },
        el('h3', { class: 'drive-name', text: driveName(drive) }),
        el('span', { class: 'quiet num', text: total != null ? formatSize(total) : '' }),
      );
      const bar = el('div', {
        class: 'drive-track',
        role: 'img',
        'aria-label': t('已用 {pct}%', { pct: Math.round(share * 100) }),
      });
      const fill = el('div', { class: `drive-fill${tight ? ' is-tight' : ''}${drive.connected ? '' : ' is-away'}` });
      fill.style.width = `${(share * 100).toFixed(1)}%`;
      bar.append(fill);
      const figures = el(
        'div',
        { class: 'drive-figures num' },
        el('span', { text: used != null ? t('已用 {size}', { size: formatSize(used) }) : t('没有记录') }),
        el('span', { text: free != null ? t('剩余 {size}', { size: formatSize(free) }) : '' }),
      );

      let left;
      let right;
      if (!drive.connected) {
        left = el('span', { text: t('未连接') });
        right = el('span', {
          text: drive.measured_at ? t('上次连接：{day}', { day: monthDay(drive.measured_at) }) : '',
        });
      } else {
        left = el('span', {
          class: 'num',
          text: change
            ? t('{n} 天 剩余 {delta}', { n: drv.window, delta: formatDelta(change.last - change.first) })
            : '',
        });
        right = full
          ? el('span', { class: `drive-status${tight ? ' grow' : ''}`, text: t('约 {number}后满', { number: full.number }) })
          : el('span', { class: 'drive-status', text: drive.forecast ? t('暂时不会满') : '' });
      }
      return el(
        'article',
        { class: `drive-card${drive.connected ? '' : ' is-away'}` },
        head,
        bar,
        figures,
        el('div', { class: 'drive-foot' }, left, right),
      );
    }),
  );
}

function renderTrackedRows(drives) {
  const rows = [];
  for (const drive of drives) {
    for (const tracked of drive.tracked) {
      const change = tracked.change_7d_bytes;
      const tone = change > 0 ? 'grow' : change < 0 ? 'shrink' : '';
      const open = el('button', { type: 'button', class: 'link-button mono', text: tracked.root });
      open.addEventListener('click', () => {
        selectRoot(tracked.root);
        showView('overview');
      });
      rows.push(
        el(
          'tr',
          {},
          el('th', { scope: 'row' }, open),
          el('td', { class: 'cell-left', text: drive.drive }),
          el('td', { text: formatSize(tracked.size_bytes) }),
          el('td', {
            class: change == null || change === 0 ? 'absent' : `delta ${tone}`,
            text: change == null ? '—' : change === 0 ? t('没有变化') : formatDelta(change),
          }),
          el('td', {
            text: drive.total_bytes ? `${Math.round((tracked.size_bytes / drive.total_bytes) * 100)}%` : '—',
          }),
        ),
      );
    }
  }
  if (!rows.length) {
    rows.push(el('tr', {}, el('td', { class: 'none', colspan: '5', text: t('还没有追踪任何目录。') })));
  }
  $('dr-rows').replaceChildren(...rows);
}

/** 7 / 30 / 90 天: how much history the forecast goes by. */
function buildDriveWindows() {
  $('dr-window').replaceChildren(
    ...DRIVE_WINDOWS.map((days) => {
      const button = el('button', { type: 'button', 'data-days': String(days), text: t('{n} 天', { n: days }) });
      button.addEventListener('click', () => chooseDriveWindow(days));
      return button;
    }),
  );
  renderDriveWindow();
}

function initDrives() {
  buildDriveWindows();
  $('dr-track-drive').addEventListener('click', (event) => {
    const root = event.currentTarget.dataset.root;
    if (root) startSnapshot(root);
  });
  $('dr-add').addEventListener('click', async () => {
    const current = state.data && state.data.current;
    const picked = await pickFolder(current ? current.root : null);
    if (picked) startSnapshot(picked);
  });
}
