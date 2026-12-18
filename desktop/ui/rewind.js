'use strict';

// Replay. One read per level, no filesystem access or IPC during playback.
// A series contains null for a missing entry, 0 for an observed empty directory.
const rewind = (() => {
  const ui = (id) => $('rw-' + id);
  const set = (id, text) => { ui(id).textContent = text; };
  const value = (r, i) => r.sizes[i] ?? 0;
  const max = (values) => Math.max(...values.map((n) => n ?? 0));
  const put = (node, attributes) => {
    for (const [key, val] of Object.entries(attributes)) node.setAttribute(key, val);
  };
  let page = null;
  let seq = 0;
  let current = 0;
  // null: compare each snapshot with the one before it.
  let pinned = null;
  let peak = 0;
  let back = null;
  let timer = null;
  let rows = [];
  let tiles = [];
  let requestedDir = null;
  let hover = null;
  let plot = [];
  let drag = null;
  const ghost = () => ui('ghost').checked;
  const frames = () => page.frames;
  const last = () => frames().length - 1;
  const base = () => pinned === null ? Math.max(0, current - 1) : pinned;
  const delta = (row) => value(row, current) - value(row, base());
  const tone = (d) => d > 0 ? 'grow' : d < 0 ? 'shrink' : '';
  const nameOf = (r) => r.path ? childName(r.path, page.dir) : r.name;
  const size = (n) => n === null ? t('没有记录') : formatSize(n);
  const stamp = (f) => {
    const d = new Date(f.created_at);
    return pad2(d.getMonth() + 1) + '/' + pad2(d.getDate()) + ' ' + pad2(d.getHours()) + ':' + pad2(d.getMinutes());
  };
  const label = (f) => '#' + f.id + ' · ' + stamp(f);

  function leave() {
    ++seq;
    stop();
    hover = null;
    drag = null;
    ui('tip').hidden = true;
  }

  async function load(options = {}) {
    leave();
    const request = seq;
    const old = page && page.root === state.root ? page : null;
    const dir = options.dir ?? requestedDir ?? old?.dir ?? null;
    requestedDir = null;
    ui('content').hidden = true;
    ui('notice').hidden = false;
    ui('retry').hidden = true;
    set('notice-text', t('正在读取快照…'));
    renderRootButton('rw', state.root || '');
    try {
      const result = await tauri.core.invoke('rewind', {
        root: state.root, dir, method: options.method ?? old?.method ?? null,
        page: options.page ?? old?.page ?? 0,
      });
      if (request !== seq) return;
      if (!result) {
        page = null;
        set('notice-text', t('还没有快照。'));
        ui('retry').hidden = false;
        return;
      }
      const keep = old && old.page === result.page && old.method === result.method && old.root === result.root;
      const find = (i) => keep ? result.frames.findIndex((f) => f.id === old.frames[i]?.id) : -1;
      const at = find(current);
      const ref = find(pinned);
      page = result;
      current = !keep || at < 0 || current === old.frames.length - 1 ? last() : at;
      peak = frames().reduce((k, f, i, fs) => (f.total ?? -1) > (fs[k].total ?? -1) ? i : k, 0);
      // A reference the user chose survives a reload of the same series.
      pinned = keep && ref >= 0 ? ref : null;
      back = null;
      ui('missing').checked = false;
      ui('notice').hidden = true;
      ui('content').hidden = false;
      renderRootButton('rw', page.root);
      makeControls();
      makeRows();
      layout();
      render();
    } catch (err) {
      if (request !== seq) return;
      ui('content').hidden = true;
      ui('notice').hidden = false;
      ui('retry').hidden = false;
      set('notice-text', String(err));
    }
  }

  function open(dir) {
    document.querySelector('.main').scrollTop = 0;
    load({ dir });
  }

  function makeControls() {
    const methods = Object.entries(page.methods).map(([method, n]) =>
      new Option((method === 'index' ? t('快速扫描') : t('逐目录扫描')) + ' · ' + t('{n} 张快照', { n }), method));
    ui('method').replaceChildren(...methods);
    ui('method').value = page.method;
    ui('pages').hidden = page.pages <= 1;
    ui('pages').replaceChildren(...Array.from({ length: page.pages }, (_, i) =>
      new Option(t('第 {i} 段，共 {n} 段', { i: page.pages - i, n: page.pages }), i)));
    ui('pages').value = page.page;
    const trail = [];
    page.trail.forEach((step, i) => {
      if (i > 0) trail.push(el('span', { class: 'trail-sep', 'aria-hidden': 'true', text: '›' }));
      if (i === page.trail.length - 1) {
        trail.push(el('span', { class: 'trail-here', text: step.name }));
      } else {
        const button = el('button', { type: 'button', class: 'trail-step', text: step.name });
        button.addEventListener('click', () => open(step.path));
        trail.push(button);
      }
    });
    ui('trail').replaceChildren(...trail);
    const choices = () => frames().map((f, i) => new Option(label(f) + ' · ' + size(f.total), i));
    ui('current').replaceChildren(...choices());
    ui('compare').replaceChildren(new Option(t('跟随上一张快照'), 'prev'), ...choices());
    ui('range').max = last();
    for (const id of ['range', 'current', 'compare', 'play', 'pin', 'peak', 'speed', 'anchor']) {
      ui(id).disabled = !last();
    }
  }

  function makeRows() {
    rows = page.children.slice();
    for (const [key, name] of [
      ['loose', t('直接放在这里的文件')],
      ['other', t('其他 {n} 个目录', { n: page.grouped })],
    ]) {
      const sizes = frames().map((f) => f.total === null ? null : f[key]);
      if (max(sizes)) rows.push({ name, sizes, overflow: key === 'other' });
    }
    for (const row of rows) row.size = max(row.sizes);
    const sorted = rows.filter((r) => r.size > 0).sort((a, b) => b.size - a.size);
    const total = sorted.reduce((s, r) => s + r.size, 0);
    // In Temp, hundreds of short-lived entries can all be below Space's
    // threshold. Keep a few of their outlines visible alongside the group.
    const main = sorted.filter((r, i) => i < MAX_TILES &&
      r.size >= (i < 8 ? 0.004 : MIN_TILE_SHARE) * total);
    const tail = sorted.slice(main.length);
    if (tail.length === 1) main.push(tail[0]);
    if (tail.length > 1) {
      const sizes = frames().map((f, i) => f.total === null ? null : tail.reduce((s, r) => s + value(r, i), 0));
      const n = tail.length + (tail.some((r) => r.overflow) ? page.grouped - 1 : 0);
      main.push({ name: t('其他 {n} 项', { n }), sizes, size: max(sizes), group: true });
    }
    // Fixed order also in normal mode: a block should grow in place, not
    // leap across the screen when it overtakes another folder.
    tiles = main.sort((a, b) => b.size - a.size).map(makeTile);
    ui('map').replaceChildren(...tiles.map((x) => x.box));
  }

  function makeTile(row) {
    const area = (cls) => el('span', { class: cls, 'aria-hidden': true });
    const fill = area('rw-fill');
    const past = area('rw-past');
    const outline = area('rw-outline');
    const title = el('span', { class: 'rw-name', text: nameOf(row) });
    const bytes = el('span', { class: 'rw-bytes serif' });
    const change = el('span', { class: 'rw-change' });
    const info = el('span', { class: 'rw-info' }, bytes, change);
    const link = row.path || row.group;
    const box = el(link ? 'button' : 'div', {
      type: link ? 'button' : null, class: 'rw-tile',
    }, past, fill, outline, title, info);
    if (row.path) box.addEventListener('click', () => open(row.path));
    if (row.group) box.addEventListener('click', () => showDetails(false));
    const mark = (item) => { hover = item; renderNote(); };
    box.addEventListener('pointerenter', () => mark(row));
    box.addEventListener('pointerleave', () => mark(null));
    box.addEventListener('focus', () => mark(row));
    box.addEventListener('blur', () => mark(null));
    return { row, box, fill, past, outline, title, bytes, change, info };
  }

  // Fixed column/row splits derived from peak sizes. In ghost mode each
  // side scales by sqrt(size / peak), so area, not length, encodes bytes.
  // In normal mode the same partitions redistribute their space per frame.
  function layoutMap() {
    const map = ui('map');
    const w = map.clientWidth, h = map.clientHeight;
    if (!w || !h) return;
    const fixed = ghost();
    const weights = tiles.map(({ row }) => fixed ? row.size : value(row, current));
    const sum = (a, b, fn) => {
      let n = 0;
      for (let i = a; i < b; i++) n += fn(i);
      return n;
    };
    // Use the historical layout for the split direction, independently
    // of the changing dimensions of the normal view.
    const peakSize = (i) => tiles[i].row.size;
    const weight = (i) => weights[i];
    function split(a, b, x, y, width, height, pw, ph) {
      if (b === a + 1) {
        const item = tiles[a];
        const tw = Math.round(x + width) - Math.round(x) - 4;
        const th = Math.round(y + height) - Math.round(y) - 4;
        item.box.hidden = tw < 1 || th < 1;
        Object.assign(item.box.style, {
          left: Math.round(x) + 2 + 'px', top: Math.round(y) + 2 + 'px',
          width: Math.max(0, tw) + 'px', height: Math.max(0, th) + 'px',
        });
        item.box.classList.toggle('rw-small', tw < 160 || th < 104);
        item.box.classList.toggle('rw-slim', tw < 92 || th < 71);
        item.info.hidden = tw < 62 || th < 46;
        item.title.hidden = tw < 32 || th < 20;
        return;
      }
      const all = sum(a, b, peakSize);
      let k = a + 1, left = peakSize(a);
      while (k < b - 1 && left + peakSize(k)/2 < all/2) left += peakSize(k++);
      const f = left / all;
      const total = sum(a, b, weight);
      const ratio = total ? sum(a, k, weight) / total : 0;
      if (pw > ph) {
        split(a, k, x, y, width * ratio, height, pw * f, ph);
        split(k, b, x + width * ratio, y, width * (1 - ratio), height, pw * (1 - f), ph);
      } else {
        split(a, k, x, y, width, height * ratio, pw, ph * f);
        split(k, b, x, y + height * ratio, width, height * (1 - ratio), pw, ph * (1 - f));
      }
    }
    if (tiles.length) split(0, tiles.length, 0, 0, w, h, w, h);
  }

  function status(r) {
    if (r.sizes[current] === null) {
      if (r.sizes[base()] === null || frames()[current].skipped) return t('没有记录');
      return current > base() ? t('本次未见') : t('尚未出现');
    }
    if (r.sizes[base()] === null) return base() < current && !frames()[base()].skipped ? t('新增') : t('参考快照未记录');
    return delta(r) ? formatDelta(delta(r)) : t('无变化');
  }

  function describe(r) {
    return nameOf(r) + '  ·  ' + size(r.sizes[base()]) + ' → ' + size(r.sizes[current]);
  }

  function renderMap() {
    const fixed = ghost();
    ui('map').classList.toggle('rw-ghost', fixed);
    const frame = frames()[current];
    const empty = !tiles.length || (!frame.total && (!fixed || !frames()[base()].total));
    ui('map').classList.toggle('rw-empty', empty);
    ui('map').dataset.message = frame.total === null ? t('这张快照没有记录此目录。') : t('这个目录没有占用空间。');
    const scale = Math.max(1, ...tiles.map((x) => Math.abs(delta(x.row))));
    for (const { row, box, past, fill, outline, bytes, change } of tiles) {
      const n = row.sizes[current], old = row.sizes[base()], d = delta(row);
      const ratio = (v) => (Math.sqrt((v ?? 0) / row.size) * 100).toFixed(4) + '%';
      const was = ratio(old);
      const now = fixed ? ratio(n) : '100%';
      for (const marker of [past, outline]) {
        marker.hidden = !fixed || !old;
        marker.style.width = marker.style.height = was;
      }
      fill.style.width = fill.style.height = now;
      fill.style.backgroundColor = d
        ? 'color-mix(in srgb, var(--rw-flat), var(--rw-' + (d > 0 ? 'up' : 'down') + ') ' +
          Math.round(18 + 82 * Math.sqrt(Math.abs(d)/scale)) + '%)'
        : 'var(--rw-flat)';
      box.classList.toggle('rw-gone', n === null);
      box.classList.toggle('rw-quiet', n === null && old === null);
      box.title = describe(row);
      box.setAttribute('aria-label', box.title + ' · ' + status(row));
      bytes.textContent = n === null ? status(row) : formatSize(n);
      change.textContent = n === null ? (old === null ? '' : t('原有 {size}', { size: size(old) })) : status(row);
      box.inert = empty || (fixed && n === null && old === null);
    }
    layoutMap();
    // Keep the reference outline away from the name and figures, even
    // on small tiles. Batch geometry reads before the clip writes.
    if (fixed && !empty) maskLabels();
  }

  function maskLabels() {
    const masks = tiles.map(({ outline, title, info }) => {
      if (outline.hidden) return 'none';
      const rect = outline.getBoundingClientRect();
      let path = '0 0,100% 0,100% 100%,0 100%,0 0';
      for (const text of [title, info]) {
        const r = text.getBoundingClientRect();
        if (!r.width || r.bottom < rect.top - 2) continue;
        const a = Math.max(3, r.left - rect.left - 3) + 'px';
        const b = r.top - rect.top - 2 + 'px';
        const x = r.right - rect.left + 3 + 'px', y = r.bottom - rect.top + 2 + 'px';
        path += ',' + a+' '+b+','+x+' '+b+','+x+' '+y+','+a+' '+y+','+a+' '+b+',0 0';
      }
      return 'polygon(evenodd,' + path + ')';
    });
    tiles.forEach((item, i) => { item.outline.style.clipPath = masks[i]; });
  }

  function renderNote() {
    const largest = rows.reduce((best, row) =>
      !best || Math.abs(delta(row)) > Math.abs(delta(best)) ? row : best, null);
    let note = t('与参考快照相比没有变化');
    if (!last()) note = t('只有一张同类快照，再拍一张即可回放。');
    else if (current === base()) note = t('当前与参考快照重合');
    else if (largest && delta(largest)) note = t('变化最大') + '  ·  ' + describe(largest);
    set('note', hover ? describe(hover) : note);
    ui('note').title = ui('note').textContent;
  }

  function onlyReference(r) {
    return r.path && r.sizes[base()] !== null && r.sizes[current] === null;
  }

  function showDetails(missing) {
    stop();
    ui('missing').checked = missing;
    ui('details').open = true;
    renderDetails();
    ui('details').scrollIntoView({ block: 'start' });
  }

  function renderDetails() {
    if (!ui('details').open) return;
    set('old', label(frames()[base()]));
    set('now', label(frames()[current]));
    const sorted = ui('missing').checked ? rows.filter(onlyReference) : rows.slice();
    sorted.sort((a, b) => Math.abs(delta(b)) - Math.abs(delta(a)) || b.size - a.size);
    ui('no-match').hidden = sorted.length > 0;
    ui('rows').replaceChildren(...sorted.map((r) => {
      const name = nameOf(r);
      const entry = r.path ? el('button', { type: 'button', class: 'link', text: name }) : name;
      if (r.path) entry.addEventListener('click', () => open(r.path));
      return el('tr', {},
        el('td', { title: r.path || name }, entry),
        el('td', { text: size(r.sizes[base()]) }),
        el('td', { text: size(r.sizes[current]) }),
        el('td', { class: tone(delta(r)), text: status(r) }));
    }));
  }

  function layout() {
    const width = ui('chart').clientWidth, height = ui('chart').clientHeight;
    if (!page || !width || !height) return;
    const points = frames().map((f) => f.total ?? 0);
    const low = Math.min(...points), range = Math.max(1, max(points) - low);
    plot = points.map((n, i) => ({
      x: last() ? 9 + (width - 18) * i / last() : width / 2,
      y: height - 9 - (height - 17) * (n - low) / range,
    }));
    const path = plot.map(({ x, y }, i) => (i ? 'L' : 'M') + x + ' ' + y).join(' ');
    put(ui('line'), { d: path });
    put(ui('ink'), { d: path });
    put(ui('area'), { d: path + 'V' + (height - 3) + 'H' + plot[0].x + 'Z' });
    const axis = 'M9 ' + (height - 3) + 'H' + (width - 9);
    put(ui('axis'), { d: axis + plot.map((p) => 'M' + p.x + ' ' + (height - 3) + 'v3').join('') });
    const count = Math.min(last(), Math.max(1, Math.floor(width / 115)));
    const ticks = [];
    for (let n = 0; n <= count; n++) {
      const i = count ? Math.round(last() * n / count) : 0;
      const tick = el('span', { text: stamp(frames()[i]) });
      tick.style.left = plot[i].x + 'px';
      ticks.push(tick);
    }
    ui('ticks').replaceChildren(...ticks);
    renderCursor();
    layoutMap();
    if (ghost()) maskLabels();
  }

  function renderCursor() {
    if (!plot[current] || !plot[base()]) return;
    const { x, y } = plot[current], ref = plot[base()];
    const bottom = ui('chart').clientHeight - 2;
    put(ui('needle'), { d: 'M' + x + ' 2V' + bottom });
    put(ui('dot'), { cx: x, cy: y });
    put(ui('anchor-line'), { d: 'M' + ref.x + ' -3V' + bottom });
    put(ui('anchor-dot'), { transform: 'translate(' + ref.x + ' ' + ref.y + ')' });
    ui('anchor').style.left = ref.x + 'px';
    ui('anchor').title = t('参考快照') + ' ' + label(frames()[base()]);
    ui('progress').firstElementChild.setAttribute('width', x);
  }

  function buttons() {
    ui('prev').disabled = current === 0;
    ui('next').disabled = current === last();
    set('play', timer ? t('暂停') : current === last() ? t('回放') : t('播放'));
    ui('play').classList.toggle('rw-playing', !!timer);
    const atPeak = current === peak && !timer;
    set('peak', atPeak ? t('前往快照 #{id}', { id: frames()[returnIndex()].id }) :
      t('跳到峰值') + ' · ' + size(frames()[peak].total));
  }

  function render() {
    const frame = frames()[current], ref = frames()[base()];
    const d = (frame.total ?? 0) - (ref.total ?? 0);
    ui('range').value = current;
    ui('range').setAttribute('aria-valuetext', label(frame) + ' · ' + size(frame.total));
    ui('current').value = current;
    ui('compare').value = pinned ?? 'prev';
    set('stamp', stamp(frame));
    set('id', '#' + frame.id);
    // The first snapshot has none before it.
    set('compare-name', pinned !== null ? label(ref) :
      current ? t('上一张') + ' ' + label(ref) : t('跟随上一张快照'));
    set('total', size(frame.total));
    set('delta', !last() ? '' : frame.total === null ? (ref.total === null ? '' : t('原有 {size}', { size: size(ref.total) })) :
      ref.total === null ? t('参考快照未记录') : formatDelta(d));
    ui('delta').className = frame.total === null || ref.total === null ? '' : tone(d);
    set('free', frame.free === null ? '' : t('所在磁盘剩余 {size}', { size: size(frame.free) }));
    const missing = rows.filter(onlyReference).length;
    ui('show-missing').hidden = !missing;
    set('show-missing', t('明细中仅参考快照有的目录（{n}）', { n: missing }));
    buttons();
    renderCursor();
    renderMap();
    renderNote();
    renderDetails();
  }

  function stop() {
    clearTimeout(timer);
    timer = null;
    if (page) buttons();
  }

  function seek(i) {
    stop();
    hover = null;
    current = Math.max(0, Math.min(last(), i));
    render();
  }

  function schedule() {
    timer = setTimeout(() => {
      current++;
      timer = null;
      if (current < last()) schedule();
      render();
    }, 1200 / Number(ui('speed').value));
  }

  function play() {
    if (timer) return stop();
    if (!last()) return;
    hover = null;
    ui('tip').hidden = true;
    if (current === last()) current = 0;
    schedule();
    render();
  }

  function returnIndex() {
    return back !== null && back !== peak ? back : peak === last() ? 0 : last();
  }

  function position(event) {
    const rect = ui('range').getBoundingClientRect();
    const t = (event.clientX - rect.left - 9) / Math.max(1, rect.width - 18);
    return Math.max(0, Math.min(last(), Math.round(t * last())));
  }

  function tip(i) {
    const node = ui('tip');
    node.hidden = false;
    node.textContent = label(frames()[i]) + ' · ' + size(frames()[i].total);
    const x = Math.min(plot[i].x - node.offsetWidth / 2, ui('track').clientWidth - node.offsetWidth);
    node.style.left = Math.max(0, x) + 'px';
  }

  function init() {
    initRootButton('rw', () => state.root, () => load());
    ui('ghost').checked = recall('diskdrift.ghost') !== 'off';
    ui('ghost').addEventListener('change', () => {
      remember('diskdrift.ghost', ghost() ? 'on' : 'off');
      if (page) render();
    });
    $('sp-rewind').addEventListener('click', () => {
      if (!sp.page) return;
      requestedDir = sp.page.dir;
      page = null;
      showView('rewind');
    });
    ui('method').addEventListener('change', () => load({ method: ui('method').value, page: 0 }));
    ui('pages').addEventListener('change', () => load({ page: Number(ui('pages').value) }));
    ui('retry').addEventListener('click', () => load());
    ui('details').addEventListener('toggle', () => { if (page) renderDetails(); });
    ui('show-missing').addEventListener('click', () => showDetails(true));
    ui('missing').addEventListener('change', renderDetails);
    ui('play').addEventListener('click', play);
    ui('prev').addEventListener('click', () => seek(current - 1));
    ui('next').addEventListener('click', () => seek(current + 1));
    ui('speed').addEventListener('change', () => {
      if (timer) { clearTimeout(timer); schedule(); }
    });
    ui('peak').addEventListener('click', () => {
      if (current === peak) seek(returnIndex());
      else { back = current; seek(peak); }
    });
    ui('pin').addEventListener('click', () => { pinned = current; render(); });
    ui('current').addEventListener('change', () => seek(Number(ui('current').value)));
    ui('compare').addEventListener('change', () => {
      pinned = ui('compare').value === 'prev' ? null : Number(ui('compare').value);
      render();
    });
    const slider = ui('range'), handle = ui('anchor');
    slider.addEventListener('input', () => seek(Number(slider.value)));
    slider.addEventListener('pointerdown', stop);
    slider.addEventListener('pointermove', (event) => tip(position(event)));
    slider.addEventListener('pointerleave', () => { ui('tip').hidden = true; });
    handle.addEventListener('pointerdown', (event) => {
      if (event.button || !event.isPrimary) return;
      stop();
      drag = event.pointerId;
      handle.setPointerCapture(drag);
      tip(base());
    });
    handle.addEventListener('pointermove', (event) => {
      if (drag !== event.pointerId) return;
      pinned = position(event);
      tip(pinned);
      render();
    });
    handle.addEventListener('lostpointercapture', () => { drag = null; ui('tip').hidden = true; });
    handle.addEventListener('keydown', (event) => {
      const step = event.key === 'ArrowLeft' ? -1 : event.key === 'ArrowRight' ? 1 : 0;
      if (step) {
        event.preventDefault();
        pinned = Math.max(0, Math.min(last(), base() + step));
        render();
      }
    });
    document.addEventListener('visibilitychange', () => { if (document.hidden) stop(); });
    document.addEventListener('keydown', (event) => {
      if (state.view !== 'rewind' || !page || ui('content').hidden || document.querySelector('dialog[open]')) return;
      if (event.target.closest('select, textarea, [contenteditable], .menu')) return;
      const up = (event.altKey && event.key === 'ArrowUp') || event.key === 'Backspace';
      if (up && page.trail.length > 1) {
        event.preventDefault();
        open(page.trail[page.trail.length - 2].path);
      }
    });
    new ResizeObserver(() => {
      if (state.view === 'rewind' && !ui('content').hidden) layout();
    }).observe(ui('map'));
  }

  return { init, leave, load };
})();
