//! Page contracts for disk analysis. Existing commands retain their original wire shapes.
use super::*;
use diskdrift::index::recognition::{classify, Candidate};
use diskdrift::index::{DirectFiles, FileItem, Page, CACHE_LIMIT};
use diskdrift::pathutil::{is_under, paths_equal};
use diskdrift::storage::Storage;
use serde::Deserialize;
use std::sync::Mutex;

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn paging_does_not_cross_generations() {
        let request = Paging {
            offset: Some(1),
            limit: None,
            generation: Some(7),
        };
        assert!(request.page(8).is_err());
        assert!(request.page(7).is_ok());
    }
    #[test]
    fn summary_combines_two_streams_and_conserves_space() {
        let page = space::SpacePage {
            root: "r".into(),
            dir: "r".into(),
            trail: vec![],
            snapshot_id: 5,
            created_at: String::new(),
            total_bytes: 2500,
            file_count: 22,
            window_days: 0,
            compared_with: None,
            loose_files_bytes: 500,
            largest_files: vec![],
            files_recorded: true,
            children: (0..20)
                .map(|i| space::SpaceChild {
                    path: i.to_string(),
                    size_bytes: 100,
                    change_bytes: None,
                })
                .collect(),
        };
        let files = [FileItem {
            name: "big".into(),
            size: 450,
            modified_ms: None,
        }];
        let view = View::new(page, Some(&files), 9);
        let s = view.summary;
        assert_eq!(
            (s.children.len(), s.files.len(), s.child_count),
            (13, 1, 20)
        );
        assert_eq!(s.other_directory_bytes, 700);
        assert_eq!(s.other_direct_file_bytes, 50);
        assert_eq!(
            s.total_bytes,
            s.other_direct_file_bytes
                + s.other_directory_bytes
                + s.children.iter().map(|d| d.size_bytes).sum::<u64>()
                + s.files.iter().map(|f| f.size).sum::<u64>()
        );
    }
    #[test]
    fn overlapping_rules_account_for_each_file_once() {
        let analysis: Analysis = serde_json::from_value(serde_json::json!({
            "filesGeneration": 6, "symbolicDir": "%AppData%/Demo/Logs",
            "documents": (["a","b"].map(|source| serde_json::json!({
                "source": source, "format": "winapp2",
                "text": "[Demo]\nDetectFile=%AppData%/Demo\nFileKey1=%AppData%/Demo/Logs|*.log"
            })))
        }))
        .unwrap();
        assert_eq!(analysis.files_generation, Some(6));
        let files = [FileItem {
            name: "abc.log".into(),
            size: 42,
            modified_ms: None,
        }];
        let hits = analyze(analysis, &files).unwrap();
        assert_eq!(hits.logical_bytes, 42);
        assert_eq!(hits.rows.len(), 1);
        assert_eq!(hits.sources.len(), 2);
    }
    #[test]
    fn details_are_evicted_before_summaries() {
        let mut c = Cache {
            file_bytes: CACHE_LIMIT,
            files: Some(("r".into(), "r".into(), 3, Arc::default())),
            direct: Some((1, DirectFiles::default())),
            ..Default::default()
        };
        c.trim();
        assert!(c.files.is_none());
        assert!(c.direct.is_some());
    }
    #[test]
    fn tray_keeps_direct_summaries_and_drops_transient_pages() {
        use diskdrift::scanner::{scan, ScanMethodChoice, ScanOptions};
        let d = tempfile::tempdir().unwrap();
        let root = d.path().join("tree");
        std::fs::create_dir(&root).unwrap();
        let opts = ScanOptions {
            root: root.clone(),
            exclude: None,
            max_depth: None,
            method: ScanMethodChoice::Walk,
        };
        let writer = Storage::init(d.path()).unwrap();
        let queries = Queries::default();
        std::fs::write(root.join("first"), b"1").unwrap();
        let summary = scan(&opts, &mut |_| {}).unwrap().direct;
        let generation = {
            let mut state = queries.0.lock().unwrap();
            state.publish(d.path(), 1, summary);
            let generation = state.next();
            state.files = Some(("r".into(), "r".into(), generation, Arc::default()));
            state.history = Some(("r".into(), generation, 1, Some(3), 2));
            generation
        };
        queries.set_in_tray(true);
        {
            let mut state = queries.0.lock().unwrap();
            assert!(state.files.is_none() && state.history.is_none());
            assert_eq!(
                state.direct.as_ref().unwrap().1.get(&root).unwrap()[0].name,
                "first"
            );
            // A scan can finish after hide. Keep its summary, but a background
            // request must not pin a live directory listing.
            std::fs::write(root.join("second"), b"22").unwrap();
            let updated = scan(&opts, &mut |_| {}).unwrap().direct;
            writer
                .connection()
                .execute_batch("CREATE TABLE scanned(x INTEGER)")
                .unwrap();
            state.publish(d.path(), 2, updated);
            state.files = Some(("r".into(), "r".into(), generation, Arc::default()));
            state.trim();
            assert!(state.files.is_none());
        }
        queries.set_in_tray(false);
        {
            let mut state = queries.0.lock().unwrap();
            state.observe(d.path()).unwrap();
            let (id, summaries) = state.direct.as_ref().unwrap();
            assert_eq!(*id, 2);
            assert_eq!(summaries.get(&root).unwrap()[0].name, "second");
            assert_ne!(state.next(), generation);
        }
        queries.set_in_tray(true);
        writer
            .connection()
            .execute_batch("INSERT INTO scanned VALUES (1)")
            .unwrap();
        queries.set_in_tray(false);
        let mut state = queries.0.lock().unwrap();
        state.observe(d.path()).unwrap();
        assert!(
            state.direct.is_none(),
            "a commit while hidden invalidates summaries"
        );
    }
    #[test]
    fn another_writer_invalidates_cached_pages() {
        let d = tempfile::tempdir().unwrap();
        let writer = Storage::init(d.path()).unwrap();
        let mut cache = Cache::default();
        cache.observe(d.path()).unwrap();
        cache.history = Some(("r".into(), cache.next(), 1, Some(3), 2));
        cache.observe(d.path()).unwrap();
        assert!(cache.history.is_some());
        writer
            .connection()
            .execute_batch("CREATE TABLE observer_test(x INTEGER)")
            .unwrap();
        cache.observe(d.path()).unwrap();
        assert!(cache.history.is_none());
    }
    /// A root renamed only in letter case keeps its first spelling in the
    /// database, so the pages must still read it under that spelling.
    #[cfg(windows)]
    #[test]
    fn a_directory_renamed_only_in_case_stays_readable() {
        let d = tempfile::tempdir().unwrap();
        let data = d.path().join("data");
        let root = d.path().join("Photos");
        std::fs::create_dir_all(root.join("Trip")).unwrap();
        std::fs::write(root.join("Trip").join("a.jpg"), b"abc").unwrap();
        let mut service = SnapshotService::new(data.clone()).unwrap();
        let mut snapshot = |root: &Path| {
            service
                .run_snapshot_cancellable(root, &mut |_| {}, &AtomicBool::new(false))
                .unwrap()
                .root_path
        };
        let stored = snapshot(&root);
        let check = |dir: &Path| {
            let store = Storage::open(&data).unwrap();
            checked_directory(&store, &stored.to_string_lossy(), &dir.to_string_lossy())
        };
        assert!(check(&stored.join("Trip")).is_ok());

        let renamed = d.path().join("photos");
        std::fs::rename(&root, &renamed).unwrap();
        std::fs::rename(renamed.join("Trip"), renamed.join("trip")).unwrap();
        assert!(check(&stored).is_ok());
        let path = check(&stored.join("Trip")).unwrap();
        assert_eq!(live_files(&path).unwrap()[0].name, "a.jpg");

        // The next snapshot keeps the root's spelling and takes the new one
        // of the folder inside.
        assert_eq!(snapshot(&renamed), stored);
        assert!(check(&stored).is_ok());
        assert!(check(&stored.join("trip")).is_ok());

        // Not a case change: a link to somewhere else in the folder's place.
        std::fs::rename(renamed.join("trip"), d.path().join("elsewhere")).unwrap();
        let made = std::process::Command::new("cmd")
            .args(["/C", "mklink", "/J"])
            .arg(renamed.join("trip"))
            .arg(d.path().join("elsewhere"))
            .output()
            .unwrap();
        assert!(made.status.success(), "{made:?}");
        assert!(check(&stored.join("trip")).is_err());
    }
    #[test]
    fn only_committed_direct_files_may_replace_loose_bytes() {
        let files = vec![FileItem {
            name: "abc".into(),
            size: 12,
            modified_ms: None,
        }];
        assert_eq!(remaining(15, &files), Some(3));
        assert_eq!(remaining(11, &files), None);
    }
}

