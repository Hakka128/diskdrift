'use strict';

// Junk cleaning: the overview's card, the confirmation and its progress, and
// the settings' panel. The backend finds and deletes; see desktop/src/clean.rs.
// Uses the helpers and `state` from app.js.

/** Below this the overview shows no card: not worth a click. */
const JUNK_WORTH_SHOWING = 100 * 1024 * 1024;

const junk = {
  summary: null, // last `junk_summary`
  checking: false,
  chosen: new Set(), // the dialog's ticks, by id
  phase: 'choose', // the dialog: 'choose' | 'working' | 'done'
  progress: null,
  outcome: null,
  problem: null,
};

/** Check for junk, as after a snapshot: only when the user wants it. */
async function checkJunk() {
  if (junk.checking) return;
  junk.checking = true;
  renderJunkCard();
  try {
    junk.summary = await tauri.core.invoke('junk_summary', { whenChecking: true });
  } catch {
    junk.summary = null; // Quietly: the next snapshot checks again.
  }
  junk.checking = false;
  renderJunkCard();
}

/** The kinds that count, with something old enough in them. */
function junkCounted(summary) {
  return summary.categories.filter((c) => c.on && !c.running && c.bytes > 0);
}

function junkTotal(rows) {
  return rows.reduce((sum, c) => sum + c.bytes, 0);
}

function renderJunkCard() {
  const card = $('junk-card');
  if (!card) return;
  const summary = junk.summary;
  const now = new Date();
  const total = summary ? junkTotal(junkCounted(summary)) : 0;
  const last = summary && summary.last;
  const recent = last && now - new Date(last.at_ms) < 86_400_000;
  let state = 'hidden';
  if (junk.checking && !summary) state = 'checking';
  else if (summary && summary.check && total >= JUNK_WORTH_SHOWING) state = 'ready';
  else if (summary && summary.check && recent) state = 'cleaned';
  card.hidden = state === 'hidden';
  card.dataset.state = state;
  if (card.hidden) return;

  const title = $('junk-title');
  const line = $('junk-line');
  const go = $('junk-go');
  go.hidden = state !== 'ready';
  line.hidden = false;
  if (state === 'checking') {
    title.textContent = t('正在检查可以清理的文件…');
    line.hidden = true;
  } else if (state === 'ready') {
    title.replaceChildren(t('可以清理 '), el('span', { class: 'num', text: formatSize(total) }));
    // The kinds that grew most this week: the history only DiskDrift has.
    const grew = junkCounted(summary)
      .filter((c) => c.week > 0)
      .sort((a, b) => b.week - a.week)
      .slice(0, 2);
    if (grew.length) {
      const names = grew.map((c) => c.name).join(t('和'));
      const week = grew.reduce((sum, c) => sum + c.week, 0);
      const [before, after] = t('{names}这 7 天多了 {size}', { names }).split('{size}');
      line.replaceChildren(before, el('span', { class: 'num junk-grew', text: formatSize(week) }), after || '');
    } else {
      line.hidden = true;
    }
  } else {
    const at = new Date(last.at_ms).toISOString();
    title.textContent = t('{when} 清理过', { when: formatWhen(at, now) });
    line.replaceChildren(t('腾出了 '), el('span', { class: 'num', text: formatSize(last.bytes) }));
  }
}

// ── The dialog ───────────────────────────────────────────────────────

function openJunkDialog() {
  const summary = junk.summary;
  if (!summary) return;
  junk.phase = 'choose';
  junk.outcome = null;
  junk.problem = null;
  junk.chosen = new Set(junkCounted(summary).map((c) => c.id));
  renderJunkDialog();
  $('junk-dialog').showModal();
}

function junkRows() {
  return junk.summary.categories.filter((c) => c.bytes > 0);
}

function junkChosenBytes() {
  return junkTotal(junkRows().filter((c) => junk.chosen.has(c.id) && !c.running));
}

function renderJunkDialog() {
  const phase = junk.phase;
  $('junk-choose').hidden = phase !== 'choose';
  $('junk-working').hidden = phase !== 'working';
  $('junk-done').hidden = phase !== 'done';
  const error = $('junk-error');
  error.hidden = !junk.problem;
  error.textContent = junk.problem || '';
  if (phase === 'choose') renderJunkChoice();
  else if (phase === 'working') renderJunkProgress();
  else renderJunkOutcome();
}

function renderJunkChoice() {
  const bytes = junkChosenBytes();
  $('junk-dialog-title').textContent = t('清理 {size}？', { size: formatSize(bytes) });
  const rows = junkRows().map((c) => {
    const box = el('input', { type: 'checkbox', class: 'junk-box' });
    box.checked = junk.chosen.has(c.id) && !c.running;
    box.disabled = Boolean(c.running);
    box.addEventListener('change', () => {
      if (box.checked) junk.chosen.add(c.id);
      else junk.chosen.delete(c.id);
      renderJunkChoice();
    });
    const where = c.running
      ? el('span', { class: 'junk-place', text: t('{name} 正在运行，关掉后才能清理', { name: c.running }) })
      : el('span', { class: 'junk-place mono', text: c.place || t('所有磁盘') });
    const name = el('label', { class: 'junk-name' }, box, el('span', { class: 'junk-text' }, el('span', { class: 'strong', text: c.name }), where));
    const week = c.week ? formatDelta(c.week) : '—';
    return el('tr', { class: box.checked ? '' : 'is-off' },
      el('td', {}, name),
      el('td', { class: 'num junk-size', text: formatSize(c.bytes) }),
      el('td', { class: `num junk-week ${c.week > 0 ? 'grow' : ''}`, text: week }));
  });
  $('junk-rows').replaceChildren(...rows);
  const go = $('junk-confirm');
  go.disabled = bytes === 0;
  go.textContent = t('永久删除 {size}', { size: formatSize(bytes) });
}

