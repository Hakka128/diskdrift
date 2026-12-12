'use strict';

// Snapshots page: every snapshot of the root, picking two to compare, and
// the two maintenance actions (clean up by retention policy, compact).
// Uses the helpers and `state` from app.js.

const POLICY_DEFAULT = { recent: 7, daily: 30, weekly: 365 }; // the CLI's defaults
const MAX_IDS_SHOWN = 8;

const snaps = {
  list: null, // last `snapshots` document
  error: null,
  seq: 0,
  policy: { ...POLICY_DEFAULT },
  picked: [], // up to two snapshot ids ticked for comparison, oldest pick first
  pickedFor: null, // the root `picked` belongs to
  confirming: null, // 'cleanup' | 'compact': which confirmation is open
  working: null, // 'cleanup' | 'compact': which action is running
};

function policyArgs() {
  const { recent, daily, weekly } = snaps.policy;
  return { recentDays: recent, dailyDays: daily, weeklyDays: weekly };
}

/** Whole, non-negative day counts only; anything else is not a policy. */
function policyIsNumeric() {
  return Object.values(snaps.policy).every((v) => Number.isInteger(v) && v >= 0 && v <= 4_000_000_000);
}

async function loadSnapshots({ quiet = false } = {}) {
  const seq = ++snaps.seq;
  if (!quiet) $('sn-content').classList.add('is-busy');
  try {
    // A box that is empty or not a whole number cannot be sent as a day
    // count; ask with a policy the backend reports as invalid instead.
    const args = policyIsNumeric() ? policyArgs() : { recentDays: 0, dailyDays: 0, weeklyDays: 0 };
    const list = await tauri.core.invoke('snapshots', { root: state.root, ...args });
    if (seq !== snaps.seq) return;
    snaps.list = list;
    snaps.error = null;
    if (list) syncPicked(list);
  } catch (err) {
    if (seq !== snaps.seq) return;
    snaps.error = String(err);
  }
  $('sn-content').classList.remove('is-busy');
  renderSnapshots();
}

/** Keep the ticks valid: start from the pair being compared, drop pruned ids. */
function syncPicked(list) {
  const ids = new Set(list.items.map((item) => item.snapshot_id));
  if (snaps.pickedFor !== list.root) {
    snaps.pickedFor = list.root;
    const comparison = state.data && state.data.current && state.data.current.comparison;
    snaps.picked =
      comparison && state.data.current.root === list.root
        ? [comparison.diff.before.snapshot_id, comparison.diff.after.snapshot_id]
        : [];
  }
  snaps.picked = snaps.picked.filter((id) => ids.has(id));
}

/** The ids the open preview says would be deleted, across all roots. */
function previewedIds() {
  const cleanup = snaps.list && snaps.list.cleanup;
  if (!cleanup || cleanup.kind !== 'preview') return [];
  return cleanup.report.roots.flatMap((root) => root.remove).sort((a, b) => a - b);
}

function idList(ids) {
  const shown = ids.slice(0, MAX_IDS_SHOWN).map((id) => `#${id}`).join('、');
  return ids.length > MAX_IDS_SHOWN ? `${shown} 等` : shown;
}

function renderSnapshots() {
  const list = snaps.list;
  let notice = '';
  if (snaps.error) notice = snaps.error;
  else if (!list) notice = '还没有快照。';
  $('sn-notice').hidden = !notice;
  $('sn-notice-text').textContent = notice;
  $('sn-content').hidden = Boolean(notice);
  if (notice) return;

  const now = new Date();
  const items = list.items;
  renderRootButton('sn', list.root);
  $('sn-title').textContent = `${formatCount(items.length)} 个快照`;
  const newest = items[0];
  const oldest = items[items.length - 1];
  $('sn-summary').textContent =
    items.length > 1
      ? `最早是${formatDate(oldest.created_at, now)}，最近一次是${formatWhen(newest.created_at, now)}。`
      : `只有${formatWhen(newest.created_at, now)}这一张。`;

  renderSnapshotRows(items, now);
  renderCompareButton();
  renderCleanup(list);
  renderDatabase(list);
  renderScan();
}

/** "11 月 17 日", with the year when it is not this one. */
function formatDate(iso, now) {
  const date = new Date(iso);
  const day = `${date.getMonth() + 1} 月 ${date.getDate()} 日`;
  return date.getFullYear() === now.getFullYear() ? ` ${day}` : ` ${date.getFullYear()} 年 ${day}`;
}