#[derive(Default)]
pub struct Queries(Mutex<Cache>);

#[derive(Default)]
struct Cache {
    in_tray: bool,
    observer: Option<(Storage, i64)>,
    seq: u64,
    file_bytes: usize,
    hit_bytes: usize,
    direct: Option<(i64, DirectFiles)>,
    space: Option<(SpaceKey, View)>,
    files: Option<(String, String, u64, Arc<Vec<FileItem>>)>,
    history: Option<(String, u64, usize, Option<i64>, usize)>,
    hits: Option<(String, String, u64, AnalysisResult)>,
}

type SpaceKey = (Option<String>, Option<String>, u32, usize);
struct View {
    page: space::SpacePage,
    summary: Summary,
    bytes: usize,
}

#[derive(Serialize, Clone)]
pub struct Summary {
    snapshot_id: i64,
    generation: u64,
    total_bytes: u64,
    dir: String,
    children: Vec<space::SpaceChild>,
    files: Vec<FileItem>,
    other_directory_bytes: u64,
    other_direct_file_bytes: u64,
    child_count: usize,
    direct_summary_available: bool,
}

fn remaining(bytes: u64, files: &[FileItem]) -> Option<u64> {
    files.iter().try_fold(bytes, |n, f| n.checked_sub(f.size))
}

