# Snapshot index and desktop queries

The Tauri command registry is in [main.rs](../desktop/src/main.rs).
[ipc.rs](../desktop/src/ipc.rs) owns query state and the new read-only
commands. Existing commands keep their argument names and response shapes.
The frontend does not need to opt into the new commands.

## Calling the queries

Tauri arguments use camelCase. Results use snake_case. For paged queries,
start with `paging: {}`. A batch contains `items, total, generation, next`.
Use the returned generation and next offset for the next request, with the
same scope. Stop at a null next. The default limit is 100 and valid limits
are 1 through 500. Restart from the beginning on `stale_page`. Generations are
process-local. A database change, eviction or another query replacing the
same view can invalidate them.

| Command | Arguments | Result |
| --- | --- | --- |
| space_summary | root?, dir?, windowDays | Latest snapshot, generation, child count, up to 14 large tiles across directories and direct files, and separate residual byte totals |
| directory_children_page | root?, dir?, windowDays, paging | Batch of immediate subdirectories in the same order as the space page |
| directory_files_page | root, dir, paging | Batch of current direct regular files, descending by logical size then ascending by name |
| cleanup_candidates_page | root, dir, paging, analysis? | Candidate batch in page, evidence sources used on this page, distinct logical bytes and skipped rule count |
| snapshot_history_page | root, paging | One forward cursor, newest snapshot ID first. Continue at the exact next offset |

The first two commands return null when no snapshot exists. Their scope
uses the existing space page's defaults. Direct file tiles are optional.
When direct_summary_available is false the entire direct file total remains
in other_direct_file_bytes. A live listing can differ from a snapshot and
never rewrites it. Only the latest tracked directories are eligible for live
reads. Reparse points and the app's data directory are excluded.

On the first cleanup request, pass an analysis object like

~~~json
{
  "symbolicDir": "%AppData%/Demo/Logs",
  "documents": [
    {
      "source": "sample",
      "format": "winapp2",
      "text": "[Demo]\nDetectFile=%AppData%/Demo\nFileKey1=%AppData%/Demo/Logs|*.log"
    }
  ]
}
~~~

The other supported format is cleanerml. Optionally include filesGeneration
from a directory_files_page result for this root and directory to reuse the
same listing. Omit analysis on continuation. The caller supplies the symbolic
label for recognition. Only its prefixes count as observations. A label
cannot authorize a read, prove what application created a file, or establish
that it is safe to remove. No rule is executed and nothing is deleted.
Multiple rules can match one file, so per-rule totals may overlap. Logical
bytes are not an estimate of reclaimable disk space.

## Cost and lifecycle

The core Page view borrows a slice in constant time. A warm summary copies
a bounded number of tiles. Pages copy only the requested items and their
associated strings and evidence. Full legacy responses still scale with
output size. Cold queries also pay for SQL, sorting, enumeration or matching.
History uses a count on the first page and an indexed ID range afterwards.
The database observer checks SQLite data_version for commits by other
connections, including the scheduler and CLI.

The desktop retains one space view, one direct summary index, a live
listing and one analysis result. It budgets their estimated retained
capacities together at 256 MiB and evicts detail first. Oversized results
may not survive for another page. Temporary scan buffers, active responses,
the SQLite page cache and allocator overhead are outside that estimate.
Direct summaries can use up to an estimated 96 MiB of that budget.
Memory is allocated as directories are indexed.
They hold up to 16 non-empty files per directory from a committed manual scan.
A successful incremental scan replaces only affected directories when its
base snapshot matches the cached generation. If the delta itself exceeds
the allowance, the old generation is discarded to avoid stale names.
Hiding the window drops the space page, live listings, rule matches and
history cursor. It keeps the direct summaries and their SQLite observer so
the app can reuse file tiles on return and detect commits made while hidden.
Manual scans finishing in the tray can update those summaries. Exiting the
process releases them. After a restart or eviction, request a live listing
if a summary is unavailable.

Large independent MFT blocks, grouped file reductions, sorts and recognition
work use a shared pool with at most eight workers under normal conditions.
Small inputs run sequentially. Multiple roots on one drive share an MFT
layout. Snapshot writes use one transaction per snapshot and only reuse
streamed path IDs after verifying the exact path.

## Recovery and privacy

Schema v6 adds indexed parent keys to directory paths and optional NTFS
checkpoints. Existing snapshots keep their original file samples. Back up
the data directory before upgrading if you need an older binary. The stored
parent key selects candidates only. The path and direct relationship are
checked before returning a row. Schema v7 adds the files that were open at
a checkpoint (references, a journal position and a time, no names) and when the volume index was
last read in full.

The optional desktop helper uses protocol 4 for journal hints and responses.
Older helpers can still provide full indexes. To enable incremental reads,
choose **Settings → Fast scan → Allow again** and approve the Windows prompt.
This also replaces preview helpers: protocol 2 misread the USN reason and
protocol 3 did not tell which files are open. Their checkpoints require a
fresh full index once.
Past snapshots are preserved. A new scan cannot repair old history.
The CLI can use the journal when it already has volume access. Forced walks
skip the journal. There is no elevation prompt in the query path and no
attempt to enable, resize or reset a journal.

The journal invalidates directories. Its records carry no file sizes.
Only identifiers, reason flags, attributes and times leave the journal
reader.
The database stores directory references and a checkpoint in the same
transaction as the snapshot. A full read records its starting watermark.
An unchanged root copies the previous snapshot in SQLite. Otherwise the
scanner re-reads affected directories, updates ancestors and verifies
whether the existing largest-file samples are sufficient. A new snapshot
still needs its own directory rows. Incremental I/O does not make a
complete snapshot write constant time.

**Files kept open.** NTFS logs each kind of change once per opening of a
file. A program that keeps a log or a database open and goes on writing
leaves one record, and the next when it closes the file. A folder listing is
no help: it shows the size the file had when it was last closed. So:

- A checkpoint keeps the files in the root that were changed and not closed
  yet. A full read finds them in what the journal still holds, and later
  records keep the list up to date. Their folders are read again by every
  incremental scan, until the closing record.
- Sizes are asked of each file itself, not taken from the listing. This
  requests no access to the content and does not get in the way of the
  program using the file.
- The largest files on record are checked in every incremental scan. Disk
  images and databases stay open longer than the journal remembers.
- An incremental scan takes up from a full read at most 24 hours old. What
  could still be missed is the growth of a file that is not among the
  largest on record and was opened before the journal's oldest record at the
  first checkpoint. The next full read puts it right.

Gaps, changed identity, unsupported records, large journal ranges, hard
links, topology changes and unprovable rankings require a fresh index or
walk. A root that holds a file with two or more hard links never gets a
checkpoint, because the file can change under a name outside the root. The
DOS 8.3 alias Windows gives a long name is not a hard link. A drive with
multiple requested roots uses a shared full index. As with existing MFT
reads, concurrent changes are not an atomic view of the volume. No
deleted-file recovery or filesystem modification is involved.
