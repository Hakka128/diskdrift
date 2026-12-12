'use strict';

// DiskDrift desktop — page logic.
//
// Plain script: no framework, no build step, nothing fetched from the network.
// Everything read from disk (directory names, paths) is inserted as text,
// never as HTML.

const tauri = window.__TAURI__;

const RANGES = [
  { id: '24h', words: '24 小时' },
  { id: '7d', words: '7 天' },
  { id: '30d', words: '30 天' },
];
const TABLE_PREVIEW_ROWS = 8;
const STORE_ROOT = 'diskdrift.root';
const STORE_SINCE = 'diskdrift.since';
const UNITS = ['B', 'KB', 'MB', 'GB', 'TB', 'PB'];

const state = {
  root: recall(STORE_ROOT),
  since: RANGES.some((r) => r.id === recall(STORE_SINCE)) ? recall(STORE_SINCE) : '7d',
  data: null, // last `overview` document
  error: null, // message when `overview` failed
  scan: null, // { path, visited } while a snapshot is running
  expanded: { grew: false, shrank: false },
  firstRoot: null, // folder offered for the very first snapshot
  askedSuggestion: false,
  loadSeq: 0,
};

// ── small helpers ────────────────────────────────────────────────────

const $ = (id) => document.getElementById(id);

function el(tag, attrs, ...children) {
  const node = document.createElement(tag);
  for (const [name, value] of Object.entries(attrs || {})) {
    if (value == null || value === false) continue;
    if (name === 'class') node.className = value;
    else if (name === 'text') node.textContent = value;
    else node.setAttribute(name, value === true ? '' : value);
  }
  node.append(...children.filter((child) => child != null));
  return node;
}

function recall(key) {
  try {
    return window.localStorage.getItem(key);
  } catch {
    return null;
  }
}

function remember(key, value) {
  try {
    window.localStorage.setItem(key, value);
  } catch {
    // Remembering the last choice is a convenience only.
  }
}

// ── formatting (same size convention as the CLI: base 1024, one decimal) ──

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

function formatCount(n) {
  return n.toLocaleString('en-US');
}

const pad2 = (n) => String(n).padStart(2, '0');

function daysAgo(date, now) {
  const day = new Date(date.getFullYear(), date.getMonth(), date.getDate());
  const today = new Date(now.getFullYear(), now.getMonth(), now.getDate());
  return Math.round((today - day) / 86_400_000);
}

function formatDay(iso, now) {
  const date = new Date(iso);
  const ago = daysAgo(date, now);
  if (ago === 0) return '今天';
  if (ago === 1) return '昨天';
  const monthDay = `${pad2(date.getMonth() + 1)}/${pad2(date.getDate())}`;
  return date.getFullYear() === now.getFullYear() ? monthDay : `${date.getFullYear()}/${monthDay}`;
}

function formatTime(iso) {
  const date = new Date(iso);
  return `${pad2(date.getHours())}:${pad2(date.getMinutes())}`;
}

function formatWhen(iso, now) {
  return `${formatDay(iso, now)} ${formatTime(iso)}`;
}

function formatDuration(ms) {
  if (ms < 950) return `${Math.max(0.1, ms / 1000).toFixed(1)} 秒`;
  const total = Math.round(ms / 1000);
  if (total < 60) return `${total} 秒`;
  const seconds = total % 60;
  const minutes = Math.floor(total / 60);
  return seconds === 0 ? `${minutes} 分钟` : `${minutes} 分 ${seconds} 秒`;
}

/** A span between two snapshots, in the coarsest unit that reads naturally. */
function formatSpan(ms) {
  const minutes = Math.round(ms / 60_000);
  if (minutes < 60) return `${Math.max(1, minutes)} 分钟`;
  const hours = Math.round(ms / 3_600_000);
  if (hours < 48) return `${hours} 小时`;
  return `${Math.round(ms / 86_400_000)} 天`;
}

/** A direct child's name: its path without the root prefix. */
function childName(path, root) {
  if (path.startsWith(root)) {
    const rest = path.slice(root.length).replace(/^[\\/]+/, '');
    if (rest) return rest;
  }
  return path;
}

