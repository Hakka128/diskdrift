'use strict';

// Settings page: the tracked directories and their "automatic" switches,
// automatic snapshots (taken by Windows Task Scheduler, not by this app),
// and where the data is. Uses the helpers and `state` from app.js.

const auto = {
  state: null, // last `auto_state` document
  error: null,
  busy: false, // a change is being applied
  seq: 0,
};

/** Read automatic snapshots as they really are (settings + the system task). */
async function loadAutoState() {
  const seq = ++auto.seq;
  try {
    const result = await tauri.core.invoke('auto_state');
    if (seq !== auto.seq) return;
    auto.state = result;
    auto.error = null;
  } catch (err) {
    if (seq !== auto.seq) return;
    auto.error = String(err);
  }
  renderSettings();
  renderWelcomeAuto();
}

/** Apply a change and show what the system holds afterwards. */
async function changeAuto(command, args) {
  if (auto.busy) return;
  auto.busy = true;
  renderSettings();
  try {
    auto.state = await tauri.core.invoke(command, args);
    auto.error = null;
  } catch (err) {
    auto.error = String(err);
    // Re-read: the switch must show what is really there, not what was asked.
    try {
      auto.state = await tauri.core.invoke('auto_state');
    } catch {
      // Keep the error above.
    }
  }
  auto.busy = false;
  renderSettings();
  renderWelcomeAuto();
}

/** The schedule the page currently shows, as the commands take it. */
function shownSchedule() {
  const pressed = document.querySelector('#st-frequency [aria-pressed="true"]');
  return {
    frequency: pressed ? pressed.dataset.frequency : 'daily',
    time: $('st-time').value || '09:00',
  };
}

function renderSettings() {
  const data = state.data;
  if (!data) return;
  const now = new Date();
  const known = auto.state;
  const automatic = new Map(known ? known.roots.map((r) => [r.root, r.automatic]) : []);
  const canSchedule = Boolean(known && known.supported);

  $('st-roots').replaceChildren(
    ...data.roots.map((entry) => {
      const toggle = el('input', { type: 'checkbox', class: 'switch' });
      toggle.checked = automatic.get(entry.root) !== false;
      toggle.disabled = !canSchedule || auto.busy;
      toggle.addEventListener('change', () =>
        changeAuto('set_root_auto', { root: entry.root, automatic: toggle.checked }),
      );
      return el(
        'div',
        { class: 'st-root' },
        el(
          'div',
          { class: 'st-root-text' },
          el('span', { class: 'mono st-path selectable', text: entry.root }),
          el('span', {
            class: 'quiet',
            text: `${formatCount(entry.snapshot_count)} 个快照 · 上次是${formatWhen(entry.latest.created_at, now)}`,
          }),
        ),
        el('label', { class: 'st-root-auto' }, el('span', { class: 'soft', text: '自动拍' }), toggle),
      );
    }),
  );

  $('st-data-dir').textContent = data.status.data_dir;
  $('st-db-size').textContent = formatSize(data.status.database_size_bytes);
  renderAutoCard(now);
}

function renderAutoCard(now) {
  const known = auto.state;
  const canSchedule = Boolean(known && known.supported);
  const main = $('st-auto');
  main.checked = Boolean(known && known.active);
  main.disabled = !canSchedule || auto.busy;

  const frequency = known ? known.frequency : 'daily';
  for (const button of $('st-frequency').children) {
    button.setAttribute('aria-pressed', String(button.dataset.frequency === frequency));
    button.disabled = !canSchedule || auto.busy;
  }
  const time = $('st-time');
  if (known && document.activeElement !== time) time.value = known.time;
  time.disabled = !canSchedule || auto.busy;

  const problem = $('st-auto-problem');
  const trouble = auto.error || (known && known.problem);
  problem.hidden = !trouble;
  problem.textContent = trouble || '';

  // Only what the controls above do not already show: which day "weekly"
  // means, and how the last automatic run went.
  const status = [];
  if (!known) {
    if (!auto.error) status.push('正在读取…');
  } else if (!known.supported) {
    status.push('这台电脑上不能自动拍：需要 Windows 的任务计划。');
  } else if (known.active && frequency === 'weekly') {
    status.push('每周在周一拍。');
  }
  if (known && known.last_run) {
    const run = known.last_run;
    const parts = [`上次自动运行是${formatWhen(run.at, now)}`];
    if (run.taken) parts.push(`拍了 ${run.taken} 个目录`);
    if (run.skipped) parts.push(`跳过 ${run.skipped} 个`);
    if (run.failed) parts.push(`${run.failed} 个没成功`);
    status.push(`${parts.join('，')}${run.note ? `（${run.note}）` : ''}。`);
  }
  $('st-auto-status').hidden = status.length === 0;
  $('st-auto-status').textContent = status.join(' ');

  const dev = $('st-auto-dev');
  dev.hidden = !(known && known.development_build);
  if (known) {
    dev.textContent =
      `这是开发版：任务指向 ${known.program}，这个文件被挪动或删掉后任务就会失效。安装版会指向安装位置。`;
  }
}

