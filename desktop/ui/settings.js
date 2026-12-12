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
    time: timePicker.value,
  };
}

// The time field: 24-hour, hours and minutes (in fives) in two columns. A
// minute closes it; so do a click elsewhere and Enter; Esc puts it back.
const timePicker = {
  value: '09:00', // what the schedule has
  hour: 9, // what the open field shows
  minute: 0,
  before: null, // the value when it opened, for Esc
};

function setTimeShown(value) {
  timePicker.value = value;
  $('st-time-text').textContent = value;
}

function openTimePicker() {
  const [hour, minute] = timePicker.value.split(':').map(Number);
  timePicker.hour = hour;
  timePicker.minute = minute;
  timePicker.before = timePicker.value;
  renderTimeColumns();
  closeMenus();
  $('st-time-menu').hidden = false;
  $('st-time').setAttribute('aria-expanded', 'true');
  for (const list of [$('st-time-hours'), $('st-time-minutes')]) {
    const chosen = list.querySelector('[aria-selected="true"]');
    if (chosen) chosen.scrollIntoView({ block: 'center' });
  }
  const hourButton = $('st-time-hours').querySelector('[aria-selected="true"]');
  if (hourButton) hourButton.focus();
}

function renderTimeColumns() {
  const minutes = Array.from({ length: 12 }, (_, i) => i * 5);
  if (!minutes.includes(timePicker.minute)) minutes.push(timePicker.minute);
  minutes.sort((a, b) => a - b);
  const option = (value, chosen, pick) => {
    const button = el('button', {
      type: 'button',
      class: 'time-option',
      role: 'option',
      'aria-selected': String(chosen),
      tabindex: chosen ? '0' : '-1',
      text: pad2(value),
    });
    button.addEventListener('click', () => pick(value));
    return button;
  };
  $('st-time-hours').replaceChildren(
    ...Array.from({ length: 24 }, (_, h) =>
      option(h, h === timePicker.hour, (value) => {
        timePicker.hour = value;
        renderTimeColumns();
        $('st-time-hours').querySelector('[aria-selected="true"]').focus();
        setTimeShown(`${pad2(timePicker.hour)}:${pad2(timePicker.minute)}`);
      }),
    ),
  );
  $('st-time-minutes').replaceChildren(
    ...minutes.map((m) =>
      option(m, m === timePicker.minute, (value) => {
        timePicker.minute = value;
        setTimeShown(`${pad2(timePicker.hour)}:${pad2(timePicker.minute)}`);
        closeMenus();
        $('st-time').focus();
      }),
    ),
  );
}

/** The field closed: save the time if it changed. */
function commitTime() {
  const before = timePicker.before;
  timePicker.before = null;
  if (before === null || before === timePicker.value) return;
  changeAuto('set_auto_snapshot', { enabled: $('st-auto').checked, ...shownSchedule() });
}

/** ↑ ↓ within a column, ← → between them, Enter keeps, Esc puts back. */
function onTimeKey(event) {
  const lists = [$('st-time-hours'), $('st-time-minutes')];
  const list = event.target.closest('.time-list');
  if (event.key === 'Escape') {
    event.stopPropagation();
    setTimeShown(timePicker.before || timePicker.value);
    timePicker.before = null;
    closeMenus();
    $('st-time').focus();
    return;
  }
  if (event.key === 'Enter' && list) {
    event.preventDefault();
    event.stopPropagation();
    event.target.click();
    if (list === lists[0]) {
      closeMenus();
      $('st-time').focus();
    }
    return;
  }
  if (!list) return;
  const options = [...list.children];
  const at = options.indexOf(event.target);
  let next = null;
  if (event.key === 'ArrowDown') next = options[Math.min(options.length - 1, at + 1)];
  if (event.key === 'ArrowUp') next = options[Math.max(0, at - 1)];
  if (event.key === 'ArrowRight' || event.key === 'ArrowLeft') {
    const other = lists[list === lists[0] ? 1 : 0];
    next = other.querySelector('[aria-selected="true"]') || other.firstElementChild;
  }
  if (!next) return;
  event.preventDefault();
  event.stopPropagation();
  next.focus();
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
            text: t('{count} 个快照 · 上次是{when}', {
              count: formatCount(entry.snapshot_count),
              n: entry.snapshot_count,
              when: formatWhen(entry.latest.created_at, now),
            }),
          }),
        ),
        el('label', { class: 'st-root-auto' }, el('span', { class: 'soft', text: t('自动拍') }), toggle),
        rootMoreButton(entry.root, data.roots.length === 1),
      );
    }),
  );

  $('st-data-dir').textContent = data.status.data_dir;
  $('st-db-size').textContent = formatSize(data.status.database_size_bytes);
  renderAutoCard(now);
}