impl View {
    fn new(page: space::SpacePage, direct: Option<&[FileItem]>, generation: u64) -> Self {
        // Only the top 14 of each sorted stream can contribute to the 14 largest tiles.
        let mut children = Vec::new();
        let mut files = Vec::new();
        let items = direct.filter(|d| remaining(page.loose_files_bytes, d).is_some());
        let mut dirs = page.children.iter().peekable();
        let mut names = items.unwrap_or_default().iter().peekable();
        let mut other_directory_bytes = page.total_bytes.saturating_sub(page.loose_files_bytes);
        let mut other_direct_file_bytes = page.loose_files_bytes;
        for _ in 0..14 {
            let d = dirs.peek().map_or(0, |v| v.size_bytes);
            let f = names.peek().map_or(0, |v| v.size);
            if d.max(f) == 0 || u128::from(d.max(f)) * 1000 < u128::from(page.total_bytes) * 12 {
                break;
            }
            if d >= f {
                if let Some(row) = dirs.next() {
                    children.push(row.clone());
                    other_directory_bytes = other_directory_bytes.saturating_sub(d);
                }
            } else if let Some(row) = names.next() {
                files.push(row.clone());
                other_direct_file_bytes -= f;
            }
        }
        let summary = Summary {
            generation,
            dir: page.dir.clone(),
            total_bytes: page.total_bytes,
            snapshot_id: page.snapshot_id,
            child_count: page.children.len(),
            children,
            files,
            other_directory_bytes,
            other_direct_file_bytes,
            direct_summary_available: items.is_some(),
        };
        let bytes = page.children.capacity() * size_of::<space::SpaceChild>()
            + page
                .children
                .iter()
                .map(|e| e.path.capacity())
                .sum::<usize>()
            + page.largest_files.capacity() * size_of::<space::FileDoc>()
            + page
                .largest_files
                .iter()
                .map(|e| e.name.capacity() + e.dir.capacity() + 64)
                .sum::<usize>()
            + page
                .trail
                .iter()
                .map(|e| e.name.capacity() + e.path.capacity() + 96)
                .sum::<usize>()
            + summary
                .children
                .iter()
                .map(|e| e.path.capacity() + 128)
                .sum::<usize>()
            + summary
                .files
                .iter()
                .map(|e| e.name.capacity() + 64)
                .sum::<usize>()
            + page.root.len() * 3
            + page.dir.len() * 4
            + 4096;
        Self {
            page,
            summary,
            bytes,
        }
    }
}

