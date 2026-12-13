'use strict';

// Drill-down page: one directory, and what changed directly inside it.
// Uses the helpers and `state` from app.js.

const SIZE_CHART_HEIGHT = 100;

/** Show `path` on the drill-down page (the root when omitted). */
function openInspect(path) {
  state.inspectPath = path || null;
  state.drillExpanded = false;
  if (state.view === 'inspect') loadInspect();
  else showView('inspect');
}

async function loadInspect({ quiet = false } = {}) {
  const seq = ++state.drillSeq;
  const asked = state.inspectPath;
  if (!quiet) $('in-content').classList.add('is-busy');
  if (!quiet) $('in-toolbar').classList.add('is-busy');
  try {
    const drill = await tauri.core.invoke('inspect', { ...comparisonArgs(), path: asked });
    if (seq !== state.drillSeq) return;
    state.drill = drill;
    state.drillError = null;
    if (drill) {
      if (drill.comparison) dropStalePair(drill.comparison.since);
      // The backend shows the root when the directory asked for is in
      // neither compared snapshot.
      if (asked && drill.path !== asked) {
        showBanner('ok', t('{path} 不在这次对比的两张快照里，已回到根目录。', { path: asked }));
      }
      state.inspectPath = drill.path === drill.root ? null : drill.path;
    }
  } catch (err) {
    if (seq !== state.drillSeq) return;
    state.drillError = String(err);
  }
  $('in-content').classList.remove('is-busy');
  $('in-toolbar').classList.remove('is-busy');
  renderInspect();
}

function renderInspect() {
  const drill = state.drill;
  const comparison = drill && drill.comparison;
  let notice = '';
  if (state.drillError) {
    notice = state.drillError;
  } else if (!drill) {
    notice = t('还没有快照。');
  } else if (!comparison) {
    // One snapshot, or none read the same way as the latest: nothing to compare.
    notice = t('{root} 还比不出变化。再拍一张快照之后，这里可以一层一层看是哪个子目录在变。', {
      root: drill.root,
    });
  }
  $('in-notice').hidden = !notice;
  $('in-notice-text').textContent = notice;
  $('in-content').hidden = Boolean(notice);
  // The root switcher stays while there is a root, comparable or not.
  $('in-toolbar').hidden = !drill || Boolean(state.drillError);
  $('in-pair-button').parentElement.hidden = !comparison;
  $('in-open').hidden = !comparison;
  if (drill) renderRootButton('in', drill.root);
  if (notice) return;

  const now = new Date();
  const report = comparison.report;
  renderCrumbs(drill);
  $('in-pair-label').textContent = t('对比 #{a}（{dayA}）→ #{b}（{dayB}）', {
    a: report.before.snapshot_id,
    dayA: formatDay(report.before.created_at, now),
    b: report.after.snapshot_id,
    dayB: formatDay(report.after.created_at, now),
  });

  const covered = describeWindow(report.before.created_at, report.after.created_at, comparison.since, now);
  $('in-caption').textContent =
    t('这个目录 · {covered}', { covered }) +
    (comparison.read_differently ? t(' · 两张快照的扫描方式不同') : '');
  renderDeltaTitle($('in-title'), report.target_delta_bytes);
  renderDrillSummary(drill, report);
  renderSizeChart(comparison, now);
  renderDrillRows(drill, report);
}

/** Root › … › current. Every part but the last leads somewhere. */
function renderCrumbs(drill) {
  const separator = drill.root.includes('\\') ? '\\' : '/';
  const inside = childName(drill.path, drill.root);
  const names = drill.path === drill.root ? [] : inside.split(/[\\/]+/).filter(Boolean);

  const parts = [];
  const sep = () => el('span', { class: 'trail-sep', 'aria-hidden': 'true', text: '›' });
  if (names.length === 0) {
    parts.push(el('span', { class: 'trail-here', 'aria-current': 'page', text: drill.root }));
  } else {
    const root = el('button', { type: 'button', class: 'trail-step', text: drill.root });
    root.addEventListener('click', () => openInspect(null));
    parts.push(root);
  }

  let path = drill.root.replace(/[\\/]+$/, '');
  names.forEach((name, index) => {
    path = `${path}${separator}${name}`;
    parts.push(sep());
    if (index === names.length - 1) {
      parts.push(el('span', { class: 'trail-here', 'aria-current': 'page', text: name }));
    } else {
      const target = path;
      const link = el('button', { type: 'button', class: 'trail-step', text: name });
      link.addEventListener('click', () => openInspect(target));
      parts.push(link);
    }
  });
  $('in-crumbs').replaceChildren(...parts);
}

