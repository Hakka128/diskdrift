'use strict';

// Space usage page: what takes the room in a tracked directory, or in any
// directory below it (a click on a tile goes in, the trail comes back), as a
// treemap whose tiles are tinted by how each part changed, and the largest
// files. A right-click on a tile or a file opens a menu that can show it in
// File Explorer, copy its path, or move it to the Recycle Bin after a
// confirmation. Uses the helpers and `state` from app.js.

const SPACE_COLORS = [
  { days: 7, words: '按 7 天变化着色' },
  { days: 30, words: '按 30 天变化着色' },
  { days: 0, words: '不着色' },
];
const STORE_SPACE_COLOR = 'diskdrift.spaceColor';
const FILES_PREVIEW = 8;
const FILES_MAX = 50;
const MAX_TILES = 14;
const MIN_TILE_SHARE = 0.012;

const sp = {
  page: null, // last `space` document
  error: null,
  seq: 0,
  color: SPACE_COLORS.some((c) => String(c.days) === recall(STORE_SPACE_COLOR))
    ? Number(recall(STORE_SPACE_COLOR))
    : 7,
  allFiles: false,
  width: 0, // treemap width it was last laid out for
  dir: null, // the directory shown; null: the root
  // Paths moved away from this page: 'moved' (in the Recycle Bin) or 'gone'
  // (not seen to arrive there). They describe the snapshot shown when they
  // happened; a newer snapshot shows the disk as it is, so they go.
  recycled: new Map(),
  recycledFor: null, // `${root}#${snapshot_id}` the marks belong to
};

async function loadSpace({ quiet = false } = {}) {
  const seq = ++sp.seq;
  if (!quiet) $('sp-content').classList.add('is-busy');
  try {
    const page = await tauri.core.invoke('space', {
      root: state.root,
      dir: sp.dir,
      windowDays: sp.color,
      fileLimit: FILES_MAX,
    });
    if (seq !== sp.seq) return;
    sp.page = page;
    // The backend falls back to the root for a directory that is gone.
    if (page) sp.dir = page.dir;
    const shown = page ? `${page.root}#${page.snapshot_id}` : null;
    if (shown !== sp.recycledFor) {
      sp.recycled.clear();
      sp.recycledFor = shown;
    }
    sp.error = null;
  } catch (err) {
    if (seq !== sp.seq) return;
    sp.error = String(err);
  }
  $('sp-content').classList.remove('is-busy');
  renderSpace();
}

function chooseSpaceColor(days) {
  sp.color = days;
  remember(STORE_SPACE_COLOR, String(days));
  renderSpaceColor();
  loadSpace();
}

function renderSpaceColor() {
  for (const button of $('sp-color').querySelectorAll('button')) {
    button.setAttribute('aria-pressed', String(Number(button.dataset.days) === sp.color));
  }
}

function renderSpace() {
  const { page, error } = sp;
  $('sp-notice').hidden = Boolean(page) && !error;
  $('sp-content').hidden = Boolean(error) || !page;
  if (error) {
    $('sp-notice-text').textContent = error;
    return;
  }
  if (!page) {
    $('sp-notice-text').textContent = t('还没有快照。');
    return;
  }
  const now = new Date();
  renderRootButton('sp', page.root);
  $('sp-snapshot-now').disabled = Boolean(state.scan);
  renderSpaceColor();
  renderTrail(page);
  renderSpaceHead(page, now);
  renderTreemap();
  renderFiles(page, now);
}

/** Root › … › the directory shown; every step but the last goes back up. */
function renderTrail(page) {
  $('sp-up').hidden = page.trail.length < 2;
  const parts = [];
  page.trail.forEach((step, i) => {
    if (i > 0) parts.push(el('span', { class: 'trail-sep', 'aria-hidden': 'true', text: '›' }));
    if (i === page.trail.length - 1) {
      parts.push(el('span', { class: 'trail-here', 'aria-current': 'page', text: step.name }));
    } else {
      const button = el('button', { type: 'button', class: 'trail-step', text: step.name });
      button.addEventListener('click', () => goSpaceDir(step.path));
      parts.push(button);
    }
  });
  $('sp-trail').replaceChildren(...parts);
}

/** One level up from the directory shown; nothing at the root. */
function goSpaceUp() {
  const trail = sp.page ? sp.page.trail : [];
  if (trail.length > 1) goSpaceDir(trail[trail.length - 2].path);
}

