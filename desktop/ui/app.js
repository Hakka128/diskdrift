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
  view: 'overview', // which page is showing
  // Two snapshots picked by hand on the snapshots page ({ from, to }); while
  // set, every comparing page uses them instead of the `since` window.
  pair: null,
  data: null, // last `overview` document
  loadedFor: null, // the comparison `data` was loaded for
  error: null, // message when `overview` failed
  // Drill-down page.
  inspectPath: null, // directory shown there; null = the root
  drill: null, // last `inspect` document
  drillError: null,
  drillExpanded: false,
  drillSeq: 0,
  scan: null, // { path, visited, cancelling } while a snapshot is running
  expanded: { grew: false, shrank: false },
  // First run (no snapshots yet). `welcome` is null while the app proper shows.
  welcome: null, // 'hello' | 'update' | 'fast' | 'pick' | 'scan' | 'done' | 'auto'
  // Which guide is showing: the first run ('first'), or, once after an
  // update, the new settings that apply ('upgrade', pages in guidePages).
  guide: null,
  guidePages: [],
  // Whether the first run has the fast-scan page (not set up yet, and
  // possible here); null until known.
  fastStep: null,
  firstRoots: null, // { home, system_drive }: folders offered without a dialog
  firstChoice: null, // 'home' | 'drive' | 'other'
  otherRoot: null, // last folder picked through "其他目录"
  firstReport: null, // the first snapshot's report, for the "done" card
  welcomeError: null,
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