function renderDrillSummary(drill, report) {
  const delta = report.target_delta_bytes;
  const before = formatSize(report.target_before_bytes);
  const after = formatSize(report.target_after_bytes);
  const parts = [];
  if (delta > 0) {
    parts.push(before === after ? t('现在 {size}', { size: after }) : t('从 {before} 增长到 {after}', { before, after }));
  } else if (delta < 0) {
    parts.push(before === after ? t('现在 {size}', { size: after }) : t('从 {before} 减少到 {after}', { before, after }));
  } else {
    parts.push(t('还是 {after}', { after }));
  }

  // The child that moved the same way as the directory, by the most.
  const top = report.contributors.find((entry) => Math.sign(entry.delta_bytes) === Math.sign(delta));
  if (top && delta !== 0) {
    const size = { size: formatSize(Math.abs(top.delta_bytes)) };
    parts.push(
      t('，其中 '),
      dirName(top.path, drill.path, { removed: top.state === 'removed', className: 'summary-name' }),
      delta > 0 ? t(' 一个子目录就多了 {size}', size) : t(' 一个子目录就少了 {size}', size),
    );
  } else if (delta === 0 && report.contributors.length) {
    parts.push(t('，里面有增有减，正好抵消'));
  }
  parts.push(t('。'));
  $('in-summary').replaceChildren(...parts);
}

/** One bar per snapshot: how big the directory was then. */
function renderSizeChart(comparison, now) {
  const points = comparison.sizes;
  const sizes = points.map((p) => p.size_bytes);
  const max = Math.max(0, ...sizes);
  const min = Math.min(...sizes);
  const unit = unitIndex(max);
  const divisor = 1024 ** unit;

  // When the sizes are close together, start the bars above zero so the
  // differences show, and say so under the chart.
  let base = 0;
  if (max > min && min > 0 && (max - min) / max < 0.5) {
    const step = divisor / 10;
    base = Math.max(0, Math.floor((min - (max - min) * 2) / step) * step);
  }
  const span = max - base;

  let caption = t('每次快照时这个目录的大小（{unit}）', { unit: UNITS[unit] });
  if (comparison.total_points > points.length) {
    caption += t(' · 只画最近 {shown} 次，这段时间共 {total} 次', { shown: points.length, total: comparison.total_points });
  }
  $('in-chart-caption').textContent = caption;

  const delta = comparison.report.target_delta_bytes;
  const tone = delta > 0 ? 'grow' : delta < 0 ? 'shrink' : '';
  // Enough decimals that the smallest and the largest size read differently.
  let digits = unit === 0 ? 0 : 1;
  const text = (bytes, places) => (bytes / divisor).toFixed(places);
  while (unit > 0 && digits < 3 && max > min && text(max, digits) === text(min, digits)) digits += 1;
  const label = (bytes) => text(bytes, digits);

  const chart = $('in-chart');
  chart.replaceChildren(
    ...points.map((point, index) => {
      const latest = index === points.length - 1;
      const bar = el('div', { class: `size-bar ${latest ? tone : ''}` });
      const share = span > 0 ? (point.size_bytes - base) / span : point.size_bytes > 0 ? 0.64 : 0;
      bar.style.height = `${Math.max(point.size_bytes > 0 ? 3 : 0, Math.round(SIZE_CHART_HEIGHT * share))}px`;
      return el(
        'div',
        {
          class: 'size-col',
          title: `${t('快照 #{id} · {when}', { id: point.snapshot_id, when: formatWhen(point.created_at, now) })}\n${formatSize(point.size_bytes)}`,
        },
        el('div', { class: `size-value ${latest ? `is-latest ${tone}` : ''}`, text: label(point.size_bytes) }),
        bar,
      );
    }),
  );
  chart.setAttribute(
    'aria-label',
    t('{n} 次快照的大小：', { n: points.length }) +
      points.map((p) => `${formatWhen(p.created_at, now)} ${formatSize(p.size_bytes)}`).join(t('，')),
  );

  const first = points[0];
  const last = points[points.length - 1];
  $('in-chart-foot').replaceChildren(
    el('span', { text: first ? formatDay(first.created_at, now) : '' }),
    el('span', { text: base > 0 ? t('柱高从 {size} 起算', { size: formatSize(base) }) : '' }),
    el('span', { text: last && points.length > 1 ? formatDay(last.created_at, now) : '' }),
  );
}