// ── data ─────────────────────────────────────────────────────────────

/**
 * Fetch the overview for the selected root and range. Comparing two snapshots
 * of a large tree takes a moment, so a visible load dims the page meanwhile;
 * `quiet` loads (background refreshes) change nothing until they land.
 */
async function load({ quiet = false } = {}) {
  const seq = ++state.loadSeq;
  if (!quiet) $('ov-content').classList.add('is-busy');
  try {
    const data = await tauri.core.invoke('overview', { root: state.root, since: state.since });
    if (seq !== state.loadSeq) return;
    state.data = data;
    state.error = null;
    if (data.current) {
      state.root = data.current.root;
      remember(STORE_ROOT, state.root);
    }
  } catch (err) {
    if (seq !== state.loadSeq) return;
    state.error = String(err);
  }
  $('ov-content').classList.remove('is-busy');
  render();
}

async function pickFolder(startDir) {
  try {
    return await tauri.core.invoke('pick_folder', { startDir: startDir || null });
  } catch (err) {
    showBanner('error', `打不开选择目录的窗口：${err}`);
    return null;
  }
}

async function startSnapshot(path) {
  if (state.scan || !path) return;
  state.scan = { path, visited: 0 };
  hideBanner();
  renderScan();

  const progress = new tauri.core.Channel();
  progress.onmessage = (visited) => {
    if (!state.scan) return;
    state.scan.visited = visited;
    renderScan();
  };

  try {
    const report = await tauri.core.invoke('take_snapshot', { path, onProgress: progress });
    state.root = report.root;
    remember(STORE_ROOT, report.root);
    state.expanded = { grew: false, shrank: false };
    showBanner(
      'ok',
      `快照 #${report.snapshot_id} 已保存：${formatSize(report.total_size_bytes)}，` +
        `${formatCount(report.dir_count)} 个目录，用时 ${formatDuration(report.scan_duration_ms)}。`,
    );
  } catch (err) {
    showBanner('error', `快照没有成功：${err}`);
  } finally {
    state.scan = null;
    renderScan();
    await load();
  }
}

// ── rendering ────────────────────────────────────────────────────────

function render() {
  const { data, error } = state;
  renderSidebar();

  $('ov-loading').hidden = Boolean(data || error);
  $('ov-error').hidden = !error;
  $('ov-empty').hidden = Boolean(error) || !data || Boolean(data.current);
  $('ov-content').hidden = Boolean(error) || !data || !data.current;

  if (error) {
    $('ov-error-text').textContent = error;
  } else if (data && data.current) {
    renderContent(data.current);
  } else if (data) {
    renderEmpty();
  }
  renderScan();
}

function renderSidebar() {
  const status = state.data && state.data.status;
  let text = '';
  if (status && status.initialized) {
    text = `${formatCount(status.snapshot_count)} 个快照 · 数据库 ${formatSize(status.database_size_bytes)}`;
  } else if (status) {
    text = '还没有快照';
  }
  $('db-summary').textContent = text;
}

function renderEmpty() {
  $('first-root-path').textContent = state.firstRoot || '还没有选';
  $('first-root-pick').textContent = state.firstRoot ? '换一个目录…' : '选择目录…';
  if (state.firstRoot || state.askedSuggestion) return;

  state.askedSuggestion = true;
  tauri.core
    .invoke('suggested_root')
    .then((suggested) => {
      if (suggested && !state.firstRoot) {
        state.firstRoot = suggested;
        render();
      }
    })
    .catch(() => {});
}