function forget(key) {
  try {
    window.localStorage.removeItem(key);
  } catch {
    // Nothing remembered, then.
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
/** What the comparing commands take: the root and which two snapshots. */
function comparisonArgs() {
  return {
    root: state.root,
    since: state.since,
    pair: state.pair ? [state.pair.from, state.pair.to] : null,
  };
}

/**
 * A hand-picked pair stops applying when one of its snapshots is pruned or
 * the root changes; the backend then answers for the time window instead,
 * which shows as `since` info on the result. Forget the pair when that happens.
 */
function dropStalePair(since) {
  if (!state.pair || !since) return;
  state.pair = null;
  showBanner('ok', '自选的两张快照已经不能用了，改回按时间范围对比。');
}

async function load({ quiet = false } = {}) {
  const seq = ++state.loadSeq;
  const args = comparisonArgs();
  if (!quiet) $('ov-content').classList.add('is-busy');
  try {
    const data = await tauri.core.invoke('overview', args);
    if (seq !== state.loadSeq) return;
    state.data = data;
    state.loadedFor = JSON.stringify(args);
    state.error = null;
    if (data.current) {
      if (data.current.comparison) dropStalePair(data.current.comparison.diff.since);
      if (state.root !== data.current.root) state.inspectPath = null;
      state.root = data.current.root;
      remember(STORE_ROOT, state.root);
      // Snapshots appeared while the first-run screen was waiting (the CLI).
      if (state.guide === 'first' && ['hello', 'fast', 'pick'].includes(state.welcome)) {
        state.welcome = null;
        state.guide = null;
      }
    } else if (state.welcome === null) {
      state.welcome = 'hello';
      state.guide = 'first';
    }
  } catch (err) {
    if (seq !== state.loadSeq) return;
    state.error = String(err);
  }
  $('ov-content').classList.remove('is-busy');
  render();
}

/** Show a problem where the user is looking: the first-run card or the banner. */
function reportProblem(text) {
  if (state.welcome !== null) {
    state.welcomeError = text;
    render();
  } else {
    showBanner('error', text);
  }
}

async function pickFolder(startDir) {
  try {
    return await tauri.core.invoke('pick_folder', { startDir: startDir || null });
  } catch (err) {
    reportProblem(`打不开选择目录的窗口：${err}`);
    return null;
  }
}

async function startSnapshot(path) {
  if (state.scan || !path) return;
  const firstRun = state.guide === 'first';
  state.scan = { path, visited: 0, cancelling: false };
  state.welcomeError = null;
  if (firstRun) state.welcome = 'scan';
  hideBanner();
  render();

  const progress = new tauri.core.Channel();
  progress.onmessage = (visited) => {
    if (!state.scan) return;
    state.scan.visited = visited;
    renderScan();
  };

  try {
    const report = await tauri.core.invoke('take_snapshot', { path, onProgress: progress });
    if (report === null) {
      // Cancelled: nothing was stored.
      if (firstRun) state.welcome = 'pick';
      else showBanner('ok', '已取消，这次快照没有保存。');
    } else {
      if (state.root !== report.root) {
        state.pair = null;
        state.inspectPath = null;
      }
      state.root = report.root;
      remember(STORE_ROOT, report.root);
      state.expanded = { grew: false, shrank: false };
      if (firstRun) {
        state.firstReport = report;
        state.welcome = 'done';
      } else {
        showBanner(
          'ok',
          `快照 #${report.snapshot_id} 已保存：${formatSize(report.total_size_bytes)}，` +
            `${formatCount(report.dir_count)} 个目录，用时 ${formatDuration(report.scan_duration_ms)}。`,
        );
      }
    }
  } catch (err) {
    if (firstRun) state.welcome = 'pick';
    reportProblem(`快照没有成功：${err}`);
  } finally {
    state.scan = null;
    render();
    await refresh();
  }
}

/** Reload what is on screen after the data changed (a snapshot, a clean-up). */
async function refresh() {
  await load({ quiet: true });
  refreshPage({ quiet: true });
}

/** Load the data of the page that is showing, beyond the overview's. */
function refreshPage(options) {
  if (state.view === 'drives') loadDrives(options);
  if (state.view === 'space') loadSpace(options);
  if (state.view === 'inspect') loadInspect(options);
  if (state.view === 'snapshots') loadSnapshots(options);
  if (state.view === 'settings') {
    loadAutoState();
    loadTrayState();
    loadFastScan();
  }
}

/** Ask the running scan to stop; `take_snapshot` then resolves with null. */
async function cancelSnapshot() {
  if (!state.scan || state.scan.cancelling) return;
  state.scan.cancelling = true;
  renderScan();
  try {
    await tauri.core.invoke('cancel_snapshot');
  } catch {
    // Nothing to undo: the scan simply runs to its end.
  }
}

/** Start the first snapshot of whichever folder the first-run card has selected. */
async function startFirstSnapshot() {
  const roots = state.firstRoots || {};
  let path = null;
  if (state.firstChoice === 'home') {
    path = roots.home;
  } else if (state.firstChoice === 'drive') {
    path = roots.system_drive;
  } else {
    path = await pickFolder(state.otherRoot || roots.home);
    if (path) state.otherRoot = path;
  }
  if (path) startSnapshot(path);
}

// ── rendering ────────────────────────────────────────────────────────

function render() {
  const { data, error } = state;
  const ready = Boolean(data || error);
  const welcome = ready && !error && state.welcome !== null;

  $('boot').hidden = ready;
  $('welcome').hidden = !welcome;
  $('app').hidden = !ready || welcome;

  if (welcome) {
    renderWelcome();
  } else if (ready) {
    $('ov-error').hidden = !error;
    $('ov-content').hidden = Boolean(error) || !data || !data.current;
    if (error) {
      $('ov-error-text').textContent = error;
    } else if (data.current) {
      renderContent(data.current);
    }
    renderSettings();
  }
  renderScan();
}

/**
 * First run, one page per step: hello → fast scans (when they can be set up
 * here) → pick a folder → scanning → the first snapshot is in, and every day?
 */
function renderWelcome() {
  const step = state.welcome;
  for (const page of ['hello', 'update', 'fast', 'pick', 'scan']) {
    $(`welcome-${page}`).hidden = step !== page;
  }
  // The last page asks about daily snapshots; after an update it comes
  // without the first snapshot's line.
  $('welcome-done').hidden = step !== 'done' && step !== 'auto';
  document.querySelector('#welcome-done .done-strip').hidden = step === 'auto';
  if (step === 'hello') ensureFastStep();

  // "Step n of N", counting only the pages this guide shows.
  const pages = guidePages();
  const total = pages.length;
  const number = {
    fast: pages.indexOf('fast') + 1,
    pick: pages.indexOf('pick') + 1,
    done: pages.indexOf(state.guide === 'upgrade' ? 'auto' : 'done') + 1,
  };
  for (const holder of document.querySelectorAll('.onboard-steps')) {
    const n = number[holder.dataset.step];
    const bars = Array.from({ length: total }, (_, i) => el('i', { class: i < n ? 'is-on' : '' }));
    holder.replaceChildren(
      el('span', { class: 'onboard-seg', 'aria-hidden': 'true' }, ...bars),
      `第 ${n} 步，共 ${total} 步`,
    );
  }

  const error = $('welcome-error');
  error.hidden = !state.welcomeError;
  error.textContent = state.welcomeError || '';

  if (step === 'fast') {
    const busy = fastScan.busy;
    const problem = fastScan.problem;
    $('welcome-fast-error').hidden = !problem;
    $('welcome-fast-error').textContent = problem || '';
    const on = $('welcome-fast-on');
    on.disabled = busy;
    on.textContent = busy ? '等待 Windows 确认…' : problem ? '再试一次' : '开启快速扫描';
    $('welcome-fast-skip').disabled = busy;
    $('welcome-fast-back').disabled = busy;
  }
  if (step === 'pick') ensureWelcomeOptions();
  // The "every day" switch on the last page needs to know what the system has.
  if ((step === 'done' || step === 'auto') && !auto.state && !auto.error) loadAutoState();
  if (step === 'done' && state.firstReport) {
    const report = state.firstReport;
    $('welcome-done-facts').replaceChildren(
      '第一张快照拍好了 · ',
      el('span', { class: 'mono', text: report.root }),
      ` · ${formatSize(report.total_size_bytes)} · 用时 ${formatDuration(report.scan_duration_ms)}`,
    );
  }
}

/** Ask once whether the first run should offer fast scans. */
async function ensureFastStep() {
  if (state.fastStep !== null) return state.fastStep;
  try {
    const known = await tauri.core.invoke('fast_scan_state');
    fastScan.state = known;
    state.fastStep = known.supported && known.enabled && known.setup === 'missing';
  } catch {
    state.fastStep = false;
  }
  return state.fastStep;
}

/** Move the guide to another page. */
function goWelcome(step) {
  state.welcome = step;
  state.welcomeError = null;
  render();
}

/** The pages with a step number in the guide showing. */
function guidePages() {
  if (state.guide === 'upgrade') return state.guidePages;
  return [...(state.fastStep ? ['fast'] : []), 'pick', 'done'];
}

/** The page after `from`; null when the guide is over. */
function nextPage(from) {
  if (state.guide === 'upgrade') return state.guidePages[state.guidePages.indexOf(from) + 1] || null;
  if (from === 'hello') return state.fastStep ? 'fast' : 'pick';
  if (from === 'fast') return 'pick';
  return null;
}

function previousPage(from) {
  if (state.guide === 'upgrade') {
    const at = state.guidePages.indexOf(from);
    return at > 0 ? state.guidePages[at - 1] : 'update';
  }
  if (from === 'fast') return 'hello';
  return state.fastStep ? 'fast' : 'hello';
}

function goNext(from) {
  const next = nextPage(from);
  if (next) goWelcome(next);
  else finishGuide();
}

/** The guide is over (or skipped): the app, and the guide not again. */
function finishGuide() {
  state.welcome = null;
  state.guide = null;
  state.firstReport = null;
  tauri.core.invoke('mark_guide_seen').catch(() => {});
  showView('overview');
  render();
}

/**
 * Once, for someone who used an older version: the new settings that apply
 * here (fast scans not set up, daily snapshots off), one page each. True
 * when it shows.
 */
async function maybeShowUpgradeGuide() {
  if (state.welcome !== null || !state.data || !state.data.current) return false;
  let seen = true;
  try {
    seen = await tauri.core.invoke('guide_seen');
  } catch {
    return false;
  }
  if (seen) return false;
  const fast = await ensureFastStep();
  let dailyOff = false;
  try {
    const known = await tauri.core.invoke('auto_state');
    auto.state = known;
    dailyOff = known.supported && !known.active;
  } catch {
    // Not offered, then.
  }
  state.guidePages = [fast ? 'fast' : null, dailyOff ? 'auto' : null].filter(Boolean);
  if (!state.guidePages.length) {
    tauri.core.invoke('mark_guide_seen').catch(() => {});
    return false;
  }
  state.guide = 'upgrade';
  goWelcome('update');
  return true;
}

/**
 * The opening animation, on the start-up that shows the window (not when it
 * starts hidden into the tray). A click or a key skips it; it never stays
 * longer than a few seconds, whatever the video does.
 */
async function playSplash() {
  const splash = $('splash');
  const video = $('splash-video');
  const finish = () => splash.remove();
  let play = false;
  try {
    play = await tauri.core.invoke('window_ready');
  } catch {
    // Shown by the backend's fallback instead.
  }
  if (!play || window.matchMedia('(prefers-reduced-motion: reduce)').matches) {
    finish();
    return;
  }
  splash.addEventListener('click', finish);
  window.addEventListener('keydown', finish, { once: true });
  video.addEventListener('ended', finish);
  video.addEventListener('error', finish);
  window.setTimeout(finish, 5000);
  video.play().catch(finish);
}

/** Ask the backend once which folders to offer, then build the radio list. */
function ensureWelcomeOptions() {
  if (state.firstRoots !== null) return;
  state.firstRoots = {};
  tauri.core
    .invoke('first_run_roots')
    .catch(() => ({}))
    .then((roots) => {
      state.firstRoots = roots;
      buildWelcomeOptions();
      renderScan();
    });
}

function buildWelcomeOptions() {
  const roots = state.firstRoots;
  const options = [];
  if (roots.home) {
    options.push({
      id: 'home',
      title: '我的用户文件夹',
      path: roots.home,
      desc: '文档、下载、桌面和各个程序的数据都在这里。推荐从这里开始。',
    });
  }
  if (roots.system_drive) {
    options.push({
      id: 'drive',
      title: `整个 ${roots.system_drive.replace(/[:\\/]+$/, '')} 盘`,
      path: roots.system_drive,
      desc: '最全面，第一次扫描会久一些。',
    });
  }
  options.push({
    id: 'other',
    title: '其他目录',
    path: null,
    desc: '点下面的按钮后，从文件夹选择框里挑一个。',
  });

  state.firstChoice = options[0].id;
  $('welcome-options').replaceChildren(
    ...options.map((option) => {
      const input = el('input', { type: 'radio', name: 'first-root', value: option.id });
      input.checked = option.id === state.firstChoice;
      input.addEventListener('change', () => {
        state.firstChoice = option.id;
      });
      return el(
        'label',
        { class: 'option' },
        input,
        el(
          'span',
          { class: 'option-text' },
          el(
            'span',
            { class: 'option-title' },
            option.title,
            option.path ? ' ' : null,
            option.path ? el('span', { class: 'mono option-path', text: option.path }) : null,
          ),
          el('span', { class: 'option-desc', text: option.desc }),
        ),
      );
    }),
  );
}

function renderScan() {
  const scan = state.scan;
  const scanning = Boolean(scan);
  const cancelling = scanning && scan.cancelling;
  const current = state.data && state.data.current;
  const counted = scanning && scan.visited ? `已扫描 ${formatCount(scan.visited)} 个文件和目录` : '';
  const fastReady = Boolean(
    fastScan.state && fastScan.state.enabled && fastScan.state.setup !== 'missing',
  );

  // Toolbar of the overview page.
  let status = '';
  if (cancelling) {
    status = '正在取消…';
  } else if (scanning) {
    // Name the folder only when it is not the one on screen.
    const elsewhere = current && scan.path !== current.root ? scan.path : '';
    if (counted) status = elsewhere ? `${elsewhere}：${counted}…` : `${counted}…`;
    else status = elsewhere ? `正在扫描 ${elsewhere}…` : '正在扫描…';
  } else if (current) {
    status = `上次快照：${formatWhen(current.latest.created_at, new Date())}`;
  }
  $('scan-status').textContent = status;
  const now = $('snapshot-now');
  now.disabled = scanning;
  now.textContent = scanning ? '正在快照…' : '立即快照';
  const cancel = $('snapshot-cancel');
  cancel.hidden = !scanning;
  cancel.disabled = cancelling;

  // The snapshots page has the same button, and its maintenance actions
  // wait while a scan runs.
  $('sn-scan-status').textContent = scanning ? status : '';
  const snapshotHere = $('sn-snapshot');
  snapshotHere.disabled = scanning || Boolean(snaps.working);
  snapshotHere.textContent = scanning ? '正在快照…' : '立即快照';
  const cancelHere = $('sn-cancel');
  cancelHere.hidden = !scanning;
  cancelHere.disabled = cancelling;
  if (snaps.list) {
    renderCleanup(snaps.list);
    renderDatabase(snaps.list);
  }

  // The settings page can start a scan too ("添加目录").
  $('st-scan-status').textContent = scanning ? status || `正在扫描 ${scan.path}…` : '';
  $('st-add').disabled = scanning || Boolean(snaps.working);
  const cancelThere = $('st-cancel');
  cancelThere.hidden = !scanning;
  cancelThere.disabled = cancelling;

  // First-run cards.
  $('welcome-start').disabled = scanning || !state.firstChoice;
  $('welcome-scan-path').textContent = scanning ? scan.path : '';
  $('welcome-scan-count').textContent = counted
    ? `${counted}。`
    : scanning && fastReady
      ? '正在读取磁盘索引…'
      : '';
  const stop = $('welcome-cancel');
  stop.disabled = cancelling;
  stop.textContent = cancelling ? '正在取消…' : '取消';
}

function renderRange() {
  const chosen = state.pair ? 'custom' : state.since;
  for (const button of $('range').children) {
    button.setAttribute('aria-pressed', String(button.dataset.since === chosen));
  }
}

/** Switch every comparing page to a time window (dropping a hand-picked pair). */
function chooseRange(since) {
  if (!state.pair && state.since === since) return;
  state.pair = null;
  state.since = since;
  remember(STORE_SINCE, since);
  state.expanded = { grew: false, shrank: false };
  state.drillExpanded = false;
  renderRange();
  if (state.view === 'overview') load();
  else refreshPage();
}

/**
 * A directory's name. It opens the drill-down page, unless the directory is
 * gone (`removed`), in which case it is plain text.
 */
function dirName(path, root, { removed = false, className = 'dir-name' } = {}) {
  const text = childName(path, root);
  if (removed) return el('span', { class: className, title: path, text });
  const link = el('button', { type: 'button', class: `${className} link`, title: path, text });
  link.addEventListener('click', () => openInspect(path));
  return link;
}

/** "多了 X" / "少了 X" / "没有变化" as a page title. */
function renderDeltaTitle(title, delta) {
  if (delta > 0) {
    title.replaceChildren('多了 ', el('span', { class: 'grow', text: formatSize(delta) }));
  } else if (delta < 0) {
    title.replaceChildren('少了 ', el('span', { class: 'shrink', text: formatSize(-delta) }));
  } else {
    title.replaceChildren('没有变化');
  }
}

function renderContent(current) {
  const now = new Date();
  $('root-path').textContent = current.root;
  const rootButton = $('root-button');
  rootButton.title = current.root;
  rootButton.setAttribute('aria-label', `切换追踪的目录，当前 ${current.root}`);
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
  if (current.method_changed) {
    renderMethodChanged(current, now);
    return;
  }
  $('hero-caption').textContent =
    `只有一张快照 · #${latest.snapshot_id} · ${formatWhen(latest.created_at, now)}`;
  $('hero-title').replaceChildren(`现在 ${formatSize(latest.total_size_bytes)}`);
  $('hero-summary').replaceChildren(
    el('span', { class: 'mono', text: current.root }),
    ' 只有这一张快照，还比不出变化。过一段时间再点“立即快照”，这里就会列出变大和变小的目录。',
  );
}

/**
 * The latest snapshot is the first read another way (fast scan or not), so
 * it is not compared with the earlier ones: show it as it is.
 */
function renderMethodChanged(current, now) {
  const latest = current.latest;
  $('hero-caption').textContent = `快照 #${latest.snapshot_id} · ${formatWhen(latest.created_at, now)}`;
  $('hero-title').replaceChildren(`现在 ${formatSize(latest.total_size_bytes)}`);
  $('hero-summary').replaceChildren();
}

/**
 * What the compared pair actually covers, said honestly. `since` is the
 * window info of the result; it is absent for a hand-picked pair.
 */
function describeWindow(beforeIso, afterIso, since, now) {
  if (!since) return '自选的两张快照';
  const words = RANGES.find((r) => r.id === state.since).words;
  const after = new Date(afterIso);
  const span = after - new Date(beforeIso);

  if (since.used_earliest) {
    return `记录还不到 ${words}，从最早的一张算起`;
  }
  // The window ends at the latest snapshot, which may itself be old.
  const lead = now - after < 86_400_000 ? '过去' : '上次快照之前的';
  if (span > since.requested_seconds * 1000 * 1.25) {
    return `${lead} ${formatSpan(span)}（${words}前没有快照，取了更早的一张）`;
  }
  return `${lead} ${words}`;
}

function renderHero(current, diff, now) {
  const pair =
    `快照 #${diff.before.snapshot_id}（${formatWhen(diff.before.created_at, now)}）` +
    `→ #${diff.after.snapshot_id}（${formatWhen(diff.after.created_at, now)}）`;
  const covered = describeWindow(diff.before.created_at, diff.after.created_at, diff.since, now);
  $('hero-caption').textContent = `${covered} · ${pair}`;

  const delta = diff.delta_bytes;
  renderDeltaTitle($('hero-title'), delta);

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
        dirName(top.path, current.root, { className: 'summary-name' }),
        ` 多了 ${formatSize(top.delta_bytes)}`,
      );
    }
  } else if (delta < 0) {
    parts.push(sameRounded ? ` 现在 ${after}` : ` 从 ${before} 减少到 ${after}`);
    const top = diff.shrank[0];
    if (top) {
      parts.push(
        '，其中 ',
        dirName(top.path, current.root, {
          removed: top.state === 'removed',
          className: 'summary-name',
        }),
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

      const name = dirName(entry.path, root, { removed: entry.state === 'removed' });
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
  // A hand-picked pair and the drilled-into directory belong to one root.
  state.pair = null;
  state.inspectPath = null;
  state.expanded = { grew: false, shrank: false };
  load();
}

/**
 * The tracked roots as menu items, `shown` ticked; choosing another one
 * makes it the root of every page and then runs `after` (to load the page
 * the menu is on).
 */
function rootMenuItems(shown, after) {
  const roots = (state.data && state.data.roots) || [];
  const now = new Date();
  return roots.map((entry) => {
    const item = el(
      'button',
      { type: 'button', class: 'menu-item', role: 'menuitemradio', 'aria-checked': String(entry.root === shown) },
      el('span', { class: 'mono menu-item-path', text: entry.root }),
      el('span', {
        class: 'menu-item-sub',
        text: t('{count} 个快照 · 上次 {when} · {size}', {
          count: formatCount(entry.snapshot_count),
          n: entry.snapshot_count,
          when: formatWhen(entry.latest.created_at, now),
          size: formatSize(entry.latest.total_size_bytes),
        }),
      }),
    );
    item.addEventListener('click', () => {
      closeMenus();
      if (entry.root !== shown) {
        selectRoot(entry.root);
        if (after) after();
      }
    });
    return item;
  });
}

/** The root button of a page: its path, and what a screen reader says. */
function renderRootButton(prefix, root) {
  $(`${prefix}-root`).textContent = root;
  const button = $(`${prefix}-root-button`);
  button.title = root;
  button.setAttribute('aria-label', t('切换追踪的目录，当前 {root}', { root }));
}

/** Wire a page's root button to the roots menu. */
function initRootButton(prefix, shownRoot, after) {
  $(`${prefix}-root-button`).addEventListener('click', () => {
    if (!$(`${prefix}-root-menu`).hidden) {
      closeMenus();
      return;
    }
    openMenu($(`${prefix}-root-button`), $(`${prefix}-root-menu`), rootMenuItems(shownRoot(), after));
  });
}

function openRootMenu() {
  const { current } = state.data;
  const menu = $('root-menu');
  const items = rootMenuItems(current.root);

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
  const menu = document.querySelector('.menu:not([hidden])');
  if (!menu) return;
  if (event.key === 'Escape') {
    const button = menu.parentElement.querySelector('[aria-haspopup]');
    closeMenus();
    if (button) button.focus();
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
  state.view = view;
  closeMenus();
  for (const item of document.querySelectorAll('.nav-item')) {
    if (item.dataset.view === view) item.setAttribute('aria-current', 'page');
    else item.removeAttribute('aria-current');
  }
  for (const section of document.querySelectorAll('.view')) {
    section.hidden = section.id !== `view-${view}`;
  }
  if (view === 'overview') {
    // The comparison may have been changed from another page.
    if (state.loadedFor !== JSON.stringify(comparisonArgs())) load();
    else renderRange();
  } else {
    refreshPage();
  }
}

/** Close every open pop-up menu. */
function closeMenus() {
  for (const menu of document.querySelectorAll('.menu:not([hidden])')) {
    menu.hidden = true;
    const button = menu.parentElement.querySelector('[aria-haspopup]');
    if (button) button.setAttribute('aria-expanded', 'false');
    // A pop-up that keeps a choice (the time field) takes it as it closes.
    menu.dispatchEvent(new Event('menuclose'));
  }
}

/** Open `menu` under `button` with the given item elements. */
function openMenu(button, menu, items) {
  closeMenus();
  menu.replaceChildren(...items);
  menu.hidden = false;
  button.setAttribute('aria-expanded', 'true');
  const first =
    items.find((item) => item.getAttribute('aria-checked') === 'true') ||
    items.find((item) => item.tagName === 'BUTTON');
  if (first) first.focus();
}

/**
 * The window has no system title bar: wire up our own minimize / maximize /
 * close buttons. Dragging and double-click-to-maximize need no code here; the
 * `data-tauri-drag-region` strip in the page gets them from Tauri.
 */
function initWindowControls() {
  const appWindow = tauri.window.getCurrentWindow();
  const run = (action) => () => {
    action().catch(() => {});
  };
  $('win-min').addEventListener('click', run(() => appWindow.minimize()));
  $('win-max').addEventListener('click', run(() => appWindow.toggleMaximize()));
  $('win-close').addEventListener('click', run(() => appWindow.close()));

  // Show the "restore" glyph while maximized.
  const sync = async () => {
    let maximized;
    try {
      maximized = await appWindow.isMaximized();
    } catch {
      return;
    }
    document.body.classList.toggle('is-maximized', maximized);
    const label = maximized ? '向下还原' : '最大化';
    $('win-max').setAttribute('aria-label', label);
    $('win-max').title = label;
  };
  // Windows 11 snap layouts: a native hit area sits over the maximize button
  // (see src/snap_layout.rs). Tell it where the button is; it takes the mouse
  // there, so it also tells us when to draw the button hovered or pressed.
  const maximize = $('win-max');
  const reportButton = () => {
    const box = maximize.getBoundingClientRect();
    const area = {
      right: document.documentElement.clientWidth - box.right,
      top: box.top,
      width: box.width,
      height: box.height,
    };
    tauri.core.invoke('set_maximize_button_area', { area }).catch(() => {});
  };
  tauri.event
    .listen('maximize-button', (event) => {
      maximize.classList.toggle('is-hover', event.payload === 'hover');
      maximize.classList.toggle('is-pressed', event.payload === 'pressed');
    })
    .catch(() => {});

  let pending = null;
  window.addEventListener('resize', () => {
    window.clearTimeout(pending);
    pending = window.setTimeout(() => {
      sync();
      reportButton();
    }, 60);
  });
  sync();
  reportButton();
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

  initWindowControls();
  initDrives();
  initSpace();
  initInspect();
  initSnapshots();
  initSettings();

  const custom = el('button', {
    type: 'button',
    class: 'segmented-extra',
    'data-since': 'custom',
    text: '自选两个快照',
  });
  custom.addEventListener('click', () => showView('snapshots'));
  $('range').replaceChildren(
    ...RANGES.map((range) => {
      const button = el('button', { type: 'button', 'data-since': range.id, text: range.words });
      button.addEventListener('click', () => chooseRange(range.id));
      return button;
    }),
    custom,
  );

  $('ov-retry').addEventListener('click', () => load());
  $('snapshot-now').addEventListener('click', () => {
    const current = state.data && state.data.current;
    if (current) startSnapshot(current.root);
  });

  $('snapshot-cancel').addEventListener('click', cancelSnapshot);

  $('welcome-begin').addEventListener('click', async () => {
    await ensureFastStep();
    goNext('hello');
  });
  $('welcome-update-go').addEventListener('click', () => goNext('update'));
  $('welcome-update-skip').addEventListener('click', finishGuide);
  $('welcome-fast-back').addEventListener('click', () => goWelcome(previousPage('fast')));
  $('welcome-fast-skip').addEventListener('click', () => goNext('fast'));
  $('welcome-fast-on').addEventListener('click', async () => {
    const worked = await setUpFastScan(render);
    if (worked && state.welcome === 'fast') goNext('fast');
    else render();
  });
  $('welcome-pick-back').addEventListener('click', () => goWelcome(previousPage('pick')));
  $('welcome-start').addEventListener('click', startFirstSnapshot);
  $('welcome-cancel').addEventListener('click', cancelSnapshot);
  $('welcome-enter').addEventListener('click', finishGuide);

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
    if (!event.target.closest('.root-picker, .menu-anchor')) closeMenus();
  });

  // The CLI may have added snapshots while the window was in the background.
  window.addEventListener('focus', () => {
    if (!state.scan) refresh();
  });

  playSplash();
  load().then(async () => {
    if (!(await maybeShowUpgradeGuide())) checkFastHint();
  });
}