/** Show another directory of the same root. */
function goSpaceDir(path) {
  closeMenus();
  sp.dir = path;
  sp.allFiles = false;
  loadSpace();
}

function renderSpaceHead(page, now) {
  let caption = t('快照 #{id} · {when}', { id: page.snapshot_id, when: formatWhen(page.created_at, now) });
  if (page.compared_with) caption += t(' · 和 {day} 相比', { day: formatDay(page.compared_with.created_at, now) });
  $('sp-caption').textContent = caption;

  const top = page.children[0];
  const title = $('sp-title');
  if (!top || page.total_bytes === 0) {
    title.replaceChildren(t('一共 '), el('span', { class: 'grow', text: formatSize(page.total_bytes) }));
    $('sp-summary').replaceChildren(el('span', { class: 'mono', text: page.dir }), t(' 里没有子目录。'));
    return;
  }
  const name = childName(top.path, page.dir);
  const share = Math.round((top.size_bytes / page.total_bytes) * 100);
  title.replaceChildren(t('{name} 占了 ', { name }), el('span', { class: 'grow', text: `${share}%` }));

  const parts = [
    el('span', { class: 'mono', text: childName(page.dir, page.trail.length > 1 ? page.root : '') }),
    t(' 一共 {size}，其中 ', { size: formatSize(page.total_bytes) }),
    dirName(top.path, page.dir, { className: 'summary-name' }),
    ` ${formatSize(top.size_bytes)}`,
  ];
  if (top.change_bytes) {
    const change = { days: page.window_days, size: formatSize(Math.abs(top.change_bytes)) };
    parts.push(
      top.change_bytes > 0 ? t('，过去 {days} 天多了 {size}', change) : t('，过去 {days} 天少了 {size}', change),
    );
  }
  parts.push(t('。'));
  $('sp-summary').replaceChildren(...parts);
}

/** The tiles: the children, the loose files, and the smallest grouped as one. */
function treemapItems(page) {
  const items = page.children.map((child) => ({
    kind: 'dir',
    name: childName(child.path, page.dir),
    path: child.path,
    size: child.size_bytes,
    change: child.change_bytes,
  }));
  if (page.loose_files_bytes > 0) {
    items.push({ kind: 'loose', name: t('直接放在这里的文件'), size: page.loose_files_bytes, change: null });
  }
  items.sort((a, b) => b.size - a.size);
  const total = items.reduce((sum, item) => sum + item.size, 0);
  const keep = [];
  const rest = [];
  for (const item of items) {
    if (item.size > 0 && keep.length < MAX_TILES && item.size / total >= MIN_TILE_SHARE) keep.push(item);
    else if (item.size > 0) rest.push(item);
  }
  if (rest.length === 1) {
    keep.push(rest[0]);
  } else if (rest.length > 1) {
    const allDirs = rest.every((item) => item.kind === 'dir');
    keep.push({
      kind: 'rest',
      name: allDirs ? t('其他 {n} 个目录', { n: rest.length }) : t('其他 {n} 项', { n: rest.length }),
      size: rest.reduce((sum, item) => sum + item.size, 0),
      change: page.compared_with ? rest.reduce((sum, item) => sum + (item.change || 0), 0) : null,
    });
  }
  return keep;
}

/**
 * Squarified treemap (Bruls, Huizing, van Wijk): lay `items` (biggest first)
 * into a `width` × `height` box, as rows along its shorter side chosen to
 * keep tiles close to square. Returns `{ item, x, y, w, h }` in pixels.
 */
function squarify(items, width, height) {
  const total = items.reduce((sum, item) => sum + item.size, 0);
  if (total <= 0 || width <= 0 || height <= 0) return [];
  const scale = (width * height) / total;
  const queue = items.map((item) => ({ item, area: item.size * scale }));
  const placed = [];
  let box = { x: 0, y: 0, w: width, h: height };

  const worst = (row, side) => {
    const sum = row.reduce((s, r) => s + r.area, 0);
    const max = Math.max(...row.map((r) => r.area));
    const min = Math.min(...row.map((r) => r.area));
    return Math.max((side * side * max) / (sum * sum), (sum * sum) / (side * side * min));
  };
  const lay = (row) => {
    const sum = row.reduce((s, r) => s + r.area, 0);
    if (box.w >= box.h) {
      const w = sum / box.h;
      let y = box.y;
      for (const r of row) {
        const h = r.area / w;
        placed.push({ item: r.item, x: box.x, y, w, h });
        y += h;
      }
      box = { x: box.x + w, y: box.y, w: box.w - w, h: box.h };
    } else {
      const h = sum / box.w;
      let x = box.x;
      for (const r of row) {
        const w = r.area / h;
        placed.push({ item: r.item, x, y: box.y, w, h });
        x += w;
      }
      box = { x: box.x, y: box.y + h, w: box.w, h: box.h - h };
    }
  };

  let row = [];
  while (queue.length) {
    const side = Math.min(box.w, box.h);
    const next = queue[0];
    if (!row.length || worst([...row, next], side) <= worst(row, side)) {
      row.push(next);
      queue.shift();
    } else {
      lay(row);
      row = [];
    }
  }
  if (row.length) lay(row);
  return placed;
}