#[derive(Deserialize, Default)]
pub struct Paging {
    offset: Option<usize>,
    limit: Option<usize>,
    generation: Option<u64>,
}
impl Paging {
    fn page(&self, generation: u64) -> Result<Page, String> {
        let offset = self.offset.unwrap_or_default();
        if self.generation.is_some_and(|v| v != generation)
            || (offset > 0 && self.generation.is_none())
        {
            return Err("stale_page".into());
        }
        Page::new(offset, self.limit).map_err(str::to_owned)
    }
    fn slice<T: Clone>(&self, generation: u64, all: &[T]) -> Result<Batch<T>, String> {
        let page = self.page(generation)?;
        Ok(Batch {
            generation,
            total: all.len(),
            next: page.next(all.len()),
            items: page.view(all).to_vec(),
        })
    }
}
#[derive(Serialize)]
pub struct Batch<T> {
    generation: u64,
    total: usize,
    next: Option<usize>,
    items: Vec<T>,
}

fn describe(e: diskdrift::error::DiskDriftError) -> String {
    messages::describe(&e)
}
impl Cache {
    fn clear(&mut self) {
        self.direct = None;
        self.clear_pages();
    }
    fn clear_pages(&mut self) {
        self.space = None;
        self.files = None;
        self.history = None;
        self.hits = None;
    }
    fn next(&mut self) -> u64 {
        self.seq = self.seq.wrapping_add(1);
        self.seq
    }
    fn observe(&mut self, dir: &Path) -> Result<(), String> {
        if !diskdrift::config::db_path(dir).exists() {
            self.clear();
            self.observer = None;
            return Ok(());
        }
        if self
            .observer
            .as_ref()
            .is_none_or(|(s, _)| s.database_path() != diskdrift::config::db_path(dir))
        {
            self.clear();
            self.observer = Storage::open_if_exists(dir)
                .map_err(describe)?
                .map(|s| (s, -1));
        }
        if let Some((store, previous)) = &mut self.observer {
            let version = store
                .connection()
                .query_row("PRAGMA data_version", [], |row| row.get::<_, i64>(0))
                .map_err(|e| e.to_string())?;
            if *previous != version {
                *previous = version;
                self.clear();
            }
        }
        Ok(())
    }
    fn version(&self) -> Option<i64> {
        self.observer.as_ref().map(|(_, version)| *version)
    }
    fn store(&self) -> Result<&Storage, String> {
        self.observer
            .as_ref()
            .map(|(s, _)| s)
            .ok_or_else(|| "no_snapshot".into())
    }
    fn publish(&mut self, dir: &Path, id: i64, direct: DirectFiles) {
        // The commit changes data_version. Save the previous generation
        // before observe invalidates the other pages and their cursors.
        let previous = self.direct.take();
        if self.observe(dir).is_ok() {
            self.clear();
            self.direct = Some((id, direct.with_previous(previous)));
            self.trim();
        }
    }
    fn trim(&mut self) {
        if self.in_tray {
            // Keep the same observer with the resident summaries. SQLite's
            // data_version is only comparable on the same connection.
            self.clear_pages();
            if self.direct.is_none() {
                self.observer = None;
            }
        }
        let size = self.space.as_ref().map_or(0, |(_, v)| v.bytes);
        let direct = self.direct.as_ref().map_or(0, |(_, v)| v.bytes());
        let files = if self.files.is_some() {
            self.file_bytes
        } else {
            0
        };

        let hits = if self.hits.is_some() {
            self.hit_bytes
        } else {
            0
        };
        // Reserve 2 MiB for bounded path keys, container headers and metadata.
        let limit = CACHE_LIMIT - (2 << 20);
        if size + direct + hits + files > limit {
            self.files = None;
        }
        if size + direct + hits > limit {
            self.hits = None;
        }

        if size + direct > limit {
            self.space = None;
        }
        if direct > limit {
            self.direct = None;
        }
    }
}
impl Queries {
    pub fn set_in_tray(&self, hidden: bool) {
        if let Ok(mut state) = self.0.lock() {
            state.in_tray = hidden;
            state.trim();
        }
    }