function renderScan() {
  const scanning = Boolean(state.scan);
  const current = state.data && state.data.current;
  let progress = '';
  if (scanning) {
    const elsewhere = current && state.scan.path !== current.root ? ` ${state.scan.path}` : '';
    progress = state.scan.visited
      ? `正在扫描${elsewhere}，已看过 ${formatCount(state.scan.visited)} 项…`
      : `正在扫描${elsewhere}…`;
  }

  const now = $('snapshot-now');
  now.disabled = scanning;
  now.textContent = scanning ? '正在快照…' : '立即快照';
  $('scan-status').textContent = scanning
    ? progress
    : current
      ? `上次快照：${formatWhen(current.latest.created_at, new Date())}`
      : '';

  const first = $('first-snapshot');
  first.disabled = scanning || !state.firstRoot;
  first.textContent = scanning ? '正在快照…' : '拍第一张快照';
  $('first-root-pick').disabled = scanning;
  $('first-progress').textContent = progress;
}

function renderRange() {
  for (const button of $('range').children) {
    button.setAttribute('aria-pressed', String(button.dataset.since === state.since));
  }
}

function renderContent(current) {
  const now = new Date();
  $('root-path').textContent = current.root;
  const rootButton = $('root-button');
  rootButton.title = current.root;
  rootButton.setAttribute('aria-label', `切换根目录，当前 ${current.root}`);
  renderRange();

  const comparison = current.comparison;
  $('chart-block').hidden = !comparison;
  $('tables').hidden = !comparison;
  if (comparison) {
    renderHero(current, comparison.diff, now);
    renderChart(comparison, now);
    renderTable('grew', comparison.diff.grew, current.root);
    renderTable('shrank', comparison.diff.shrank, current.root);
  } else {
    renderSingle(current, now);
  }
  renderFoot(current.latest, now);
}

/** A root with one snapshot: show what is known, say what is missing. */
function renderSingle(current, now) {
  const latest = current.latest;
  $('hero-caption').textContent =
    `只有一张快照 · #${latest.snapshot_id} · ${formatWhen(latest.created_at, now)}`;
  $('hero-title').replaceChildren(`现在 ${formatSize(latest.total_size_bytes)}`);
  $('hero-summary').replaceChildren(
    el('span', { class: 'mono', text: current.root }),
    ' 只有这一张快照，还比不出变化。过一段时间再点“立即快照”，这里就会列出变大和变小的目录。',
  );
}

/** What the compared pair actually covers, said honestly. */
function describeWindow(diff, now) {
  const words = RANGES.find((r) => r.id === state.since).words;
  const before = new Date(diff.before.created_at);
  const after = new Date(diff.after.created_at);
  const span = after - before;
  const since = diff.since;

  if (since && since.used_earliest) {
    return `记录还不到 ${words}，从最早的一张算起`;
  }
  // The window ends at the latest snapshot, which may itself be old.
  const lead = now - after < 86_400_000 ? '过去' : '上次快照之前的';
  if (since && span > since.requested_seconds * 1000 * 1.25) {
    return `${lead} ${formatSpan(span)}（${words}前没有快照，取了更早的一张）`;
  }
  return `${lead} ${words}`;
}

function renderHero(current, diff, now) {
  const pair =
    `快照 #${diff.before.snapshot_id}（${formatWhen(diff.before.created_at, now)}）` +
    `→ #${diff.after.snapshot_id}（${formatWhen(diff.after.created_at, now)}）`;
  $('hero-caption').textContent = `${describeWindow(diff, now)} · ${pair}`;

  const delta = diff.delta_bytes;
  const title = $('hero-title');
  if (delta > 0) {
    title.replaceChildren('多了 ', el('span', { class: 'grow', text: formatSize(delta) }));
  } else if (delta < 0) {
    title.replaceChildren('少了 ', el('span', { class: 'shrink', text: formatSize(-delta) }));
  } else {
    title.replaceChildren('没有变化');
  }

  const before = formatSize(diff.total_before_bytes);
  const after = formatSize(diff.total_after_bytes);
  // A small change on a big tree rounds to the same size on both sides.
  const sameRounded = before === after;
  const parts = [el('span', { class: 'mono', text: current.root })];
  if (delta > 0) {
    parts.push(sameRounded ? ` 现在 ${after}` : ` 从 ${before} 增长到 ${after}`);
    const top = diff.grew[0];
    if (top) {
      parts.push(
        '，其中 ',
        el('strong', { text: childName(top.path, current.root) }),
        ` 多了 ${formatSize(top.delta_bytes)}`,
      );
    }
  } else if (delta < 0) {
    parts.push(sameRounded ? ` 现在 ${after}` : ` 从 ${before} 减少到 ${after}`);
    const top = diff.shrank[0];
    if (top) {
      parts.push(
        '，其中 ',
        el('strong', { text: childName(top.path, current.root) }),
        ` 少了 ${formatSize(-top.delta_bytes)}`,
      );
    }
  } else {
    parts.push(` 还是 ${after}`);
    if (diff.grew.length || diff.shrank.length) parts.push('，里面有增有减，正好抵消');
  }
  parts.push('。');
  $('hero-summary').replaceChildren(...parts);
}

