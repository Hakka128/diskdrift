'use strict';

// In-app updates: the bar at the bottom when a new version is out, the
// confirmation, and the About panel's switch and button. The backend does
// the checking, downloading (signature verified) and installing; it checks
// by itself only when the user allowed it, at most once a day. Uses the
// helpers and `state` from app.js.

const upd = {
  state: null, // last `update_state` document
  // The bar: 'hidden' | 'available' | 'downloading' | 'ready' | 'failed'
  phase: 'hidden',
  dismissed: false, // × on the bar: not again until the next start
  received: 0, // bytes downloaded so far
  total: null, // bytes to download, when known
  problem: null, // why the last download or install failed
  checking: false, // the About panel's check runs
  checkProblem: null, // why it failed
  checkedNow: false, // a check ran in this session
};

async function loadUpdateState() {
  try {
    upd.state = await tauri.core.invoke('update_state');
  } catch {
    upd.state = null;
  }
  renderUpdateAbout();
  return upd.state;
}

/** The guide asks whether to check by itself: only when it can, and only once. */
async function ensureUpdateStep() {
  const known = upd.state || (await loadUpdateState());
  state.updateStep = Boolean(known && known.supported && known.automatic === null);
  return state.updateStep;
}

/** After start-up (and the guide): check by itself when allowed and due. */
async function autoCheckForUpdate() {
  const known = upd.state || (await loadUpdateState());
  if (!known || !known.supported || known.automatic !== true) return;
  try {
    upd.state = await tauri.core.invoke('check_for_update', { manual: false });
  } catch {
    return; // Quietly: the next start tries again.
  }
  showFoundUpdate();
}

/** The About panel's button. */
async function checkForUpdateNow() {
  if (upd.checking) return;
  upd.checking = true;
  upd.checkProblem = null;
  renderUpdateAbout();
  try {
    upd.state = await tauri.core.invoke('check_for_update', { manual: true });
    upd.checkedNow = true;
  } catch (err) {
    upd.checkProblem = String(err);
  }
  upd.checking = false;
  renderUpdateAbout();
  showFoundUpdate();
}

/** A new version known: the bar offers it, unless it was put away. */
function showFoundUpdate() {
  const known = upd.state;
  if (!known || !known.available) return;
  if (upd.phase === 'hidden' && !upd.dismissed) upd.phase = known.downloaded ? 'ready' : 'available';
  renderUpdateBar();
  renderUpdateAbout();
}

async function setUpdateCheck(enabled) {
  try {
    upd.state = await tauri.core.invoke('set_update_check', { enabled });
  } catch (err) {
    showBanner('error', String(err));
  }
  renderUpdateAbout();
}

function renderUpdateBar() {
  const bar = $('update-bar');
  const known = upd.state;
  const available = known && known.available;
  const phase = available ? upd.phase : 'hidden';
  bar.hidden = phase === 'hidden' || state.welcome !== null;
  bar.dataset.state = phase;
  bar.setAttribute('role', phase === 'failed' ? 'alert' : 'status');
  if (bar.hidden) return;

  const version = available.version;
  const text = $('update-bar-text');
  if (phase === 'available') {
    const [before, after] = t('DiskDrift {version} 已发布。').split('{version}');
    text.replaceChildren(before, el('strong', { class: 'num', text: version }), after || '');
  } else if (phase === 'downloading') {
    text.textContent = t('正在下载 {version}…', { version });
  } else if (phase === 'ready') {
    text.textContent = t('{version} 已经下载好，重启 DiskDrift 就完成更新。', { version });
  } else {
    text.textContent = upd.problem || t('更新没有成功。现在的版本不受影响。');
  }

  $('update-bar-progress').hidden = phase !== 'downloading';
  if (phase === 'downloading') {
    const share = upd.total ? Math.min(100, (upd.received / upd.total) * 100) : 0;
    $('update-bar-fill').style.width = `${share.toFixed(1)}%`;
    $('update-bar-amount').textContent = upd.total
      ? `${formatSize(upd.received)} / ${formatSize(upd.total)}`
      : formatSize(upd.received);
  }

  const main = $('update-bar-main');
  main.textContent = {
    available: t('查看更新'),
    downloading: t('取消'),
    ready: t('重启并更新'),
    failed: t('再试一次'),
  }[phase];
  main.className = `btn ${phase === 'available' || phase === 'ready' ? 'btn-primary' : 'btn-outline'} btn-small`;
  $('update-bar-later').hidden = phase !== 'ready';
  $('update-bar-close').hidden = phase === 'downloading' || phase === 'ready';
}

function renderUpdateAbout() {
  const known = upd.state;
  $('st-version').textContent = known ? known.current : '';
  $('st-updates').hidden = !known || !known.supported;
  if (!known || !known.supported) return;

  const toggle = $('st-update-auto');
  toggle.checked = known.automatic === true;
  $('st-update-check').disabled = upd.checking || upd.phase === 'downloading';

  const status = $('st-update-status');
  const open = $('st-update-open');
  status.classList.toggle('is-problem', Boolean(upd.checkProblem));
  open.hidden = true;
  if (upd.checking) {
    status.textContent = t('正在检查…');
  } else if (upd.checkProblem) {
    status.textContent = upd.checkProblem;
  } else if (known.available) {
    status.textContent = t('{version} 已发布。', { version: known.available.version });
    open.hidden = false;
  } else if (known.last_check) {
    const when = formatWhen(known.last_check, new Date());
    status.textContent = upd.checkedNow
      ? t('已是最新版本 · 上次检查：{when}', { when })
      : t('上次检查：{when}', { when });
  } else {
    status.textContent = '';
  }
}