// ── tray ─────────────────────────────────────────────────────────────

const trayCard = {
  state: null, // last `tray_state` document
  error: null,
  busy: false,
};

async function loadTrayState() {
  try {
    trayCard.state = await tauri.core.invoke('tray_state');
    trayCard.error = null;
  } catch (err) {
    trayCard.error = String(err);
  }
  renderTrayCard();
}

/** Apply both switches at once; the backend keeps them consistent. */
async function changeTray(keepInTray, startInTray) {
  if (trayCard.busy) return;
  trayCard.busy = true;
  renderTrayCard();
  try {
    trayCard.state = await tauri.core.invoke('set_tray', { keepInTray, startInTray });
    trayCard.error = null;
  } catch (err) {
    trayCard.error = String(err);
    try {
      trayCard.state = await tauri.core.invoke('tray_state');
    } catch {
      // Keep the error above.
    }
  }
  trayCard.busy = false;
  renderTrayCard();
}

function renderTrayCard() {
  const known = trayCard.state;
  const keep = $('st-tray-keep');
  const start = $('st-tray-start');
  keep.checked = Boolean(known && known.keep_in_tray);
  start.checked = Boolean(known && known.start_in_tray);
  keep.disabled = !known || trayCard.busy;
  start.disabled = !known || trayCard.busy;

  const problem = $('st-tray-problem');
  const trouble = trayCard.error || (known && known.problem);
  problem.hidden = !trouble;
  problem.textContent = trouble || '';

  const dev = $('st-tray-dev');
  dev.hidden = !(known && known.development_build && known.start_in_tray);
  if (known) {
    dev.textContent = `这是开发版：开机启动项指向 ${known.program}，这个文件被挪动或删掉后就不会启动了。`;
  }
}

// Fast scans: snapshots read from the NTFS volume index by a helper that
// Windows lets run with administrator rights once the user has allowed it.
const fastScan = {
  state: null, // last `fast_scan_state` document
  error: null, // reading or saving failed
  problem: null, // the last setup did not work (this session)
  busy: false,
};

async function loadFastScan() {
  try {
    fastScan.state = await tauri.core.invoke('fast_scan_state');
    fastScan.error = null;
  } catch (err) {
    fastScan.error = String(err);
  }
  renderFastScan();
}

/** Ask Windows for the rights and set the helper up. True when it worked. */
async function setUpFastScan() {
  if (fastScan.busy) return false;
  fastScan.busy = true;
  renderFastScan();
  let worked = false;
  try {
    fastScan.state = await tauri.core.invoke('set_up_fast_scan');
    fastScan.problem = null;
    worked = true;
  } catch (err) {
    fastScan.problem = String(err);
  }
  fastScan.busy = false;
  await loadFastScan();
  return worked;
}

/**
 * Before a snapshot: the first time, offer fast scans. Resolves once the user
 * has chosen (and Windows has asked, if they said yes); the snapshot then
 * goes on either way.
 */
async function offerFastScan() {
  let known;
  try {
    known = await tauri.core.invoke('fast_scan_state');
  } catch {
    return;
  }
  fastScan.state = known;
  if (!known.supported || !known.enabled || known.setup !== 'missing' || known.declined) return;
  if ((await askFastScan()) === 'later') {
    try {
      await tauri.core.invoke('decline_fast_scan');
    } catch {
      // Asked again next time: no harm done.
    }
    return;
  }
  await setUpFastScan();
}

/** Show the offer; resolves with 'enable' or 'later' (Esc means later). */
function askFastScan() {
  const dialog = $('fast-offer');
  return new Promise((resolve) => {
    const answer = (choice) => {
      dialog.close();
      resolve(choice);
    };
    $('fast-offer-enable').onclick = () => answer('enable');
    $('fast-offer-later').onclick = () => answer('later');
    dialog.oncancel = (event) => {
      event.preventDefault();
      answer('later');
    };
    dialog.showModal();
    $('fast-offer-enable').focus();
  });
}