/** One column per snapshot: its change from the snapshot before it. */
function renderChart(comparison, now) {
  const steps = comparison.steps;
  const chart = $('chart');

  const maxUp = Math.max(0, ...steps.map((s) => s.delta_bytes));
  const maxDown = Math.max(0, ...steps.map((s) => -s.delta_bytes));
  const unit = unitIndex(Math.max(maxUp, maxDown));
  const divisor = 1024 ** unit;

  let caption = `每次快照相比上一次的变化（${UNITS[unit]}）`;
  if (comparison.total_steps > steps.length) {
    caption += ` · 只画最近 ${steps.length} 次，这段时间共 ${comparison.total_steps} 次`;
  }
  $('chart-caption').textContent = caption;

  // Share the height between the growth and shrink sides by what they need.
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
  const scale = Math.min(
    maxUp > 0 ? (up - 4) / maxUp : Infinity,
    maxDown > 0 ? (down - 4) / maxDown : Infinity,
  );
  chart.style.setProperty('--up', `${up}px`);
  chart.style.setProperty('--down', `${down}px`);

  const days = steps.map((s) => formatDay(s.created_at, now));
  const sameDayTwice = new Set(days).size < days.length;

  const label = (delta) => {
    if (delta === 0) return '0';
    const value = Math.abs(delta) / divisor;
    const digits = unit === 0 || value >= 100 ? 0 : 1;
    return `${delta > 0 ? '+' : '−'}${value.toFixed(digits)}`;
  };

  const columns = steps.map((step, index) => {
    const delta = step.delta_bytes;
    const tone = delta > 0 ? 'grow' : delta < 0 ? 'shrink' : '';
    const bar = el('div', { class: `chart-bar ${tone}` });
    bar.style.height = `${Math.max(2, Math.round(Math.abs(delta) * scale))}px`;
    return el(
      'div',
      {
        class: 'chart-col',
        title:
          `快照 #${step.snapshot_id} · ${formatWhen(step.created_at, now)}\n` +
          `${formatDelta(delta)}，共 ${formatSize(step.size_bytes)}`,
      },
      el('div', { class: `chart-value ${tone}`, text: label(delta) }),
      el('div', { class: 'chart-up' }, delta > 0 ? bar : null),
      el('div', { class: 'chart-down' }, delta < 0 ? bar : null),
      el('div', { class: 'chart-label', text: days[index] }),
      sameDayTwice ? el('div', { class: 'chart-label', text: formatTime(step.created_at) }) : null,
    );
  });
  chart.replaceChildren(...columns);
  chart.setAttribute(
    'aria-label',
    `${steps.length} 次快照的变化：` +
      steps.map((s) => `${formatWhen(s.created_at, now)} ${formatDelta(s.delta_bytes)}`).join('，'),
  );
}