function renderDrillRows(drill, report) {
  const entries = report.contributors;
  const rows = $('in-rows');
  const more = $('in-more');
  const biggest = entries.length ? Math.abs(entries[0].delta_bytes) : 0;
  const shown = state.drillExpanded ? entries : entries.slice(0, TABLE_PREVIEW_ROWS);

  const dash = () => el('td', { class: 'absent', text: '—' });
  const built = shown.map((entry) => {
    const tone = entry.delta_bytes > 0 ? 'grow' : 'shrink';
    const fill = el('div', { class: `fill ${tone}` });
    fill.style.width = `${Math.max(2, Math.round((Math.abs(entry.delta_bytes) / biggest) * 100))}%`;

    let status = el('td', { class: 'state', text: t('有变化') });
    if (entry.state === 'added') {
      status = el('td', { class: 'state' }, el('span', { class: 'pill pill-added', text: t('新增') }));
    } else if (entry.state === 'removed') {
      status = el('td', { class: 'state' }, el('span', { class: 'pill pill-removed', text: t('已删除') }));
    }

    const name = dirName(entry.path, drill.path, { removed: entry.state === 'removed' });
    return el(
      'tr',
      null,
      el(
        'th',
        { scope: 'row' },
        el('div', { class: 'dir' }, el('div', { class: 'dir-line' }, name), el('div', { class: 'track' }, fill)),
      ),
      status,
      entry.state === 'added' ? dash() : el('td', { text: formatSize(entry.before_size_bytes) }),
      entry.state === 'removed' ? dash() : el('td', { text: formatSize(entry.after_size_bytes) }),
      el('td', { class: `delta ${tone}`, text: formatDelta(entry.delta_bytes) }),
    );
  });

  // Files directly in the directory are not recorded one by one; their
  // change is what the subdirectories do not account for.
  const loose = report.other_bytes;
  const looseTone = loose > 0 ? 'delta grow' : loose < 0 ? 'delta shrink' : '';
  built.push(
    el(
      'tr',
      null,
      el('th', { scope: 'row', class: 'plain', text: t('直接放在这个目录里的文件') }),
      dash(),
      dash(),
      dash(),
      el('td', { class: looseTone, text: formatDelta(loose) }),
    ),
  );
  rows.replaceChildren(...built);

  more.hidden = entries.length <= TABLE_PREVIEW_ROWS;
  more.textContent = state.drillExpanded
    ? t('只看前几个')
    : t('显示全部 {n} 个子目录', { n: entries.length });

  const total = report.target_delta_bytes;
  const totalTone = total > 0 ? 'grow' : total < 0 ? 'shrink' : '';
  const label =
    drill.path === drill.root
      ? t('整个根目录')
      : t('整个 {name} 目录', { name: drill.path.split(/[\\/]+/).filter(Boolean).pop() });
  $('in-total').replaceChildren(
    el(
      'tr',
      null,
      el('th', { scope: 'row', text: label }),
      el('td'),
      el('td', { text: formatSize(report.target_before_bytes) }),
      el('td', { text: formatSize(report.target_after_bytes) }),
      el('td', { class: `delta ${totalTone}`, text: formatDelta(total) }),
    ),
  );
}

/** The menu under "对比 #a → #b": pick a time window, or go pick two snapshots. */
function openPairMenu() {
  const chosen = state.pair ? 'custom' : state.since;
  const items = RANGES.map((range) => {
    const item = el(
      'button',
      { type: 'button', class: 'menu-item', role: 'menuitemradio', 'aria-checked': String(range.id === chosen) },
      el('span', { text: t('过去 {words}', { words: t(range.words) }) }),
    );
    item.addEventListener('click', () => {
      closeMenus();
      chooseRange(range.id);
    });
    return item;
  });
  const custom = el(
    'button',
    { type: 'button', class: 'menu-item', role: 'menuitemradio', 'aria-checked': String(chosen === 'custom') },
    el('span', { text: t('自选两个快照…') }),
    el('span', { class: 'menu-item-sub', text: t('到快照页勾选两个') }),
  );
  custom.addEventListener('click', () => showView('snapshots'));
  openMenu($('in-pair-button'), $('in-pair-menu'), [...items, el('div', { class: 'menu-sep' }), custom]);
}

function initInspect() {
  initRootButton('in', () => state.drill && state.drill.root, () => loadInspect());
  $('in-pair-button').addEventListener('click', () => {
    if ($('in-pair-menu').hidden) openPairMenu();
    else closeMenus();
  });
  $('in-open').addEventListener('click', async () => {
    if (!state.drill) return;
    try {
      await tauri.core.invoke('open_folder', { path: state.drill.path });
    } catch (err) {
      showBanner('error', String(err));
    }
  });
  $('in-more').addEventListener('click', () => {
    state.drillExpanded = !state.drillExpanded;
    const drill = state.drill;
    if (drill && drill.comparison) renderDrillRows(drill, drill.comparison.report);
  });
}