function renderSnapshotRows(items, now) {
  $('sn-rows').replaceChildren(
    ...items.map((item) => {
      const picked = snaps.picked.includes(item.snapshot_id);
      const box = el('span', { class: 'tick-box' });
      if (picked) box.append(tickMark());
      const tick = el(
        'button',
        {
          type: 'button',
          class: 'tick',
          'aria-pressed': String(picked),
          'aria-label': picked
            ? `快照 #${item.snapshot_id} 已选中用于对比`
            : `选择快照 #${item.snapshot_id} 用于对比`,
        },
        box,
      );
      tick.addEventListener('click', () => togglePicked(item.snapshot_id));

      const delta = item.delta_from_previous_bytes;
      let change = el('td', { class: 'absent', text: '—' });
      if (delta !== null) {
        const tone = delta > 0 ? 'grow' : delta < 0 ? 'shrink' : '';
        change = el('td', { class: tone, text: formatDelta(delta) });
      }
      const keep = item.will_remove
        ? el('td', { class: 'keep' }, el('span', { class: 'pill pill-outline', text: '将清理' }))
        : el('td', { class: 'keep soft-cell', text: '保留' });

      return el(
        'tr',
        null,
        el('td', { class: 'pick' }, tick),
        el('th', { scope: 'row', class: 'num', text: `#${item.snapshot_id}` }),
        el('td', { class: 'when', text: formatWhen(item.created_at, now) }),
        el('td', { class: 'size', text: formatSize(item.total_size_bytes) }),
        change,
        keep,
      );
    }),
  );
}

function tickMark() {
  const svg = document.createElementNS('http://www.w3.org/2000/svg', 'svg');
  for (const [name, value] of Object.entries({
    width: '14',
    height: '14',
    viewBox: '0 0 24 24',
    fill: 'none',
    stroke: 'currentColor',
    'stroke-width': '3',
    'stroke-linecap': 'round',
    'stroke-linejoin': 'round',
    'aria-hidden': 'true',
  })) {
    svg.setAttribute(name, value);
  }
  const path = document.createElementNS('http://www.w3.org/2000/svg', 'path');
  path.setAttribute('d', 'M5 12l5 5 9-10');
  svg.append(path);
  return svg;
}

/** Tick or untick a snapshot. A third tick replaces the oldest of the two. */
function togglePicked(id) {
  if (snaps.picked.includes(id)) snaps.picked = snaps.picked.filter((other) => other !== id);
  else snaps.picked = [...snaps.picked, id].slice(-2);
  renderSnapshotRows(snaps.list.items, new Date());
  renderCompareButton();
}

function renderCompareButton() {
  const button = $('sn-compare');
  const ready = snaps.picked.length === 2;
  button.disabled = !ready;
  if (ready) {
    const [from, to] = [...snaps.picked].sort((a, b) => a - b);
    button.textContent = `对比选中的 #${from} 和 #${to}`;
  } else {
    button.textContent = '先勾选两个快照';
  }
}

function renderCleanup(list) {
  const cleanup = list.cleanup;
  const text = $('sn-cleanup-text');
  const button = $('sn-cleanup');
  const confirm = $('sn-cleanup-confirm');
  const busy = Boolean(state.scan) || Boolean(snaps.working);
  const safety = '只删除 DiskDrift 自己的快照记录，不会动你的文件。';

  if (cleanup.kind !== 'preview') {
    text.textContent = '三个天数要一个比一个大，而且第一个至少是 1。';
    button.textContent = '清理快照';
    button.disabled = true;
    button.hidden = false;
    confirm.hidden = true;
    snaps.confirming = snaps.confirming === 'cleanup' ? null : snaps.confirming;
    return;
  }

  const report = cleanup.report;
  const ids = previewedIds();
  const scope = list.root_count > 1 ? `所有 ${list.root_count} 个追踪的目录合计：` : '';
  if (ids.length === 0) {
    text.textContent = `${scope}按这个策略，${formatCount(report.snapshots_keep)} 个快照全部保留，现在没有要清理的。`;
  } else {
    text.textContent =
      `${scope}按这个策略会保留 ${formatCount(report.snapshots_keep)} 个快照，` +
      `清理 ${formatCount(ids.length)} 个（${idList(ids)}）。${safety}`;
  }

  if (snaps.confirming === 'cleanup' && ids.length === 0) snaps.confirming = null;
  const confirming = snaps.confirming === 'cleanup';
  confirm.hidden = !confirming;
  button.hidden = confirming;
  button.disabled = ids.length === 0 || busy;
  button.textContent =
    snaps.working === 'cleanup'
      ? '正在清理…'
      : ids.length === 0
        ? '没有要清理的快照'
        : `清理 ${formatCount(ids.length)} 个快照`;
  if (confirming) {
    $('sn-cleanup-confirm-text').textContent =
      `确定清理这 ${formatCount(ids.length)} 个快照吗？（${idList(ids)}）删除后不能恢复。${safety}`;
    $('sn-cleanup-yes').disabled = busy;
  }
}

function renderDatabase(list) {
  const busy = Boolean(state.scan) || Boolean(snaps.working);
  $('sn-db-size').textContent = formatSize(list.database_size_bytes);
  $('sn-db-path').textContent = list.database_path;

  const confirming = snaps.confirming === 'compact';
  $('sn-compact-confirm').hidden = !confirming;
  const button = $('sn-compact');
  button.hidden = confirming;
  button.disabled = busy;
  button.textContent = snaps.working === 'compact' ? '正在压缩…' : '压缩数据库';
  if (confirming) {
    $('sn-compact-confirm-text').textContent =
      `压缩时要另外占用和数据库差不多大的临时空间（现在是 ${formatSize(list.database_size_bytes)}），` +
      '数据多的话要等一会儿，这期间不能拍快照。压缩不会删除任何快照。';
    $('sn-compact-yes').disabled = busy;
  }
}