function renderTable(kind, entries, root) {
  const rows = $(`${kind}-rows`);
  const more = $(`${kind}-more`);
  const tone = kind === 'grew' ? 'grow' : 'shrink';

  if (entries.length === 0) {
    $(`${kind}-count`).textContent = '';
    more.hidden = true;
    const text = kind === 'grew' ? '这段时间没有变大的目录。' : '这段时间没有变小的目录。';
    rows.replaceChildren(el('tr', null, el('td', { class: 'none', colspan: '4', text })));
    return;
  }

  const total = entries.reduce((sum, entry) => sum + entry.delta_bytes, 0);
  $(`${kind}-count`).textContent = `${entries.length} 个 · ${formatDelta(total)}`;

  // Entries arrive sorted, biggest change first.
  const biggest = Math.abs(entries[0].delta_bytes);
  const shown = state.expanded[kind] ? entries : entries.slice(0, TABLE_PREVIEW_ROWS);
  rows.replaceChildren(
    ...shown.map((entry) => {
      const fill = el('div', { class: `fill ${tone}` });
      const share = Math.round((Math.abs(entry.delta_bytes) / biggest) * 100);
      fill.style.width = `${Math.max(2, share)}%`;

      let pill = null;
      if (entry.state === 'added') pill = el('span', { class: 'pill pill-added', text: '新增' });
      if (entry.state === 'removed') pill = el('span', { class: 'pill pill-removed', text: '已删除' });

      const name = el('span', { class: 'dir-name', title: entry.path, text: childName(entry.path, root) });
      return el(
        'tr',
        null,
        el(
          'th',
          { scope: 'row' },
          el('div', { class: 'dir' }, el('div', { class: 'dir-line' }, name, pill), el('div', { class: 'track' }, fill)),
        ),
        entry.state === 'added'
          ? el('td', { class: 'absent', text: '—' })
          : el('td', { text: formatSize(entry.before_size_bytes) }),
        entry.state === 'removed'
          ? el('td', { class: 'absent', text: '—' })
          : el('td', { text: formatSize(entry.after_size_bytes) }),
        el('td', { class: `delta ${tone}`, text: formatDelta(entry.delta_bytes) }),
      );
    }),
  );

  more.hidden = entries.length <= TABLE_PREVIEW_ROWS;
  more.textContent = state.expanded[kind] ? '只看前几个' : `显示全部 ${entries.length} 个`;
}

function renderFoot(latest, now) {
  $('foot-snapshot').textContent =
    `快照 #${latest.snapshot_id} · ${formatWhen(latest.created_at, now)} · 用时 ${formatDuration(latest.scan_duration_ms)}`;
  $('foot-counts').textContent =
    `${formatCount(latest.dir_count)} 个目录 · ${formatCount(latest.file_count)} 个文件`;
  $('foot-skipped').hidden = latest.skipped_count === 0;
  $('foot-skipped-text').textContent = `${formatCount(latest.skipped_count)} 项读取不了，未计入`;
}

// ── banner ───────────────────────────────────────────────────────────

let bannerTimer = null;

function showBanner(kind, text) {
  window.clearTimeout(bannerTimer);
  const banner = $('banner');
  banner.dataset.kind = kind;
  banner.setAttribute('role', kind === 'error' ? 'alert' : 'status');
  $('banner-text').textContent = text;
  banner.hidden = false;
  // Good news leaves on its own; a failure stays until dismissed.
  if (kind === 'ok') bannerTimer = window.setTimeout(hideBanner, 8000);
}

function hideBanner() {
  window.clearTimeout(bannerTimer);
  $('banner').hidden = true;
}

// ── root menu ────────────────────────────────────────────────────────

function selectRoot(root) {
  if (root === state.root) return;
  state.root = root;
  remember(STORE_ROOT, root);
  state.expanded = { grew: false, shrank: false };
  load();
}

