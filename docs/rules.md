# File rule recognition

DiskDrift can explain why a file name matches a published rule. A hit is
evidence for inspection. It says nothing about ownership, recoverability,
whether the file is in use, or how many bytes could be freed.

## Ownership

| Question | Owner |
| --- | --- |
| What does a rule say and which observed names match? | `rules` in the core library |
| Which files exist? | `scanner` owns the walk and NTFS readers, cancellation and scan warnings |
| Is a real path in scope? | The caller uses `pathutil` for component comparisons and the scanner's link and volume policy |
| What changed and how large is it? | `snapshot::service`, `storage`, `diff` and `inspect` keep their existing responsibilities |
| Which sources are trusted, which roots do they refer to, and what is shown? | A future caller, outside the parser. CLI and desktop retain their own presentation |
| May an item be moved? | The existing explicit desktop workflow in `desktop/src/recycle.rs` rechecks identity and protection. Rules have no execution API |

Snapshot retention applies only to DiskDrift's own history. No new schema,
file inventory, downloads, background tasks, settings or UI are needed.
The library accepts rule text in memory. It has no access to the filesystem,
environment, process list, registry, database or network.

## First slice

1. Import one Winapp2 INI document or one Windows CleanerML document into
   a `RuleSet`. Each section or option is atomic. Keep source, format, name,
   line and warning. Return diagnostics for skipped units, including unsupported
   conditions. A malformed XML document contributes no rules.
2. Build a borrowed matcher once per observation set. A caller supplies
   presence evidence for literal Winapp2 detection paths. Missing evidence
   never enables a rule. Index active targets by symbolic directory.
3. Ask about one observed regular file. Look up its directory and ancestors,
   checking only relevant masks. Report each matching rule once in import
   order. Preserve independent explanations when sources overlap. Do not
   sum bytes across matches, merge exclusions or pick a winning source.

## Contract and limits

The public entry points are [RuleSet::import](../src/rules/mod.rs),
[RuleSet::matcher and Matcher::matches](../src/rules/matcher.rs). The two
format readers are private. The caller chooses which documents to supply.
There is no automatic merge of catalogs or rule update mechanism.

- The Windows vocabulary is independent of the host OS. Symbolic roots are
  `%AppData%`, `%LocalAppData%`, `%LocalLowAppData%`, `%ProgramData%`,
  `%UserProfile%` (also `~`), `%ProgramFiles%`, `%CommonProgramFiles%`,
  `%Public%` and `%Temp%`. The caller maps observations into this namespace.
  Detection keys use forward slashes and ASCII lowercase. Non-ASCII letters
  compare exactly. Different root aliases can miss each other.
- A target needs at least one literal directory below the root. Each later
  component or file mask can contain one `*`, which cannot cross a separator.
  The index uses the longest literal directory prefix. Observations and
  detection paths must be literal. UNC, drive paths, parent traversal, streams
  and ambiguous components are rejected. This lexical check is not a security
  boundary for opening files.
- [Winapp2](../src/rules/winapp2.rs) accepts one or more literal `DetectFile`
  alternatives, `FileKey` masks separated by semicolons, optional `RECURSE`
  or `REMOVESELF` (descendant files only) and warning text. Registry directives,
  exclusions, unknown fields and unsupported masks invalidate the section.
- [CleanerML](../src/rules/cleanerml.rs) accepts Windows options, leading
  directory variables with literal or glob values, and the file portion of
  `delete` actions using `file`, `glob`, `walk.files` or `walk.all`. Other
  commands, unknown filters and regex conditions invalidate the option.
  Unsupported shared variables reject the document. Process hints do not
  affect name recognition. A hit may name a live session, credentials or a
  backup. No hit authorizes a move.
- A document is limited to 8 MiB and its source label to 1,024 bytes. XML
  parsing disables DTDs and limits nodes to 20,000. A document has a budget
  of 8,192 target expansions, including attempts in rejected options.

## Reproduce the import check

With local copies of [Winapp2 261121](https://github.com/MoscaDotTo/Winapp2/blob/f967330a5cf0e701954fb51726e85722d0d36487/Winapp2.ini)
and the [BleachBit 6.0.6 cleaners](https://github.com/bleachbit/bleachbit/tree/v6.0.6/cleaners),
run the example from the repository root in PowerShell. It reads only the
listed rule documents. The repository contains no upstream catalog.

```powershell
cargo run --example rules -- ./Winapp2.ini
$xml = (Get-ChildItem ./cleaners -Filter *.xml -File).FullName
cargo run --example rules -- @xml
cargo test --test rules
```

| Sample | Imported before detection |
| --- | ---: |
| Winapp2 | 2,030 of 4,068 sections |
| BleachBit, 108 XML documents | 90 options |
| Of those, vscode.xml | 4 of 4 options |
| Of those, claude.xml | 6 of 7 options |

These numbers measure syntax coverage. They cannot predict false positives,
installed applications or reclaimable bytes. The example counts the first
failure of a section, option or entire document. The 2,038 rejected INI
sections include 1,262 whose first failure was a registry directive. One
rejected XML document can account for many options, so the XML diagnostic
count cannot serve as an option count.

## Integration order

- First exercise both adapters with synthetic metadata and independent
  fixtures. Check malformed input, missing evidence, directory boundaries,
  source overlap and unsupported constraints. Measure import coverage against
  pinned upstream samples separately from matching accuracy.
- Later, if recognition is enabled, map trusted roots and observations in
  a caller. Reuse existing scan events or a bounded targeted scan. A snapshot
  keeps only aggregates and selected large files. It cannot establish that a
  small file is absent or that all bytes in a directory match a rule.
- Validate both scan methods and measure incremental reads, writes and peak
  memory before wiring a user-facing report. Treat mutable file identity,
  hard links, aliases and any future policy decisions outside the matcher.