/** Run the clean-up the user just confirmed: exactly the previewed ids. */
async function runCleanup() {
  const previewed = previewedIds();
  if (previewed.length === 0 || snaps.working) return;
  snaps.confirming = null;
  snaps.working = 'cleanup';
  renderSnapshots();
  try {
    const removed = await tauri.core.invoke('clean_up_snapshots', { ...policyArgs(), previewed });
    showBanner('ok', `已清理 ${formatCount(removed)} 个快照。数据库文件要压缩一次才会变小。`);
  } catch (err) {
    showBanner('error', String(err));
  } finally {
    snaps.working = null;
    await refresh();
  }
}

async function runCompact() {
  if (snaps.working) return;
  snaps.confirming = null;
  snaps.working = 'compact';
  renderSnapshots();
  try {
    const result = await tauri.core.invoke('compact_database');
    showBanner(
      'ok',
      result.after_bytes < result.before_bytes
        ? `数据库已压缩：${formatSize(result.before_bytes)} → ${formatSize(result.after_bytes)}。`
        : `数据库已压缩，大小没有变化（${formatSize(result.after_bytes)}）：没有可以释放的空间。`,
    );
  } catch (err) {
    showBanner('error', String(err));
  } finally {
    snaps.working = null;
    await refresh();
  }
}

function initSnapshots() {
  const inputs = { recent: $('sn-recent'), daily: $('sn-daily'), weekly: $('sn-weekly') };
  let pending = null;
  for (const [name, input] of Object.entries(inputs)) {
    input.value = String(snaps.policy[name]);
    input.addEventListener('input', () => {
      // Empty or fractional input is kept as NaN: not a policy.
      snaps.policy[name] = /^\d+$/.test(input.value.trim()) ? Number(input.value) : NaN;
      // A changed policy is a new preview: any open confirmation is void.
      snaps.confirming = snaps.confirming === 'cleanup' ? null : snaps.confirming;
      window.clearTimeout(pending);
      pending = window.setTimeout(() => loadSnapshots({ quiet: true }), 250);
    });
  }

  initRootButton('sn', () => snaps.list && snaps.list.root, () => loadSnapshots());
  // − and + beside each day count; held down, they keep going.
  for (const button of document.querySelectorAll('.step-btn')) {
    const input = $(button.dataset.for);
    const step = Number(button.dataset.step);
    let timer = null;
    const once = () => {
      const now = /^\d+$/.test(input.value.trim()) ? Number(input.value) : POLICY_DEFAULT[input.id.slice(3)];
      input.value = String(Math.max(input.id === 'sn-recent' ? 1 : 0, now + step));
      input.dispatchEvent(new Event('input'));
    };
    const stop = () => window.clearTimeout(timer);
    button.addEventListener('click', (event) => {
      // A held press already counted; a click from the keyboard has detail 0.
      if (event.detail === 0 || !button.dataset.held) once();
      delete button.dataset.held;
    });
    button.addEventListener('pointerdown', (event) => {
      if (event.button !== 0) return;
      const repeat = (delay) => {
        timer = window.setTimeout(() => {
          button.dataset.held = '1';
          once();
          repeat(70);
        }, delay);
      };
      repeat(450);
    });
    for (const end of ['pointerup', 'pointerleave', 'pointercancel']) button.addEventListener(end, stop);
  }

  $('sn-compare').addEventListener('click', () => {
    if (snaps.picked.length !== 2) return;
    const [from, to] = [...snaps.picked].sort((a, b) => a - b);
    state.pair = { from, to };
    state.expanded = { grew: false, shrank: false };
    showView('overview');
  });
  $('sn-snapshot').addEventListener('click', () => {
    if (snaps.list) startSnapshot(snaps.list.root);
  });
  $('sn-cancel').addEventListener('click', cancelSnapshot);

  $('sn-cleanup').addEventListener('click', () => {
    snaps.confirming = 'cleanup';
    renderSnapshots();
    $('sn-cleanup-no').focus();
  });
  $('sn-cleanup-no').addEventListener('click', () => {
    snaps.confirming = null;
    renderSnapshots();
  });
  $('sn-cleanup-yes').addEventListener('click', runCleanup);

  $('sn-compact').addEventListener('click', () => {
    snaps.confirming = 'compact';
    renderSnapshots();
    $('sn-compact-no').focus();
  });
  $('sn-compact-no').addEventListener('click', () => {
    snaps.confirming = null;
    renderSnapshots();
  });
  $('sn-compact-yes').addEventListener('click', runCompact);
}