function openRootMenu() {
  const { roots, current } = state.data;
  const now = new Date();
  const menu = $('root-menu');

  const items = roots.map((entry) => {
    const item = el(
      'button',
      {
        type: 'button',
        class: 'menu-item',
        role: 'menuitemradio',
        'aria-checked': String(entry.root === current.root),
      },
      el('span', { class: 'mono menu-item-path', text: entry.root }),
      el('span', {
        class: 'menu-item-sub',
        text:
          `${formatCount(entry.snapshot_count)} 个快照 · 上次 ${formatWhen(entry.latest.created_at, now)}` +
          ` · ${formatSize(entry.latest.total_size_bytes)}`,
      }),
    );
    item.addEventListener('click', () => {
      closeRootMenu();
      selectRoot(entry.root);
    });
    return item;
  });

  const add = el(
    'button',
    { type: 'button', class: 'menu-item', role: 'menuitem' },
    el('span', { text: '添加其他目录…' }),
    el('span', { class: 'menu-item-sub', text: '选一个目录，拍下它的第一张快照' }),
  );
  add.disabled = Boolean(state.scan);
  add.addEventListener('click', async () => {
    closeRootMenu();
    const picked = await pickFolder(current.root);
    if (picked) startSnapshot(picked);
  });

  menu.replaceChildren(...items, el('div', { class: 'menu-sep' }), add);
  menu.hidden = false;
  $('root-button').setAttribute('aria-expanded', 'true');
  (items.find((item) => item.getAttribute('aria-checked') === 'true') || add).focus();
}

function closeRootMenu() {
  $('root-menu').hidden = true;
  $('root-button').setAttribute('aria-expanded', 'false');
}

function onRootMenuKey(event) {
  const menu = $('root-menu');
  if (menu.hidden) return;
  if (event.key === 'Escape') {
    closeRootMenu();
    $('root-button').focus();
    return;
  }
  if (event.key !== 'ArrowDown' && event.key !== 'ArrowUp') return;
  event.preventDefault();
  const items = [...menu.querySelectorAll('button:not(:disabled)')];
  const at = items.indexOf(document.activeElement);
  const step = event.key === 'ArrowDown' ? 1 : -1;
  items[(at + step + items.length) % items.length].focus();
}

// ── wiring ───────────────────────────────────────────────────────────

function showView(view) {
  for (const item of document.querySelectorAll('.nav-item')) {
    if (item.dataset.view === view) item.setAttribute('aria-current', 'page');
    else item.removeAttribute('aria-current');
  }
  for (const section of document.querySelectorAll('.view')) {
    section.hidden = section.id !== `view-${view}`;
  }
}

function init() {
  for (const item of document.querySelectorAll('.nav-item')) {
    item.addEventListener('click', () => showView(item.dataset.view));
  }
  $('banner-close').addEventListener('click', hideBanner);

  if (!tauri || !tauri.core) {
    state.error = '这个页面要在 DiskDrift 应用里打开。';
    render();
    $('ov-retry').hidden = true;
    return;
  }

  $('range').replaceChildren(
    ...RANGES.map((range) => {
      const button = el('button', { type: 'button', 'data-since': range.id, text: range.words });
      button.addEventListener('click', () => {
        if (state.since === range.id) return;
        state.since = range.id;
        remember(STORE_SINCE, range.id);
        state.expanded = { grew: false, shrank: false };
        renderRange();
        load();
      });
      return button;
    }),
  );

  $('ov-retry').addEventListener('click', () => load());
  $('snapshot-now').addEventListener('click', () => {
    const current = state.data && state.data.current;
    if (current) startSnapshot(current.root);
  });

  $('first-root-pick').addEventListener('click', async () => {
    const picked = await pickFolder(state.firstRoot);
    if (picked) {
      state.firstRoot = picked;
      render();
    }
  });
  $('first-snapshot').addEventListener('click', () => startSnapshot(state.firstRoot));

  for (const kind of ['grew', 'shrank']) {
    $(`${kind}-more`).addEventListener('click', () => {
      state.expanded[kind] = !state.expanded[kind];
      const current = state.data && state.data.current;
      if (current && current.comparison) renderTable(kind, current.comparison.diff[kind], current.root);
    });
  }

  $('root-button').addEventListener('click', () => {
    if ($('root-menu').hidden) openRootMenu();
    else closeRootMenu();
  });
  document.addEventListener('keydown', onRootMenuKey);
  document.addEventListener('click', (event) => {
    if (!event.target.closest('.root-picker')) closeRootMenu();
  });

  // The CLI may have added snapshots while the window was in the background.
  window.addEventListener('focus', () => {
    if (!state.scan) load({ quiet: true });
  });

  load();
}

init();
