'use strict';

// Settings page. Only what works without a background process is live: the
// tracked directories, adding one, and where the data is. Automatic
// snapshots, start-up and the tray are shown disabled until they exist.
// Uses the helpers and `state` from app.js.

function renderSettings() {
  const data = state.data;
  if (!data) return;
  const now = new Date();

  $('st-roots').replaceChildren(
    ...data.roots.map((entry) => {
      const stop = el('button', {
        type: 'button',
        class: 'btn btn-outline',
        title: '还没做：要等自动快照做好才有意义',
        text: '停止追踪',
      });
      stop.disabled = true;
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
        stop,
      );
    }),
  );

  $('st-data-dir').textContent = data.status.data_dir;
  $('st-db-size').textContent = formatSize(data.status.database_size_bytes);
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
}
