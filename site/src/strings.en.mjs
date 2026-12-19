// The English page. {{name}} is filled in by build.mjs (release details,
// links); HTML is allowed.

export default {
  meta_title: 'DiskDrift: see what got big on your disk, and when',
  meta_description:
    'A free, open-source Windows app that records folder sizes every day and shows which folder grew, since when, and when the drive will be full. Nothing leaves your computer.',
  skip: 'Skip to the content',

  nav_label: 'On this page',
  nav_shows: 'What it shows',
  nav_how: 'How it works',
  nav_cli: 'Command line',
  nav_faq: 'Questions',
  nav_download: 'Download',

  hero_title: 'See what got big, <br>and when.',
  hero_lede:
    'Disk analyzers show what is big right now. DiskDrift records the size of every folder, day after day, so when a drive fills up you can see which folder grew and when it started.',
  hero_download: 'Download for Windows',
  hero_source: 'Read the source on GitHub',
  hero_note: 'Version {{version}}, {{installerSize}}, for 64-bit Windows. Free and open source.',
  hero_caption:
    'This is the app’s overview page, running on sample data. Try 24 hours, 7 days and 30 days.',

  shot_open: 'Open it at full size',

  film_title: 'The <span>45-second</span> version',
  film_text:
    'A short film of the app on sample data: a disk fills up, and DiskDrift shows which folder grew, since when, what takes the room now, and when the drive will be full.',
  film_play: 'Play the film',
  film_label: 'DiskDrift in 45 seconds: a short film of the app on sample data',
  film_fallback: 'Download the film (MP4)',

  since_title: 'Since when?',
  since_text:
    'Open any folder to see its size at every snapshot. In this sample, Docker crept along near 21 GB, then started climbing a week ago. The table under the chart goes one level down: the <span class="mono">wsl</span> folder accounts for almost all of it.',
  since_caption: 'The drill-down page, with sample data.',
  since_alt:
    'DiskDrift’s drill-down page for the folder C:\\Users\\you\\AppData\\Local\\Docker. Headline: up 18.6 GB in the past 30 days. A bar for each snapshot rises from 20.3 GB to 35.7 GB, and a table shows the subfolder wsl grew by 18.5 GB.',

  space_title: 'What is taking the room now?',
  space_text:
    'The Space page lays a folder out as a treemap and tints each tile by how much it changed in the last 7 or 30 days, so something both large and growing is hard to miss. Click a tile to go inside. Right-click it to open it in File Explorer or, after a confirmation, move it to the Recycle Bin.',
  space_caption: 'The space usage page, with sample data.',
  space_alt:
    'DiskDrift’s space usage page for AppData\\Local. Headline: Docker takes up 50%. A treemap where the Docker tile is 35.7 GB and up 14.2 GB in 7 days, next to smaller tiles for Temp, Google, Microsoft, Packages, npm-cache and Programs.',

  full_title: 'When will the drive be full?',
  full_text:
    'Each snapshot also notes how much free space the drive has left. The Drives page draws that line, extends it at the recent rate, and tells you the day it runs out.',
  full_caption: 'The drives page, with sample data.',
  full_alt:
    'DiskDrift’s drives page. Headline: full in about 50 days. Free space on drive C fell from 108.3 GB to 63.7 GB in 30 days, and a dashed line carries the fall forward to zero.',

  how_title: 'One snapshot a day, taken for you',
  how_text:
    'A snapshot is a list of folder sizes at one moment, and everything DiskDrift shows comes from comparing two of them. With fast scans on, it reads the drive’s NTFS index instead of opening every folder, so a whole system drive takes seconds.',
  how_1_title: 'Choose what to track',
  how_1_text: 'Your user folder, a whole drive, or any other folder. The first run takes you through it in a few clicks.',
  how_2_title: 'Let Windows take the snapshots',
  how_2_text:
    'Windows Task Scheduler runs a snapshot at the time you pick, daily or weekly, and it exits when it is done. The app does not have to be open, and there is no background service.',
  how_3_title: 'Look when the disk feels tight',
  how_3_text:
    'Compare the last 24 hours, 7 days or 30 days, or any two snapshots, then go folder by folder until you reach the one that grew.',

  keep_title: 'It stays on your computer',
  keep_1: 'No account, no cloud, no telemetry.',
  keep_2: 'It reads names and sizes, never what is inside a file.',
  keep_3: 'The history is one SQLite file on your own disk.',
  keep_4:
    'Nothing is deleted on its own. Clean-up deletes junk for good only after you confirm it; anything else goes to the Recycle Bin, where it can be restored.',
  keep_5: 'It goes online for one thing, checking for a new version, and only if you allow it.',
  keep_6: 'The code is open under the MIT licence. <a href="{{repoUrl}}">Read it on GitHub</a>.',

  cli_title: 'The same answers in a terminal',
  cli_text:
    'DiskDrift is also a single <span class="mono">diskdrift.exe</span>. It reads and writes the same database as the desktop app, and every report can come out as JSON for scripts.',
  cli_download: 'Download the command-line tool',
  cli_docs: 'See all commands',
  cli_term_label: 'Output of two diskdrift commands on the sample data',

  faq_title: 'Before you install',
  faq_1_q: 'Is it free?',
  faq_1_a: 'Yes. DiskDrift is open source under the MIT licence. There is no paid version and no account.',
  faq_2_q: 'Why does Windows warn about the installer?',
  faq_2_a:
    'The installer is not code-signed, so Windows SmartScreen shows “Windows protected your PC”. Choose “More info”, then “Run anyway”. To check the download first, compare its SHA-256 with the <a href="{{installerShaUrl}}">.sha256 file</a> published next to it.',
  faq_3_q: 'Does it need administrator rights?',
  faq_3_a:
    'No. It installs for the current user only. Fast scans are the one exception: reading the NTFS index needs administrator permission, so Windows asks once when you turn them on. If you skip them, DiskDrift reads folder by folder instead.',
  faq_4_q: 'How much room does the history take?',
  faq_4_a:
    'That depends on the number of folders, not files. On a real home folder with about 320,000 folders and 286 GB, the first snapshot took about 79 MB and each later one about 5.5 MB. Old snapshots can be cleaned up by a rule you set, and DiskDrift lists what would go before anything is removed.',
  faq_5_q: 'Will it clean my disk for me?',
  faq_5_a:
    'It finds the junk and deletes it when you say so. After each snapshot it checks the temporary files and caches in your own profile, such as browser and npm caches, and shows how much could go and what grew this week. You choose the kinds and confirm, and they are deleted for good; files changed in the last day, files in use and an open browser\'s cache are left alone. Anything else stays your call: from the Space page you can move a file or folder to the Recycle Bin after a confirmation.',
  faq_6_q: 'Which versions of Windows?',
  faq_6_a:
    'It is built for 64-bit Windows. Windows 11 has everything it needs. Where Microsoft’s WebView2 runtime is missing, the installer fetches it.',
  faq_7_q: 'Does it run on macOS or Linux?',
  faq_7_a:
    'The desktop app is for Windows only. The command-line tool can be built from source on Linux, where it is tested for compatibility, but Windows is the supported platform.',
  faq_8_q: 'Which languages does it speak?',
  faq_8_a: 'English and Simplified Chinese, each with a light and a dark theme.',

  get_title: 'Get DiskDrift',
  get_app_title: 'Desktop app',
  get_app_text:
    'The installer sets it up for the current user. Later versions arrive inside the app, if you let it check for them.',
  get_app_button: 'Download the installer',
  get_cli_title: 'Command-line tool',
  get_cli_text:
    'A zip holding one <span class="mono">diskdrift.exe</span>. Unpack it anywhere and run it from PowerShell.',
  get_cli_button: 'Download the zip',
  get_smartscreen:
    'Windows SmartScreen warns about the installer because it is not code-signed: choose “More info”, then “Run anyway”.',
  get_version:
    'Version {{version}}, released on {{releaseDate}}. <a href="{{repoUrl}}/releases">Release notes and earlier versions</a>',

  foot_label: 'Project links',
  foot_credit: 'Developed by Hakka and Claude (AI). MIT licence.',
  foot_manual: 'Manual',
  foot_changelog: 'Changelog',
  foot_issues: 'Report a problem',
  foot_licence: 'Licence',

  // Where the ink marks go on the screenshots, in the screenshots' own
  // pixels (1351 × 760): see build.mjs.
  ink: {
    space: { from: 45, to: 151, y: 417 },
    full: { x: 36, y: 222, w: 232, h: 52 },
  },
};