function renderFastScan() {
  const known = fastScan.state;
  $('st-fast').hidden = !known || !known.supported;
  if (!known) return;

  const toggle = $('st-fast-on');
  toggle.checked = known.enabled;
  toggle.disabled = fastScan.busy;

  let text = '';
  let action = '';
  let primary = true;
  let trouble = fastScan.error || '';
  if (!known.enabled) {
    text = '已关闭，逐个目录扫描。';
  } else if (known.setup === 'missing') {
    if (fastScan.problem) {
      trouble = fastScan.problem;
      action = '再试一次';
      primary = false;
    } else {
      text = '还需要管理员授权一次。授权之前仍逐个目录扫描。';
      action = '授权';
    }
  } else {
    text = '已授权。';
    if (known.last) {
      text += `上次快速扫描：${formatWhen(known.last.at, new Date())}，${known.last.root} 用了 ${known.last.seconds.toFixed(1)} 秒。`;
    }
    if (known.setup === 'outdated') {
      text += '快速扫描组件是旧版本，重新授权就会更新。';
      action = '重新授权';
      primary = false;
    }
  }
  const status = $('st-fast-status');
  status.hidden = !text;
  status.textContent = text;

  const others = known.enabled ? known.other_roots : [];
  const other = $('st-fast-other');
  other.hidden = others.length === 0;
  other.textContent = others.length
    ? `${others.join('、')} 不在本机的 NTFS 磁盘上，仍逐个目录扫描。`
    : '';

  const problem = $('st-fast-problem');
  problem.hidden = !trouble;
  problem.textContent = trouble;

  const button = $('st-fast-setup');
  button.hidden = !action;
  button.disabled = fastScan.busy;
  button.textContent = fastScan.busy ? '等待 Windows 确认…' : action;
  button.className = `btn ${primary ? 'btn-primary' : 'btn-outline'} btn-start`;
}

/** The switch on the first-run "done" card: every day at nine. */
function renderWelcomeAuto() {
  const known = auto.state;
  const toggle = $('welcome-auto');
  toggle.checked = Boolean(known && known.active);
  toggle.disabled = !known || !known.supported || auto.busy;
  const note = $('welcome-auto-note');
  let text = '';
  if (auto.error) text = auto.error;
  else if (known && !known.supported) text = '这台电脑上不能自动拍：需要 Windows 的任务计划。';
  else if (known && known.problem) text = known.problem;
  else if (known && known.active) text = `已经设好：每天 ${known.time} 自动拍。`;
  note.hidden = !text;
  note.textContent = text;
}

function initSettings() {
  $('st-add').addEventListener('click', async () => {
    const current = state.data && state.data.current;
    const picked = await pickFolder(current ? current.root : null);
    if (picked) startSnapshot(picked);
  });
  $('st-cancel').addEventListener('click', cancelSnapshot);
  $('st-open-data').addEventListener('click', async () => {
    if (!state.data) return;
    try {
      await tauri.core.invoke('open_folder', { path: state.data.status.data_dir });
    } catch (err) {
      showBanner('error', String(err));
    }
  });
  $('st-to-snapshots').addEventListener('click', () => showView('snapshots'));
  // The project's GitHub page, in the system browser. The address lives in
  // the backend; the page only asks for it to be opened.
  $('st-developer').addEventListener('click', async () => {
    try {
      await tauri.core.invoke('open_project_page');
    } catch (err) {
      showBanner('error', String(err));
    }
  });

  // Every change is applied at once; the page then shows what the system has.
  $('st-auto').addEventListener('change', () =>
    changeAuto('set_auto_snapshot', { enabled: $('st-auto').checked, ...shownSchedule() }),
  );
  for (const button of $('st-frequency').children) {
    button.addEventListener('click', () => {
      if (button.getAttribute('aria-pressed') === 'true') return;
      changeAuto('set_auto_snapshot', {
        enabled: $('st-auto').checked,
        frequency: button.dataset.frequency,
        time: shownSchedule().time,
      });
    });
  }
  $('st-time').addEventListener('change', () => {
    if (!/^\d\d:\d\d$/.test($('st-time').value)) return;
    changeAuto('set_auto_snapshot', { enabled: $('st-auto').checked, ...shownSchedule() });
  });

  // Starting into the tray needs the tray: switching "start" on switches
  // "keep" on, and switching "keep" off switches "start" off.
  $('st-tray-keep').addEventListener('change', () => {
    const keep = $('st-tray-keep').checked;
    changeTray(keep, keep && $('st-tray-start').checked);
  });
  $('st-tray-start').addEventListener('change', () => {
    const start = $('st-tray-start').checked;
    changeTray(start || $('st-tray-keep').checked, start);
  });

  $('st-fast-on').addEventListener('change', async () => {
    if (fastScan.busy) return;
    fastScan.busy = true;
    renderFastScan();
    try {
      fastScan.state = await tauri.core.invoke('set_fast_scan', {
        enabled: $('st-fast-on').checked,
      });
      fastScan.error = null;
    } catch (err) {
      fastScan.error = String(err);
    }
    fastScan.busy = false;
    renderFastScan();
  });
  $('st-fast-setup').addEventListener('click', () => setUpFastScan());

  // "立即快照" in the tray menu: the same as the button on the overview.
  tauri.event
    .listen('tray-snapshot', () => {
      const current = state.data && state.data.current;
      if (current) startSnapshot(current.root);
    })
    .catch(() => {});

  $('welcome-auto').addEventListener('change', () =>
    changeAuto('set_auto_snapshot', {
      enabled: $('welcome-auto').checked,
      frequency: 'daily',
      time: '09:00',
    }),
  );
}