function tileTone(item, maxAbs) {
  if (item.kind === 'loose' || item.change == null || item.change === 0 || maxAbs === 0) return 'tile-flat';
  const t = Math.abs(item.change) / maxAbs;
  if (item.change > 0) return t > 0.5 ? 'tile-grow-3' : t > 0.15 ? 'tile-grow-2' : 'tile-grow-1';
  return t > 0.3 ? 'tile-shrink-2' : 'tile-shrink-1';
}

function renderTreemap() {
  const page = sp.page;
  const map = $('sp-map');
  if (!page) return;
  const width = map.clientWidth;
  const height = map.clientHeight;
  sp.width = width;
  const items = treemapItems(page);
  const maxAbs = Math.max(0, ...items.map((item) => Math.abs(item.change || 0)));
  const changeWords = (change) =>
    change == null || change === 0 ? '' : `${formatDelta(change)}`;

  map.setAttribute(
    'aria-label',
    t('{dir} 的空间分布：块的面积是大小', { dir: page.dir }) +
      (page.compared_with ? t('，颜色是过去 {days} 天的变化', { days: page.window_days }) : ''),
  );
  map.replaceChildren(
    ...squarify(items, width, height).map(({ item, x, y, w, h }) => {
      const label =
        t('{name}，{size}', { name: item.name, size: formatSize(item.size) }) +
        (item.change ? t('，{days} 天 {change}', { days: page.window_days, change: changeWords(item.change) }) : '');
      const recycled = item.kind === 'dir' && sp.recycled.has(item.path);
      const tile = el(item.kind === 'loose' ? 'div' : 'button', {
        class: `tile ${tileTone(item, maxAbs)}${recycled ? ' is-recycled' : ''}`,
        title: label,
        type: item.kind === 'loose' ? null : 'button',
        'aria-label': item.kind === 'loose' ? null : label,
        role: item.kind === 'loose' ? 'img' : null,
      });
      if (item.kind === 'loose') tile.setAttribute('aria-label', label);
      tile.style.left = `${(x / width) * 100}%`;
      tile.style.top = `${(y / height) * 100}%`;
      tile.style.width = `${(w / width) * 100}%`;
      tile.style.height = `${(h / height) * 100}%`;

      const parts = [];
      if (w >= 170 && h >= 110) {
        parts.push(
          el('span', { class: 'tile-name tile-big', text: item.name }),
          el('span', { class: 'tile-size tile-line', text: formatSize(item.size) }),
          item.change
            ? el('span', {
                class: 'tile-change tile-line',
                text: t('{days} 天 {change}', { days: page.window_days, change: changeWords(item.change) }),
              })
            : null,
        );
      } else if (w >= 80 && h >= 52) {
        parts.push(
          el('span', { class: 'tile-name', text: item.name }),
          el('span', { class: 'tile-line num', text: formatSize(item.size) }),
          item.change && h >= 72 ? el('span', { class: 'tile-change tile-line', text: changeWords(item.change) }) : null,
        );
      } else if (w >= 48 && h >= 26) {
        tile.classList.add('tile-small');
        parts.push(el('span', { class: 'tile-name', text: item.name }));
      }
      // Without text it needs no padding, which would make it wider than its
      // share and push it over the edge; nor room for a gap when it is thin.
      if (parts.length === 0) tile.classList.add('tile-bare');
      if (w < 6 || h < 6) tile.classList.add('tile-thin');
      // A tile without a change gets no line for it.
      tile.append(...parts.filter(Boolean));

      if (item.kind === 'dir') {
        tile.addEventListener('click', () => {
          if (!sp.recycled.has(item.path)) goSpaceDir(item.path);
        });
        tile.addEventListener('contextmenu', (event) => openTileMenu(event, item));
      }
      if (item.kind === 'rest') tile.addEventListener('click', () => openInspect(page.dir));
      return tile;
    }),
  );
}

