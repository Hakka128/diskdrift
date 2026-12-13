# Release notes for the in-app updater

The release workflow builds `latest.json`, which the desktop app reads to
offer an update. Its `notes` are the version's section of `CHANGELOG.md`;
`notes_zh`, shown in the Chinese interface, is `zh-CN/<version>.md` when that
file exists. The update dialog shows the first five top-level list items, so
write each one as a short sentence for users.
