# The DiskDrift website

One page in English and one in Simplified Chinese, published at
<https://hakka128.github.io/diskdrift/> by GitHub Pages. Plain HTML, CSS and
a little JavaScript: no framework, nothing to install, and the page loads
nothing from other sites.

## Build and look at it

```console
node site/build.mjs
python -m http.server 4173 --directory site/dist
```

Then open <http://localhost:4173/> (English) or <http://localhost:4173/zh/>
(Chinese). The page uses a JavaScript module, so open it through a local
server like the one above; opened as a file it shows but its buttons do
nothing.

## What is where

| | |
|---|---|
| `src/index.html` | The page. `{{name}}` is filled in by the build. |
| `src/strings.en.mjs`, `src/strings.zh.mjs` | Every sentence on the page, per language. |
| `src/styles.css` | The styles. Colours and fonts are the desktop app's. |
| `src/overview.mjs` | The overview page at the top: the app's overview rebuilt on sample data, with the app's own wording and arithmetic (`desktop/ui/app.js`). The build uses it to write the 7-day view into the page; the page uses it to answer the period buttons. |
| `src/app.js` | The period buttons, and when things move: the bars growing and the big figure counting up, blocks arriving as they scroll into view, the ink marks, the commands typing themselves. How they move is in `src/styles.css` under "movement". |
| `src/assets/shots/` | Screenshots of the app on sample data, per language. |
| `src/assets/film/` | The 45-second film, per language, and its poster (the film's frame 50). |
| `release.json` | The release the page offers when you build it yourself. |
| `build.mjs` | Writes `site/dist` (not committed). |

## Movement

Each thing on the page moves once: blocks rise into place, figures grow from
their baseline, ink is drawn over a screenshot, and the dot of the mark
drifts off its ring. None of it is needed to read the page. Without
JavaScript everything is simply there, with "reduce motion" set in the
system nothing travels, and if `app.js` fails to load the page stops waiting
for it (the `js` class on `<html>` is taken away again).

A new block joins in with `data-reveal="rise"` in `src/index.html`.

## The release it points at

`.github/workflows/site.yml` builds and publishes the site when `site/`
changes on `main`, and again each time a release is published. A pull
request that touches `site/` is built too, but not published: the built
page is attached to its run. Each of these builds asks GitHub for the newest
release and takes the version, the file names and their sizes from it, so
the download buttons need no editing. `release.json`
is only what a build on your own computer uses; update it when you like.

## When the app changes

- **Wording or layout of the overview page**: bring `src/overview.mjs` and
  the `.app-…` rules in `src/styles.css` in line with `desktop/ui`.
- **New screenshots**: 1351 × 760 CSS pixels of the app's content area (the
  window without its sidebar), saved as WebP 2400 and 1200 pixels wide. The
  ink marks are placed in those 1351 × 760 pixels: the `ink` entry at the
  end of each strings file, and `INK_RISE` in `build.mjs`.
- **A new cut of the film** (new music, say): replace the two MP4 files in
  `src/assets/film/` (H.264 and AAC, with the index at the front of the
  file so it plays while it loads). If the opening changes too, make the
  posters again from a frame where the disc sits in its ring, and move the
  play mark to the disc's centre (`.film-play svg` in `src/styles.css`).
- **A new language**: add `src/strings.<lang>.mjs`, the language in `LANGS`
  in `build.mjs` and in `TEXT` in `src/overview.mjs`, and its screenshots.