/** The ⋯ of a tracked root: snapshot it now, see its space, remove it. */
function rootMoreButton(root, only) {
  const button = iconButton(t('{root} 的更多操作', { root }), t('更多操作'), [
    ['circle', { cx: 5, cy: 12, r: 1.6, fill: 'currentColor', stroke: 'none' }],
    ['circle', { cx: 12, cy: 12, r: 1.6, fill: 'currentColor', stroke: 'none' }],
    ['circle', { cx: 19, cy: 12, r: 1.6, fill: 'currentColor', stroke: 'none' }],
  ]);
  button.setAttribute('aria-haspopup', 'menu');
  button.addEventListener('click', (event) => {
    event.stopPropagation();
    const box = button.getBoundingClientRect();
    openContextMenu(box.right - 220, box.bottom + 4, null, [
      { label: t('立即快照'), disabled: Boolean(state.scan), action: () => startSnapshot(root) },
      {
        label: t('在空间占用中查看'),
        action: () => {
          selectRoot(root);
          sp.dir = null;
          showView('space');
        },
      },
      '-',
      {
        label: t('移除…'),
        danger: true,
        disabled: only || Boolean(state.scan),
        sub: only ? t('这是唯一追踪的目录') : null,
        action: () => askRemoveRoot(root),
      },
    ]);
  });
  return button;
}

/**
 * Ask before a root stops being tracked, with what goes (its snapshots and
 * about how much of the database), then remove it.
 */