function renderFiles(page, now) {
  const rows = $('sp-files');
  const more = $('sp-more');
  const files = page.largest_files;
  const shown = sp.allFiles ? files : files.slice(0, FILES_PREVIEW);

  if (!files.length) {
    rows.replaceChildren(
      el(
        'tr',
        {},
        el('td', {
          class: 'none',
          colspan: '5',
          text: !page.files_recorded
            ? t('这张快照拍于更新之前，没有记录文件；下次快照之后就有了。')
            : page.file_count === 0
              ? t('这里没有文件。')
              : t('这里有 {count} 个文件，都没有大到被这次快照记下来。', {
                  count: formatCount(page.file_count),
                  n: page.file_count,
                }),
        }),
      ),
    );
    more.hidden = true;
    return;
  }

  rows.replaceChildren(
    ...shown.map((file) => {
      const path = filePath(file);
      const where = file.dir === page.dir ? t('（就在这个目录里）') : childName(file.dir, page.dir);
      if (sp.recycled.has(path)) {
        return el(
          'tr',
          { class: 'is-recycled' },
          el(
            'th',
            { scope: 'row', class: 'cell-file' },
            el('span', { class: 'recycled-name', text: file.name }),
            el('span', { class: 'pill', text: recycledWords(path) }),
          ),
          el('td', { class: 'cell-where', text: where }),
          el('td', { text: formatSize(file.size_bytes) }),
          el('td', { text: file.modified_at ? formatDay(file.modified_at, now) : '—' }),
          el('td', {}),
        );
      }
      const show = iconButton(t('在资源管理器中显示 {name}', { name: file.name }), t('在资源管理器中显示'), [
        ['path', { d: 'M3 6h6l2 2h10v11H3z' }],
      ]);
      show.addEventListener('click', () => showInExplorer(path));
      const more = iconButton(t('{name} 的更多操作', { name: file.name }), t('更多操作'), [
        ['circle', { cx: 5, cy: 12, r: 1.6, fill: 'currentColor', stroke: 'none' }],
        ['circle', { cx: 12, cy: 12, r: 1.6, fill: 'currentColor', stroke: 'none' }],
        ['circle', { cx: 19, cy: 12, r: 1.6, fill: 'currentColor', stroke: 'none' }],
      ]);
      more.setAttribute('aria-haspopup', 'menu');
      more.addEventListener('click', (event) => {
        event.stopPropagation();
        const box = more.getBoundingClientRect();
        openFileMenu(box.left, box.bottom + 4, file);
      });
      const row = el(
        'tr',
        {},
        el('th', { scope: 'row', class: 'cell-file', text: file.name }),
        el('td', { class: 'cell-where', text: where }),
        el('td', { class: 'cell-strong', text: formatSize(file.size_bytes) }),
        el('td', { text: file.modified_at ? formatDay(file.modified_at, now) : '—' }),
        el('td', {}, el('span', { class: 'cell-actions' }, show, more)),
      );
      row.addEventListener('contextmenu', (event) => {
        event.preventDefault();
        openFileMenu(event.clientX, event.clientY, file);
      });
      return row;
    }),
  );
  more.hidden = files.length <= FILES_PREVIEW;
  more.textContent = sp.allFiles
    ? t('只看前 {n} 个', { n: FILES_PREVIEW })
    : t('显示前 {n} 个', { n: files.length });
}

/** What became of an item moved away from this page. */
function recycledWords(path) {
  return sp.recycled.get(path) === 'gone' ? t('已不在原处') : t('已移到回收站');
}

/** A file's full path from its directory and name. */
function filePath(file) {
  return /[\\/]$/.test(file.dir) ? file.dir + file.name : `${file.dir}\\${file.name}`;
}

function iconButton(label, title, shapes) {
  const button = el('button', { type: 'button', class: 'icon-button', 'aria-label': label, title });
  const icon = svg('svg', {
    width: 16,
    height: 16,
    viewBox: '0 0 24 24',
    fill: 'none',
    stroke: 'currentColor',
    'stroke-width': 2,
    'stroke-linejoin': 'round',
    'aria-hidden': 'true',
  });
  for (const [tag, attrs] of shapes) icon.append(svg(tag, attrs));
  button.append(icon);
  return button;
}