function renderJunkProgress() {
  const p = junk.progress;
  const share = p && p.total ? Math.min(100, (p.done / p.total) * 100) : 0;
  $('junk-fill').style.width = `${share.toFixed(1)}%`;
  $('junk-current').textContent = p ? p.name : '';
  $('junk-amount').textContent = p ? `${formatSize(p.done)} / ${formatSize(p.total)}` : '';
}

function renderJunkOutcome() {
  const o = junk.outcome;
  if (!o) return;
  $('junk-done-title').textContent = o.stopped
    ? t('已停止，腾出了 {size}', { size: formatSize(o.freed) })
    : t('腾出了 {size}', { size: formatSize(o.freed) });
  const lines = [];
  if (o.stopped && o.left > 0) lines.push(t('剩下的 {size} 没有动。', { size: formatSize(o.left) }));
  if (o.skipped > 0) {
    lines.push(t('跳过了 {n} 个正在使用或刚改过的文件，共 {size}。', { n: formatCount(o.skipped), size: formatSize(o.skipped_bytes) }));
  }
  for (const name of o.running) lines.push(t('{name}没有清理：浏览器开着。', { name }));
  $('junk-done-lines').replaceChildren(...lines.map((text) => el('p', { class: 'panel-text', text })));
}

async function startJunkClean() {
  const kinds = junkRows().filter((c) => junk.chosen.has(c.id) && !c.running).map((c) => c.id);
  if (!kinds.length) return;
  junk.phase = 'working';
  junk.progress = null;
  junk.problem = null;
  renderJunkDialog();
  const progress = new tauri.core.Channel();
  progress.onmessage = (p) => {
    junk.progress = p;
    if (junk.phase === 'working') renderJunkProgress();
  };
  try {
    junk.outcome = await tauri.core.invoke('clean_junk', { kinds, onProgress: progress });
    junk.phase = 'done';
  } catch (err) {
    junk.phase = 'choose';
    junk.problem = String(err);
  }
  renderJunkDialog();
  // What is left now, for the card and the settings.
  await checkJunk();
  if (state.view === 'settings') loadJunkSettings();
}

// ── Settings ─────────────────────────────────────────────────────────

let junkSettings = null;

async function loadJunkSettings() {
  try {
    junkSettings = await tauri.core.invoke('junk_summary', { whenChecking: false });
  } catch (err) {
    junkSettings = null;
    $('st-clean-problem').textContent = String(err);
    $('st-clean-problem').hidden = false;
  }
  renderJunkSettings();
}

function renderJunkSettings() {
  const s = junkSettings;
  $('st-clean').hidden = !s;
  if (!s) return;
  $('st-clean-check').checked = s.check;
  $('st-clean-kinds').replaceChildren(...s.categories.map((c) => {
    const box = el('input', { type: 'checkbox', class: 'switch' });
    box.checked = c.on;
    box.addEventListener('change', () => setJunkKind(c.id, box.checked));
    return el('label', { class: 'switch-row junk-kind' }, box,
      el('span', { class: 'junk-kind-name', text: c.name }),
      el('span', { class: 'num quiet', text: formatSize(c.bytes) }));
  }));
  const last = $('st-clean-last');
  last.hidden = !s.last;
  if (s.last) {
    last.textContent = t('上次清理：{when}，腾出了 {size}。', {
      when: formatWhen(new Date(s.last.at_ms).toISOString(), new Date()),
      size: formatSize(s.last.bytes),
    });
  }
}

async function setJunkKind(id, enabled) {
  try {
    await tauri.core.invoke('set_clean_kind', { id, enabled });
    $('st-clean-problem').hidden = true;
  } catch (err) {
    $('st-clean-problem').textContent = String(err);
    $('st-clean-problem').hidden = false;
  }
  await loadJunkSettings();
  checkJunk();
}

function initJunk() {
  $('junk-go').addEventListener('click', openJunkDialog);
  $('junk-cancel').addEventListener('click', () => $('junk-dialog').close());
  $('junk-confirm').addEventListener('click', startJunkClean);
  $('junk-stop').addEventListener('click', () => tauri.core.invoke('cancel_clean').catch(() => {}));
  $('junk-finish').addEventListener('click', () => $('junk-dialog').close());
  // Escape must not hide the dialog while it deletes.
  $('junk-dialog').addEventListener('cancel', (event) => {
    if (junk.phase === 'working') event.preventDefault();
  });
  $('st-clean-check').addEventListener('change', async () => {
    const enabled = $('st-clean-check').checked;
    try {
      await tauri.core.invoke('set_clean_check', { enabled });
    } catch (err) {
      $('st-clean-problem').textContent = String(err);
      $('st-clean-problem').hidden = false;
    }
    await loadJunkSettings();
    if (enabled) checkJunk();
    else {
      junk.summary = null;
      renderJunkCard();
    }
  });
}