async function askRemoveRoot(root) {
  let removal;
  try {
    removal = await tauri.core.invoke('root_removal', { root });
  } catch (err) {
    showBanner('error', String(err));
    return;
  }
  if (!removal) {
    showBanner('error', t('{root} 已经没有快照了。', { root }));
    refresh();
    return;
  }
  const count = removal.snapshot_ids.length;
  $('remove-title').textContent = t('不再追踪 {root}？', { root });
  $('remove-count').textContent = t('{count} 个', { count: formatCount(count), n: count });
  $('remove-size').textContent = t('数据库里约 {size}', { size: formatSize(removal.approx_bytes) });
  $('remove-error').hidden = true;

  const dialog = $('remove-dialog');
  const confirm = $('remove-confirm');
  const cancel = $('remove-cancel');
  confirm.disabled = removal.only_root;
  cancel.disabled = false;
  cancel.onclick = () => dialog.close();
  confirm.onclick = async () => {
    confirm.disabled = true;
    cancel.disabled = true;
    try {
      const removed = await tauri.core.invoke('remove_root', { root, previewed: removal.snapshot_ids });
      dialog.close();
      if (state.root === root) {
        state.root = null;
        forget(STORE_ROOT);
        state.pair = null;
        state.inspectPath = null;
        sp.dir = null;
      }
      showBanner('ok', t('已不再追踪 {root}，删除了 {count} 个快照。压缩数据库后文件才会变小。', {
        root,
        count: formatCount(removed),
        n: removed,
      }));
      await refresh();
    } catch (err) {
      $('remove-error').hidden = false;
      $('remove-error').textContent = String(err);
      confirm.disabled = false;
      cancel.disabled = false;
    }
  };
  dialog.showModal();
  cancel.focus();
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
  if (known && $('st-time-menu').hidden) setTimeShown(known.time);
  time.disabled = !canSchedule || auto.busy;

  const problem = $('st-auto-problem');
  const trouble = auto.error || (known && known.problem);
  problem.hidden = !trouble;
  problem.textContent = trouble || '';

  // Only what the controls above do not already show: which day "weekly"
  // means, and how the last automatic run went.
  const status = [];
  if (!known) {
    if (!auto.error) status.push(t('正在读取…'));
  } else if (!known.supported) {
    status.push(t('这台电脑上不能自动拍：需要 Windows 的任务计划。'));
  } else if (known.active && frequency === 'weekly') {
    status.push(t('每周在周一拍。'));
  }
  if (known && known.last_run) {
    const run = known.last_run;
    const parts = [t('上次自动运行是{when}', { when: formatWhen(run.at, now) })];
    if (run.taken) parts.push(t('拍了 {n} 个目录', { n: run.taken }));
    if (run.skipped) parts.push(t('跳过 {n} 个', { n: run.skipped }));
    if (run.failed) parts.push(t('{n} 个没成功', { n: run.failed }));
    const line = parts.join(t('，'));
    status.push(run.note ? t('{line}（{note}）。', { line, note: run.note }) : t('{line}。', { line }));
  }
  $('st-auto-status').hidden = status.length === 0;
  $('st-auto-status').textContent = status.join(' ');

  const dev = $('st-auto-dev');
  dev.hidden = !(known && known.development_build);
  if (known) {
    dev.textContent = t(
      '这是开发版：任务指向 {program}，这个文件被挪动或删掉后任务就会失效。安装版会指向安装位置。',
      { program: known.program },
    );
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
    dev.textContent = t('这是开发版：开机启动项指向 {program}，这个文件被挪动或删掉后就不会启动了。', {
      program: known.program,
    });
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

/**
 * Ask Windows for the rights and set the helper up. True when it worked.
 * `onChange` is told when it starts and ends, for the page that asked.
 */
async function setUpFastScan(onChange) {
  if (fastScan.busy) return false;
  fastScan.busy = true;
  renderFastScan();
  if (onChange) onChange();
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
  if (onChange) onChange();
  return worked;
}

// The floating bar at the bottom of the app, checked once per start while
// fast scans are on but not set up. × hides it until the next start;
// switching fast scans off in the settings stops it.
const fastHint = {
  state: 'hidden', // 'hidden' | 'off' | 'wait' | 'refused' | 'on'
  dismissed: false,
  timer: 0,
};

async function checkFastHint() {
  if (fastHint.dismissed || state.welcome !== null) return;
  let known;
  try {
    known = await tauri.core.invoke('fast_scan_state');
  } catch {
    return;
  }
  fastScan.state = known;
  if (!known.supported || !known.enabled || known.setup !== 'missing') return;
  fastHint.state = 'off';
  renderFastHint();
}

function renderFastHint() {
  const bar = $('fast-hint');
  const step = fastHint.state;
  bar.hidden = step === 'hidden' || state.welcome !== null;
  bar.dataset.state = step;
  bar.setAttribute('role', step === 'refused' ? 'alert' : 'status');
  $('fast-hint-text').textContent =
    {
      off: t('快速扫描还没开启：整个 C 盘几秒就能扫完，现在逐个目录要几十秒。'),
      wait: t('等待 Windows 确认…'),
      refused: fastScan.problem || t('没有获得授权，仍逐个目录扫描。'),
      on: t('快速扫描已开启，下次快照就会用上。'),
    }[step] || '';
  const action = $('fast-hint-action');
  action.hidden = step === 'on';
  action.disabled = step === 'wait';
  action.textContent = step === 'refused' ? t('再试一次') : t('开启');
  action.className = `btn ${step === 'refused' ? 'btn-outline' : 'btn-primary'} btn-small`;
  $('fast-hint-close').hidden = step === 'wait';
}

async function enableFromHint() {
  window.clearTimeout(fastHint.timer);
  fastHint.state = 'wait';
  renderFastHint();
  const worked = await setUpFastScan();
  fastHint.state = worked ? 'on' : 'refused';
  renderFastHint();
  if (worked) {
    fastHint.timer = window.setTimeout(() => {
      fastHint.state = 'hidden';
      renderFastHint();
    }, 4000);
  }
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
    text = t('已关闭，逐个目录扫描。');
  } else if (known.setup === 'missing') {
    if (fastScan.problem) {
      trouble = fastScan.problem;
      action = t('再试一次');
      primary = false;
    } else {
      text = t('还需要管理员授权一次。授权之前仍逐个目录扫描。');
      action = t('授权');
    }
  } else {
    text = t('已授权。');
    if (known.last) {
      text += t('上次快速扫描：{when}，{root} 用了 {secs} 秒。', {
        when: formatWhen(known.last.at, new Date()),
        root: known.last.root,
        secs: known.last.seconds.toFixed(1),
      });
    }
    if (known.setup === 'outdated') {
      text += t('快速扫描组件是旧版本，重新授权就会更新。');
      action = t('重新授权');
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
    ? t('{roots} 不在本机的 NTFS 磁盘上，仍逐个目录扫描。', { roots: others.join(t('、')), n: others.length })
    : '';

  const problem = $('st-fast-problem');
  problem.hidden = !trouble;
  problem.textContent = trouble;

  const button = $('st-fast-setup');
  button.hidden = !action;
  button.disabled = fastScan.busy;
  button.textContent = fastScan.busy ? t('等待 Windows 确认…') : action;
  button.className = `btn ${primary ? 'btn-primary' : 'btn-outline'} btn-start`;

  // Set up or switched off elsewhere: the floating bar has nothing to offer.
  if ((known.setup !== 'missing' || !known.enabled) && ['off', 'refused'].includes(fastHint.state)) {
    fastHint.state = 'hidden';
    renderFastHint();
  }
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
  else if (known && !known.supported) text = t('这台电脑上不能自动拍：需要 Windows 的任务计划。');
  else if (known && known.problem) text = known.problem;
  else if (known && known.active) text = t('已经设好：每天 {time} 自动拍。', { time: known.time });
  note.hidden = !text;
  note.textContent = text;
}

// ── look and language ────────────────────────────────────────────────

function renderAppearance() {
  for (const button of $('st-theme').children) {
    button.setAttribute('aria-pressed', String(button.dataset.choice === appearance.theme));
    button.disabled = appearance.busy;
  }
  $('st-lang-text').textContent =
    appearance.language === 'system'
      ? t('跟随系统（{name}）', { name: languageName(appearance.system_lang) })
      : languageName(appearance.lang);
  $('st-lang').disabled = appearance.busy;
  const problem = $('st-appearance-problem');
  problem.hidden = !appearance.error;
  problem.textContent = appearance.error || '';
}

/** 跟随系统 / 简体中文 / English, each language in its own words. */
function openLanguageMenu() {
  const choices = [
    { id: 'system', label: t('跟随系统'), sub: languageName(appearance.system_lang) },
    { id: 'zh-CN', label: '简体中文', lang: 'zh-CN' },
    { id: 'en', label: 'English', lang: 'en' },
  ];
  const items = choices.map((choice) => {
    const item = el(
      'button',
      {
        type: 'button',
        class: 'menu-item',
        role: 'menuitemradio',
        lang: choice.lang || null,
        'aria-checked': String(choice.id === appearance.language),
      },
      el('span', { text: choice.label }),
      choice.sub ? el('span', { class: 'menu-item-sub', text: choice.sub }) : null,
    );
    item.addEventListener('click', () => {
      closeMenus();
      $('st-lang').focus();
      if (choice.id !== appearance.language) setAppearance(appearance.theme, choice.id);
    });
    return item;
  });
  openMenu($('st-lang'), $('st-lang-menu'), items);
}

function initSettings() {
  for (const button of $('st-theme').children) {
    button.addEventListener('click', () => {
      if (button.dataset.choice !== appearance.theme) setAppearance(button.dataset.choice, appearance.language);
    });
  }
  $('st-lang').addEventListener('click', () => {
    if ($('st-lang-menu').hidden) openLanguageMenu();
    else closeMenus();
  });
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
  $('st-time').addEventListener('click', () => {
    if ($('st-time-menu').hidden) openTimePicker();
    else closeMenus();
  });
  $('st-time-menu').addEventListener('keydown', onTimeKey);
  $('st-time-menu').addEventListener('menuclose', commitTime);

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
  $('fast-hint-action').addEventListener('click', enableFromHint);
  $('fast-hint-close').addEventListener('click', () => {
    window.clearTimeout(fastHint.timer);
    fastHint.state = 'hidden';
    fastHint.dismissed = true;
    renderFastHint();
  });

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