/**
 * A menu at a point of the window. `items` are { label, action, sub?,
 * danger?, disabled? } or '-' for a separator.
 */
function openContextMenu(x, y, head, items) {
  closeMenus();
  const menu = $('ctx-menu');
  const nodes = head ? [el('div', { class: 'ctx-head mono', text: head })] : [];
  for (const item of items) {
    if (item === '-') {
      nodes.push(el('div', { class: 'ctx-sep', role: 'separator' }));
      continue;
    }
    const button = el(
      'button',
      { type: 'button', role: 'menuitem', class: `menu-item${item.danger ? ' is-danger' : ''}` },
      el('span', { text: item.label }),
      item.sub ? el('span', { class: 'menu-item-sub', text: item.sub }) : null,
    );
    button.disabled = Boolean(item.disabled);
    button.addEventListener('click', () => {
      closeMenus();
      item.action();
    });
    nodes.push(button);
  }
  menu.replaceChildren(...nodes);
  menu.hidden = false;
  const box = menu.getBoundingClientRect();
  menu.style.left = `${Math.max(8, Math.min(x, window.innerWidth - box.width - 8))}px`;
  menu.style.top = `${Math.max(8, Math.min(y, window.innerHeight - box.height - 8))}px`;
  const first = menu.querySelector('button:not(:disabled)');
  if (first) first.focus();
}

/** Why an item may not go to the Recycle Bin (null: it may). */
async function recycleRefusal(path) {
  try {
    return (await tauri.core.invoke('recycle_preview', { path })).refusal;
  } catch (err) {
    return String(err);
  }
}

async function openTileMenu(event, item) {
  event.preventDefault();
  const page = sp.page;
  const { clientX, clientY } = event;
  const recycled = sp.recycled.has(item.path);
  const refusal = recycled ? null : await recycleRefusal(item.path);
  openContextMenu(clientX, clientY, `${childName(item.path, page.root)} · ${formatSize(item.size)}`, [
    { label: t('进入这一层'), disabled: recycled, action: () => goSpaceDir(item.path) },
    { label: t('在目录下钻中查看'), action: () => openInspect(item.path) },
    { label: t('在资源管理器中打开'), disabled: recycled, action: () => openFolder(item.path) },
    { label: t('复制路径'), action: () => copyPath(item.path) },
    '-',
    {
      label: t('移到回收站…'),
      danger: true,
      disabled: recycled || Boolean(refusal),
      sub: recycled ? recycledWords(item.path) : refusal,
      action: () => askRecycle({ path: item.path, size: item.size }),
    },
  ]);
}

async function openFileMenu(x, y, file) {
  const path = filePath(file);
  const refusal = await recycleRefusal(path);
  openContextMenu(x, y, `${file.name} · ${formatSize(file.size_bytes)}`, [
    { label: t('在资源管理器中显示'), action: () => showInExplorer(path) },
    { label: t('复制路径'), action: () => copyPath(path) },
    '-',
    {
      label: t('移到回收站…'),
      danger: true,
      disabled: Boolean(refusal),
      sub: refusal,
      action: () => askRecycle({ path, size: file.size_bytes }),
    },
  ]);
}

async function openFolder(path) {
  try {
    await tauri.core.invoke('open_folder', { path });
  } catch (err) {
    showBanner('error', String(err));
  }
}

async function showInExplorer(path) {
  try {
    await tauri.core.invoke('show_in_explorer', { path });
  } catch (err) {
    showBanner('error', String(err));
  }
}

async function copyPath(path) {
  try {
    await navigator.clipboard.writeText(path);
  } catch {
    const scratch = el('textarea', { class: 'visually-hidden' });
    scratch.value = path;
    document.body.append(scratch);
    scratch.select();
    document.execCommand('copy');
    scratch.remove();
  }
  showBanner('ok', t('已复制：{path}', { path }));
}

/**
 * Ask before moving `target.path` to the Recycle Bin, with what the disk
 * says about it now (a directory's size is the snapshot's), then move it.
 */