    pub fn reuse(&self, from: i64, to: i64) {
        if let (Ok(mut state), Ok(dir)) = (self.0.lock(), data_dir()) {
            let saved = state.direct.take().filter(|(id, _)| *id == from);
            if state.observe(&dir).is_ok() {
                state.clear();
                state.direct = saved.map(|(_, files)| (to, files));
                state.trim();
            }
        }
    }

    pub fn publish(&self, id: i64, direct: DirectFiles) {
        if let (Ok(mut state), Ok(dir)) = (self.0.lock(), data_dir()) {
            state.publish(&dir, id, direct);
        }
    }
    fn access<R>(&self, read: impl FnOnce(&mut Cache) -> Result<R, String>) -> Result<R, String> {
        let dir = data_dir().map_err(describe)?;
        let mut state = self.0.lock().map_err(|_| "index_unavailable")?;
        state.observe(&dir)?;
        let result = read(&mut state);
        state.trim();
        result
    }
    fn view<R>(
        &self,
        key: SpaceKey,
        read: impl FnOnce(&View) -> Result<R, String>,
    ) -> Result<Option<R>, String> {
        if key.0.as_ref().is_some_and(|s| s.len() > 131072)
            || key.1.as_ref().is_some_and(|s| s.len() > 131072)
        {
            return Err("invalid_path".into());
        }
        let dir = data_dir().map_err(describe)?;
        // Cache hits borrow one immutable view. A cold SQL query must not
        // block other readers, publication or a cancellation request.
        for _ in 0..2 {
            let observed = {
                let mut cache = self.0.lock().map_err(|_| "index_unavailable")?;
                cache.observe(&dir)?;
                if let Some((_, view)) = cache.space.as_ref().filter(|(k, _)| k == &key) {
                    return read(view).map(Some);
                }
                cache.observer.as_ref().map(|(_, v)| *v)
            };
            let page = space::build(&dir, key.0.as_deref(), key.1.as_deref(), key.2, key.3)
                .map_err(describe)?;
            let mut cache = self.0.lock().map_err(|_| "index_unavailable")?;
            cache.observe(&dir)?;
            if cache.observer.as_ref().map(|(_, v)| *v) != observed {
                continue;
            }
            let Some(page) = page else { return Ok(None) };
            if let Some((_, view)) = cache.space.as_ref().filter(|(k, _)| k == &key) {
                return read(view).map(Some);
            }
            let generation = cache.next();
            let direct = cache
                .direct
                .as_ref()
                .filter(|(id, _)| *id == page.snapshot_id)
                .and_then(|(_, d)| d.get(Path::new(&page.dir)));
            let view = View::new(page, direct, generation);
            let result = read(&view);
            cache.space = Some((key, view));
            cache.trim();
            return result.map(Some);
        }
        Err("stale_page".into())
    }
}

