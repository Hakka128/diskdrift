'use strict';

// Space usage page: what takes the room in a tracked directory now, as a
// treemap whose tiles are tinted by how each part changed, and the largest
// files. Uses the helpers and `state` from app.js.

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
};

async function loadSpace({ quiet = false } = {}) {
  const seq = ++sp.seq;
  if (!quiet) $('sp-content').classList.add('is-busy');
  try {
    const page = await tauri.core.invoke('space', {
      root: state.root,
      windowDays: sp.color,
      fileLimit: FILES_MAX,
    });
    if (seq !== sp.seq) return;
    sp.page = page;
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
    $('sp-notice-text').textContent = '还没有快照。';
    return;
  }
  const now = new Date();
  $('sp-root').textContent = page.root;
  $('sp-root-button').setAttribute('aria-label', `切换追踪的目录，当前 ${page.root}`);
  $('sp-snapshot-now').disabled = Boolean(state.scan);
  renderSpaceColor();
  renderSpaceHead(page, now);
  renderTreemap();
  renderFiles(page, now);
}

function renderSpaceHead(page, now) {
  let caption = `快照 #${page.snapshot_id} · ${formatWhen(page.created_at, now)}`;
  if (page.compared_with) caption += ` · 和 ${formatDay(page.compared_with.created_at, now)} 相比`;
  $('sp-caption').textContent = caption;

  const top = page.children[0];
  const title = $('sp-title');
  if (!top || page.total_bytes === 0) {
    title.replaceChildren('一共 ', el('span', { class: 'grow', text: formatSize(page.total_bytes) }));
    $('sp-summary').replaceChildren(el('span', { class: 'mono', text: page.root }), ' 里没有子目录。');
    return;
  }
  const name = childName(top.path, page.root);
  const share = Math.round((top.size_bytes / page.total_bytes) * 100);
  title.replaceChildren(`${name} 占了 `, el('span', { class: 'grow', text: `${share}%` }));

  const parts = [
    el('span', { class: 'mono', text: page.root }),
    ` 一共 ${formatSize(page.total_bytes)}，其中 `,
    dirName(top.path, page.root, { className: 'summary-name' }),
    ` ${formatSize(top.size_bytes)}`,
  ];
  if (top.change_bytes) {
    parts.push(
      `，过去 ${page.window_days} 天${top.change_bytes > 0 ? '多了' : '少了'} ${formatSize(Math.abs(top.change_bytes))}`,
    );
  }
  parts.push('。');
  $('sp-summary').replaceChildren(...parts);
}

/** The tiles: the children, the loose files, and the smallest grouped as one. */
function treemapItems(page) {
  const items = page.children.map((child) => ({
    kind: 'dir',
    name: childName(child.path, page.root),
    path: child.path,
    size: child.size_bytes,
    change: child.change_bytes,
  }));
  if (page.loose_files_bytes > 0) {
    items.push({ kind: 'loose', name: '直接放在这里的文件', size: page.loose_files_bytes, change: null });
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
      name: allDirs ? `其他 ${rest.length} 个目录` : `其他 ${rest.length} 项`,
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
    `${page.root} 的空间分布：块的面积是大小` + (page.compared_with ? `，颜色是过去 ${page.window_days} 天的变化` : ''),
  );
  map.replaceChildren(
    ...squarify(items, width, height).map(({ item, x, y, w, h }) => {
      const label =
        `${item.name}，${formatSize(item.size)}` +
        (item.change ? `，${page.window_days} 天 ${changeWords(item.change)}` : '');
      const tile = el(item.kind === 'loose' ? 'div' : 'button', {
        class: `tile ${tileTone(item, maxAbs)}`,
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
          item.change ? el('span', { class: 'tile-change tile-line', text: `${page.window_days} 天 ${changeWords(item.change)}` }) : null,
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
      // A tile without a change gets no line for it.
      tile.append(...parts.filter(Boolean));

      if (item.kind === 'dir') tile.addEventListener('click', () => openInspect(item.path));
      if (item.kind === 'rest') tile.addEventListener('click', () => openInspect(null));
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
          text: page.files_recorded ? '这里没有文件。' : '这张快照拍于更新之前，没有记录文件；下次快照之后就有了。',
        }),
      ),
    );
    more.hidden = true;
    return;
  }

  rows.replaceChildren(
    ...shown.map((file) => {
      const where = file.dir === page.root ? '（就在这个目录里）' : childName(file.dir, page.root);
      const open = el(
        'button',
        { type: 'button', class: 'icon-button', 'aria-label': `在资源管理器中打开 ${file.name} 所在的目录`, title: '在资源管理器中打开' },
      );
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
      icon.append(svg('path', { d: 'M3 6h6l2 2h10v11H3z' }));
      open.append(icon);
      open.addEventListener('click', async () => {
        try {
          await tauri.core.invoke('open_folder', { path: file.dir });
        } catch (err) {
          showBanner('error', String(err));
        }
      });
      return el(
        'tr',
        {},
        el('th', { scope: 'row', class: 'cell-file', text: file.name }),
        el('td', { class: 'cell-where', text: where }),
        el('td', { class: 'cell-strong', text: formatSize(file.size_bytes) }),
        el('td', { text: file.modified_at ? formatDay(file.modified_at, now) : '—' }),
        el('td', {}, open),
      );
    }),
  );
  more.hidden = files.length <= FILES_PREVIEW;
  more.textContent = sp.allFiles ? `只看前 ${FILES_PREVIEW} 个` : `显示前 ${files.length} 个`;
}

function openSpaceRootMenu() {
  const roots = (state.data && state.data.roots) || [];
  const page = sp.page;
  const now = new Date();
  const items = roots.map((entry) => {
    const item = el(
      'button',
      {
        type: 'button',
        class: 'menu-item',
        role: 'menuitemradio',
        'aria-checked': String(Boolean(page) && entry.root === page.root),
      },
      el('span', { class: 'mono menu-item-path', text: entry.root }),
      el('span', {
        class: 'menu-item-sub',
        text: `上次 ${formatWhen(entry.latest.created_at, now)} · ${formatSize(entry.latest.total_size_bytes)}`,
      }),
    );
    item.addEventListener('click', () => {
      closeMenus();
      selectRoot(entry.root);
      loadSpace();
    });
    return item;
  });
  openMenu($('sp-root-button'), $('sp-root-menu'), items);
}

function initSpace() {
  $('sp-color').replaceChildren(
    ...SPACE_COLORS.map((color) => {
      const button = el('button', { type: 'button', 'data-days': String(color.days), text: color.words });
      button.addEventListener('click', () => chooseSpaceColor(color.days));
      return button;
    }),
  );
  renderSpaceColor();
  $('sp-root-button').addEventListener('click', () => {
    if ($('sp-root-menu').hidden) openSpaceRootMenu();
    else closeMenus();
  });
  $('sp-snapshot-now').addEventListener('click', () => {
    if (sp.page) startSnapshot(sp.page.root);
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