async function askRecycle(target) {
  let preview;
  try {
    preview = await tauri.core.invoke('recycle_preview', { path: target.path });
  } catch (err) {
    showBanner('error', String(err));
    return;
  }
  if (preview.refusal) {
    showBanner('error', preview.refusal);
    return;
  }
  const size = preview.is_dir ? target.size : preview.size_bytes;
  $('recycle-title').textContent = t('把 {name} 移到回收站？', { name: preview.name });
  $('recycle-size').textContent = formatSize(size || 0) + (preview.is_dir ? t('（上次快照时）') : '');
  $('recycle-where').textContent = preview.dir;
  $('recycle-when').textContent = preview.modified_at ? formatWhen(preview.modified_at, new Date()) : '—';
  $('recycle-warning').hidden = !preview.warning;
  $('recycle-warning-text').textContent = preview.warning || '';
  $('recycle-note').textContent = t('移到回收站后还能还原。要真正腾出这 {size}，还要清空回收站。', {
    size: formatSize(size || 0),
  });
  $('recycle-error').hidden = true;

  const dialog = $('recycle-dialog');
  const confirm = $('recycle-confirm');
  const cancel = $('recycle-cancel');
  confirm.disabled = false;
  cancel.disabled = false;
  cancel.onclick = () => dialog.close();
  confirm.onclick = async () => {
    confirm.disabled = true;
    cancel.disabled = true;
    try {
      // What was confirmed goes back, so another item in its place is not moved.
      const outcome = await tauri.core.invoke('move_to_recycle_bin', {
        path: preview.path,
        isDir: preview.is_dir,
        identity: preview.identity,
        sizeBytes: preview.size_bytes,
        modifiedMs: preview.modified_ms,
        bytes: size == null ? null : size,
      });
      dialog.close();
      if (outcome === 'moved') {
        sp.recycled.set(preview.path, 'moved');
        showBanner('ok', t('已移到回收站：{name}', { name: preview.name }));
      } else if (outcome === 'unclear') {
        sp.recycled.set(preview.path, 'gone');
        showBanner('error', t('{name} 已经不在原处了，但没能确认它进了回收站。请到回收站里看一下。', { name: preview.name }));
      } else {
        showBanner('ok', t('没有删除 {name}。', { name: preview.name }));
      }
      if (sp.page) renderSpace();
    } catch (err) {
      $('recycle-error').hidden = false;
      $('recycle-error').textContent = String(err);
      confirm.disabled = false;
      cancel.disabled = false;
    }
  };
  dialog.showModal();
  cancel.focus();
}

/** 按 7 天 / 30 天变化着色 / 不着色, above the treemap. */
function buildSpaceColors() {
  $('sp-color').replaceChildren(
    ...SPACE_COLORS.map((color) => {
      const button = el('button', { type: 'button', 'data-days': String(color.days), text: t(color.words) });
      button.addEventListener('click', () => chooseSpaceColor(color.days));
      return button;
    }),
  );
  renderSpaceColor();
}

function initSpace() {
  buildSpaceColors();
  initRootButton('sp', () => sp.page && sp.page.root, () => {
    sp.dir = null;
    loadSpace();
  });
  $('sp-snapshot-now').addEventListener('click', () => {
    if (sp.page) startSnapshot(sp.page.root);
  });
  $('sp-up').addEventListener('click', goSpaceUp);
  // Alt+↑ goes up, as in File Explorer; so does Backspace outside a text box.
  document.addEventListener('keydown', (event) => {
    if (state.view !== 'space' || state.welcome !== null || document.querySelector('dialog[open]')) return;
    const typing = event.target.closest && event.target.closest('input, textarea, select, [contenteditable]');
    const up = (event.altKey && event.key === 'ArrowUp') || (event.key === 'Backspace' && !typing && !event.altKey);
    if (!up || !sp.page || sp.page.trail.length < 2) return;
    event.preventDefault();
    goSpaceUp();
  });
  $('sp-inspect').addEventListener('click', () => {
    if (sp.page) openInspect(sp.page.dir);
  });
  // The right-click menu goes away with Esc, or when the page scrolls.
  document.addEventListener('keydown', (event) => {
    if (event.key === 'Escape' && !$('ctx-menu').hidden) closeMenus();
  });
  document.querySelector('.main').addEventListener('scroll', () => {
    if (!$('ctx-menu').hidden) closeMenus();
  });
  $('sp-more').addEventListener('click', () => {
    sp.allFiles = !sp.allFiles;
    if (sp.page) renderFiles(sp.page, new Date());
  });
  // Lay the tiles out again when the window changes width.
  const spaceResize = new ResizeObserver(() => {
    if (sp.page && !$('view-space').hidden && $('sp-map').clientWidth !== sp.width) renderTreemap();
  });
  spaceResize.observe($('sp-map'));
}