#[tauri::command(async)]
pub fn space(
    queries: State<'_, Arc<Queries>>,
    root: Option<String>,
    dir: Option<String>,
    window_days: u32,
    file_limit: usize,
) -> Result<Option<space::SpacePage>, String> {
    queries.view(
        (root, dir, window_days.min(3650), file_limit.min(500)),
        |v| Ok(v.page.clone()),
    )
}
#[tauri::command(async)]
pub fn space_summary(
    queries: State<'_, Arc<Queries>>,
    root: Option<String>,
    dir: Option<String>,
    window_days: u32,
) -> Result<Option<Summary>, String> {
    queries.view((root, dir, window_days.min(3650), 50), |v| {
        Ok(v.summary.clone())
    })
}
#[tauri::command(async)]
pub fn directory_children_page(
    queries: State<'_, Arc<Queries>>,
    root: Option<String>,
    dir: Option<String>,
    window_days: u32,
    paging: Paging,
) -> Result<Option<Batch<space::SpaceChild>>, String> {
    queries.view((root, dir, window_days.min(3650), 50), |v| {
        paging.slice(v.summary.generation, &v.page.children)
    })
}

#[derive(Serialize, Clone)]
pub struct History {
    snapshot_id: i64,
    created_at_ms: i64,
    total_bytes: u64,
    file_count: u64,
}
#[tauri::command(async)]
pub fn snapshot_history_page(
    queries: State<'_, Arc<Queries>>,
    root: String,
    paging: Paging,
) -> Result<Batch<History>, String> {
    queries.access(|c| {
        if root.len() > 131072 {
            return Err("invalid_path".into());
        }
        let (generation, offset, last, total) = if let Some(generation) = paging.generation {
            let (_, id, offset, last, total) = c
                .history
                .as_ref()
                .filter(|(r, id, _, _, _)| *r == root && *id == generation)
                .ok_or("stale_page")?;
            if *offset != paging.offset.unwrap_or_default() {
                return Err("stale_page".into());
            }
            (*id, *offset, *last, *total)
        } else {
            paging.page(0)?;
            let count: i64 = c
                .store()?
                .connection()
                .query_row(
                    "SELECT COUNT(*) FROM snapshots WHERE root_path=?1",
                    [&root],
                    |r| r.get(0),
                )
                .map_err(|e| e.to_string())?;
            (c.next(), 0, None, count as usize)
        };
        let page = paging.page(generation)?;
        let rows = c
            .store()?
            .history_window(&root, last, paging.limit.unwrap_or(100))
            .map_err(describe)?;
        let last_id = rows.last().map(|r| r.id);
        let items = rows
            .into_iter()
            .map(|s| History {
                snapshot_id: s.id,
                created_at_ms: s.created_at_ms,
                total_bytes: s.total_size_u64(),
                file_count: s.file_count_u64(),
            })
            .collect::<Vec<_>>();
        let next = page.next(total);
        c.history = next.map(|_| (root, generation, offset + items.len(), last_id, total));
        Ok(Batch {
            generation,
            total,
            next,
            items,
        })
    })
}

fn checked_directory(store: &Storage, root: &str, dir: &str) -> Result<PathBuf, String> {
    let denied = "directory_out_of_scope";
    let latest = store
        .get_latest_snapshots_for_root(root, 1)
        .map_err(describe)?;
    let row = latest.first().ok_or(denied)?;
    let path = Path::new(dir);
    if root.len() > 131072
        || dir.len() > 131072
        || !path.is_absolute()
        || !path.starts_with(root)
        || store.get_entry(row.id, dir).map_err(describe)?.is_none()
    {
        return Err(denied.into());
    }
    let normalized = SnapshotService::resolve_root(path).map_err(|_| denied)?;
    // A folder renamed only in letter case is stored under its old spelling,
    // which still leads to it. Any other difference is another folder.
    if !paths_equal(&normalized, path) || is_under(path, &data_dir().map_err(describe)?) {
        return Err(denied.into());
    }
    for parent in path.ancestors().take_while(|p| p.starts_with(root)) {
        let md = parent.symlink_metadata().map_err(|_| denied)?;
        if !md.is_dir() || reparse(&md) {
            return Err(denied.into());
        }
    }
    Ok(normalized)
}
fn reparse(md: &std::fs::Metadata) -> bool {
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        md.file_attributes() & 0x400 != 0
    }
    #[cfg(not(windows))]
    {
        md.is_symlink()
    }
}