/**
 * The release notes, as a few plain lines: the top-level list items (a
 * wrapped item joined back into one line), else the first paragraphs.
 */
function noteLines(notes) {
  if (!notes) return [];
  const plain = (line) =>
    line
      .replace(/\*\*([^*]+)\*\*/g, '$1')
      .replace(/`([^`]+)`/g, '$1')
      .replace(/\[([^\]]+)\]\([^)]*\)/g, '$1')
      .replace(/\s+/g, ' ')
      .trim();
  const items = [];
  let current = null;
  for (const line of notes.split(/\r?\n/)) {
    const top = line.match(/^[-*]\s+(.*)$/);
    if (top) {
      current = [top[1]];
      items.push(current);
    } else if (current && /^\s+\S/.test(line) && !/^\s+[-*]\s+/.test(line)) {
      current.push(line.trim()); // the wrapped rest of an item
    } else {
      current = null; // a nested item, a heading or a blank line ends it
    }
  }
  const lines = items.length
    ? items.map((parts) => parts.join(' '))
    : notes.split(/\n\s*\n/).filter((block) => !block.trim().startsWith('#'));
  return lines.map(plain).filter(Boolean).slice(0, 5);
}

function openUpdateDialog() {
  const known = upd.state;
  const available = known && known.available;
  if (!available) return;
  const now = new Date();
  $('update-title').textContent = t('更新到 DiskDrift {version}？', { version: available.version });
  $('update-current').textContent = known.current;
  $('update-size').textContent = available.size_bytes ? formatSize(available.size_bytes) : '—';
  $('update-date').textContent = available.date ? formatDate(available.date, now) : '—';
  const lines = noteLines((I18N.lang === 'zh' && available.notes_zh) || available.notes);
  $('update-notes').replaceChildren(...lines.map((line) => el('li', { text: line })));
  $('update-notes').hidden = lines.length === 0;
  const dialog = $('update-dialog');
  $('update-later').onclick = () => dialog.close();
  $('update-go').onclick = () => {
    dialog.close();
    downloadUpdate();
  };
  $('update-release-page').onclick = () =>
    tauri.core.invoke('open_release_page', { version: available.version }).catch((err) => showBanner('error', String(err)));
  dialog.showModal();
  $('update-go').focus();
}

async function downloadUpdate() {
  if (upd.phase === 'downloading') return;
  upd.phase = 'downloading';
  upd.received = 0;
  upd.total = (upd.state && upd.state.available && upd.state.available.size_bytes) || null;
  upd.problem = null;
  upd.dismissed = false;
  renderUpdateBar();
  renderUpdateAbout();
  const progress = new tauri.core.Channel();
  progress.onmessage = ([received, total]) => {
    upd.received = received;
    if (total) upd.total = total;
    renderUpdateBar();
  };
  try {
    await tauri.core.invoke('download_update', { onProgress: progress });
    upd.phase = 'ready';
  } catch (err) {
    if (upd.phase === 'hidden') return; // Cancelled.
    upd.phase = 'failed';
    upd.problem = String(err);
  }
  renderUpdateBar();
  renderUpdateAbout();
}

async function installUpdate() {
  try {
    // On success the app quits here; the installer opens it again.
    await tauri.core.invoke('install_update');
  } catch (err) {
    upd.phase = 'failed';
    upd.problem = String(err);
    renderUpdateBar();
  }
}

function initUpdates() {
  $('update-bar-main').addEventListener('click', () => {
    if (upd.phase === 'available') openUpdateDialog();
    else if (upd.phase === 'downloading') {
      upd.phase = 'hidden';
      upd.dismissed = true;
      tauri.core.invoke('cancel_update_download').catch(() => {});
      renderUpdateBar();
      renderUpdateAbout();
    } else if (upd.phase === 'ready') installUpdate();
    else if (upd.phase === 'failed') downloadUpdate();
  });
  $('update-bar-later').addEventListener('click', () => {
    upd.phase = 'hidden';
    upd.dismissed = true;
    renderUpdateBar();
  });
  $('update-bar-close').addEventListener('click', () => {
    upd.phase = 'hidden';
    upd.dismissed = true;
    renderUpdateBar();
  });
  $('st-update-auto').addEventListener('change', () => setUpdateCheck($('st-update-auto').checked));
  $('st-update-check').addEventListener('click', checkForUpdateNow);
  $('st-update-open').addEventListener('click', () => {
    if (upd.state && upd.state.downloaded) {
      upd.phase = 'ready';
      upd.dismissed = false;
      renderUpdateBar();
    } else openUpdateDialog();
  });
}