fn live_files(dir: &Path) -> Result<Vec<FileItem>, String> {
    let mut items = vec![];
    for item in std::fs::read_dir(dir).map_err(|e| e.to_string())? {
        let entry = item.map_err(|e| e.to_string())?;
        let md = entry.metadata().map_err(|e| e.to_string())?;
        if md.is_file() && !reparse(&md) {
            let name = entry
                .file_name()
                .into_string()
                .map_err(|_| "unrepresentable_file_name")?;
            items.push(FileItem::from_metadata(name, &md));
        }
    }
    diskdrift::index::sort_by(&mut items, |a, b| {
        b.size.cmp(&a.size).then_with(|| a.name.cmp(&b.name))
    });
    Ok(items)
}
#[tauri::command(async)]
pub fn directory_files_page(
    queries: State<'_, Arc<Queries>>,
    root: String,
    dir: String,
    paging: Paging,
) -> Result<Batch<FileItem>, String> {
    let loaded = if paging.generation.is_none() {
        paging.page(0)?;
        let (path, observed) =
            queries.access(|c| Ok((checked_directory(c.store()?, &root, &dir)?, c.version())))?;
        let files = live_files(&path)?;
        let bytes = files.capacity() * size_of::<FileItem>()
            + files.iter().map(|f| f.name.capacity()).sum::<usize>();
        Some((files, bytes, observed))
    } else {
        None
    };
    queries.access(|c| {
        checked_directory(c.store()?, &root, &dir)?;
        if let Some((files, bytes, observed)) = loaded {
            if c.version() != observed {
                return Err("stale_page".into());
            }
            c.file_bytes = bytes;
            c.files = Some((root.clone(), dir.clone(), c.next(), Arc::new(files)));
        }
        let (_, _, id, files) = c
            .files
            .as_ref()
            .filter(|(r, d, _, _)| *r == root && *d == dir)
            .ok_or("stale_page")?;
        paging.slice(*id, files)
    })
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Catalog {
    pub source: String,
    pub format: String,
    pub text: String,
}
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Analysis {
    files_generation: Option<u64>,
    symbolic_dir: String,
    documents: Vec<Catalog>,
}
#[derive(Serialize, Clone)]
struct Source {
    id: usize,
    source: String,
    rule: String,
    line: usize,
    warning: Option<String>,
    matches: usize,
    logical_bytes: u64,
}
struct AnalysisResult {
    rows: Vec<Candidate>,
    sources: Vec<Source>,
    logical_bytes: u64,
    bytes: usize,
    skipped: usize,
}
#[derive(Serialize)]
pub struct Candidates {
    page: Batch<Candidate>,
    sources: Vec<Source>,
    logical_bytes: u64,
    skipped_rules: usize,
}

fn analyze(input: Analysis, files: &[FileItem]) -> Result<AnalysisResult, String> {
    use diskdrift::rules::{Format, RuleSet};
    if input.documents.len() > 16
        || input.documents.iter().any(|d| d.source.len() > 1024)
        || input.documents.iter().map(|d| d.text.len()).sum::<usize>() > 8 << 20
        || input.symbolic_dir.len() > 32768
    {
        return Err("rule_budget".into());
    }
    let mut rules = RuleSet::default();
    let mut skipped = 0;
    for doc in input.documents {
        let format = match doc.format.as_str() {
            "winapp2" => Format::Winapp2,
            "cleanerml" => Format::CleanerMl,
            _ => return Err("unsupported_format".into()),
        };
        skipped += rules.import(format, &doc.source, &doc.text).skipped.len();
    }
    // Symbolic observations are labels only. Never open a path derived from a rule.
    let prefix = input.symbolic_dir.replace('\\', "/").to_ascii_lowercase();
    let matcher = rules.matcher(|key| {
        prefix == key || prefix.strip_prefix(key).is_some_and(|s| s.starts_with('/'))
    });
    let dir = matcher
        .directory(&prefix)
        .ok_or("invalid_symbolic_directory")?;
    let rows = classify(files, &dir)?;
    let mut bytes = rows.capacity() * size_of::<Candidate>();
    let mut groups = std::collections::BTreeMap::new();
    let mut logical_bytes = 0u64;
    for row in &rows {
        logical_bytes = logical_bytes.saturating_add(row.logical_bytes);
        bytes += row.name.capacity() + row.rules.capacity() * size_of::<usize>();
        for &id in &row.rules {
            let (count, total) = groups.entry(id).or_insert((0usize, 0u64));
            *count += 1;
            *total = total.saturating_add(row.logical_bytes);
        }
    }
    let mut sources = Vec::with_capacity(groups.len());
    for (id, (matches, logical_bytes)) in groups {
        let e = rules.evidence(id).ok_or("unknown_rule")?;
        bytes += size_of::<Source>()
            + e.source.len()
            + e.name.len()
            + e.warning.as_ref().map_or(0, String::len);
        if bytes > 96 << 20 {
            return Err("candidate_budget".into());
        }
        sources.push(Source {
            id,
            source: e.source.clone(),
            rule: e.name.clone(),
            line: e.line,
            warning: e.warning.clone(),
            matches,
            logical_bytes,
        });
    }
    Ok(AnalysisResult {
        rows,
        sources,
        logical_bytes,
        bytes,
        skipped,
    })
}

#[tauri::command(async)]
pub fn cleanup_candidates_page(
    queries: State<'_, Arc<Queries>>,
    root: String,
    dir: String,
    paging: Paging,
    analysis: Option<Analysis>,
) -> Result<Candidates, String> {
    let loaded = if let Some(input) = analysis {
        if paging.generation.is_some() {
            return Err("stale_page".into());
        }
        paging.page(0)?;
        let (path, shared, observed) = queries.access(|c| {
            let path = checked_directory(c.store()?, &root, &dir)?;
            let shared = input
                .files_generation
                .map(|generation| {
                    c.files
                        .as_ref()
                        .filter(|(r, d, id, _)| *r == root && *d == dir && *id == generation)
                        .map(|(_, _, _, items)| Arc::clone(items))
                        .ok_or("stale_page")
                })
                .transpose()?;
            Ok((path, shared, c.version()))
        })?;
        let files = match shared {
            Some(items) => items,
            None => Arc::new(live_files(&path)?),
        };
        Some((analyze(input, &files)?, observed))
    } else if paging.generation.is_none() {
        return Err("missing_rules".into());
    } else {
        None
    };
    queries.access(|c| {
        checked_directory(c.store()?, &root, &dir)?;
        if let Some((result, observed)) = loaded {
            if c.version() != observed {
                return Err("stale_page".into());
            }
            c.hit_bytes = result.bytes;
            c.hits = Some((root.clone(), dir.clone(), c.next(), result));
        }
        let (_, _, id, hits) = c
            .hits
            .as_ref()
            .filter(|(r, d, _, _)| *r == root && *d == dir)
            .ok_or("stale_page")?;
        let page = paging.slice(*id, &hits.rows)?;
        let ids: std::collections::BTreeSet<_> = page
            .items
            .iter()
            .flat_map(|c| c.rules.iter().copied())
            .collect();
        let sources = ids
            .into_iter()
            .filter_map(|id| {
                hits.sources
                    .binary_search_by_key(&id, |s| s.id)
                    .ok()
                    .map(|i| hits.sources[i].clone())
            })
            .collect();
        Ok(Candidates {
            page,
            sources,
            logical_bytes: hits.logical_bytes,
            skipped_rules: hits.skipped,
        })
    })
}
