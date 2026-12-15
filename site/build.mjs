// Builds the website into site/dist: one page per language from
// src/index.html and src/strings.<lang>.mjs. Node only, nothing to install.
//
//   node site/build.mjs
//
// The download links and the version come from site/release.json. The
// deploy workflow sets DD_RELEASE_GH_JSON to the output of
//   gh release view --json tagName,publishedAt,assets
// so the published page always points at the newest release.

import { createHash } from 'node:crypto';
import { cp, mkdir, readFile, rm, writeFile } from 'node:fs/promises';
import { dirname, join } from 'node:path';
import { fileURLToPath } from 'node:url';

import { renderOverview } from './src/overview.mjs';

const here = dirname(fileURLToPath(import.meta.url));
const src = join(here, 'src');
const dist = join(here, 'dist');

const REPO = 'Hakka128/diskdrift';
const REPO_URL = `https://github.com/${REPO}`;
const SITE_URL = (process.env.DD_SITE_URL || 'https://hakka128.github.io/diskdrift/').replace(/\/?$/, '/');

const LANGS = {
  en: { htmlLang: 'en', dir: '', name: 'English', manual: `${REPO_URL}#readme` },
  zh: { htmlLang: 'zh-CN', dir: 'zh/', name: '简体中文', manual: `${REPO_URL}/blob/main/docs/README.zh-CN.md` },
};

// ── the release the page offers ──

/** "4.6 MB": binary units under the name Windows gives them, as the app does. */
function megabytes(bytes) {
  return `${(bytes / 1024 ** 2).toFixed(1)} MB`;
}

async function readRelease() {
  const fromGh = process.env.DD_RELEASE_GH_JSON;
  if (!fromGh) return JSON.parse(await readFile(join(here, 'release.json'), 'utf8'));

  const gh = JSON.parse(await readFile(fromGh, 'utf8'));
  const asset = (pattern, what) => {
    const found = gh.assets.find((a) => pattern.test(a.name));
    if (!found) throw new Error(`release ${gh.tagName} has no ${what}`);
    return { name: found.name, bytes: found.size };
  };
  return {
    version: gh.tagName.replace(/^v/, ''),
    date: gh.publishedAt.slice(0, 10),
    installer: asset(/^DiskDrift_.+_x64-setup\.exe$/, 'installer'),
    cli: asset(/^diskdrift-v.+-x86_64-pc-windows-msvc\.zip$/, 'command-line zip'),
  };
}

function releaseDate(iso, lang) {
  const [year, month, day] = iso.split('-').map(Number);
  if (lang === 'zh') return `${year} 年 ${month} 月 ${day} 日`;
  const months = ['January', 'February', 'March', 'April', 'May', 'June', 'July', 'August', 'September', 'October', 'November', 'December'];
  return `${day} ${months[month - 1]} ${year}`;
}

// ── ink marks over the screenshots (coordinates in the screenshots' pixels) ──

const round = (n) => Math.round(n * 10) / 10;

/** A stroke rising over the bars that started to climb (the same on both pages). */
const INK_RISE = 'M1000 227 C1078 224 1196 208 1306 176';

/** A slightly uneven underline. */
function inkUnderline({ from, to, y }) {
  const third = (to - from) / 3;
  return `M${from} ${y + 1} C${round(from + third)} ${y - 2} ${round(to - third)} ${y + 2} ${to} ${y - 1}`;
}

/** A loop drawn round a box by hand: it starts at the left and overshoots where it closes. */
function inkLoop({ x, y, w, h }) {
  const cx = x + w / 2;
  const cy = y + h / 2;
  const rx = w / 2 + 18;
  const ry = h / 2 + 9;
  const p = (ux, uy) => `${round(cx + ux * rx)} ${round(cy + uy * ry)}`;
  return (
    `M${p(-0.95, 0.16)}` +
    ` C${p(-1.04, -0.5)} ${p(-0.5, -1.02)} ${p(0.06, -0.98)}` +
    ` C${p(0.62, -0.95)} ${p(1.05, -0.5)} ${p(1.0, 0.06)}` +
    ` C${p(0.95, 0.64)} ${p(0.46, 1.03)} ${p(-0.08, 0.98)}` +
    ` C${p(-0.62, 0.93)} ${p(-1.07, 0.42)} ${p(-0.93, -0.2)}` +
    ` C${p(-0.89, -0.4)} ${p(-0.8, -0.56)} ${p(-0.66, -0.68)}`
  );
}

// ── the page ──

/** Fill every {{name}}; a value may itself hold {{names}}. An unknown name stops the build. */
function fill(template, values, where) {
  let text = template;
  for (let pass = 0; pass < 4; pass += 1) {
    const next = text.replace(/\{\{(\w+)\}\}/g, (_, key) => {
      if (!(key in values)) throw new Error(`${where}: nothing to put in {{${key}}}`);
      return values[key];
    });
    if (next === text) return text;
    text = next;
  }
  throw new Error(`${where}: {{names}} refer to each other in a circle`);
}

const hash = (text) => createHash('sha256').update(text).digest('hex').slice(0, 10);

async function build() {
  const release = await readRelease();
  const template = await readFile(join(src, 'index.html'), 'utf8');
  const css = await readFile(join(src, 'styles.css'), 'utf8');
  const overviewJs = await readFile(join(src, 'overview.mjs'), 'utf8');
  // app.js asks for overview.mjs by its content hash, so a browser never pairs
  // a new app.js with an overview.mjs it kept from before.
  const appJs = await readFile(join(src, 'app.js'), 'utf8');
  const js = appJs.replace("'./overview.mjs'", `'./overview.mjs?v=${hash(overviewJs)}'`);
  if (js === appJs) throw new Error("app.js: no import of './overview.mjs' to put the hash on");

  await rm(dist, { recursive: true, force: true });
  await mkdir(dist, { recursive: true });
  await cp(join(src, 'assets'), join(dist, 'assets'), { recursive: true });
  await writeFile(join(dist, 'styles.css'), css);
  await writeFile(join(dist, 'app.js'), js);
  await writeFile(join(dist, 'overview.mjs'), overviewJs);
  // GitHub Pages: serve the files as they are, no Jekyll.
  await writeFile(join(dist, '.nojekyll'), '');

  const download = `${REPO_URL}/releases/download/v${release.version}`;
  const sha = (name) => name.replace(/\.(exe|zip)$/, '.sha256');

  for (const [lang, info] of Object.entries(LANGS)) {
    const { ink, ...strings } = (await import(`./src/strings.${lang}.mjs`)).default;
    const other = lang === 'en' ? 'zh' : 'en';
    const base = info.dir ? '../' : '';
    const values = {
      ...strings,
      lang,
      htmlLang: info.htmlLang,
      base,
      homeHref: './',
      otherHref: `${base}${LANGS[other].dir}` || './',
      otherHtmlLang: LANGS[other].htmlLang,
      otherName: LANGS[other].name,
      siteUrl: SITE_URL,
      canonical: `${SITE_URL}${info.dir}`,
      repoUrl: REPO_URL,
      manualUrl: info.manual,
      version: release.version,
      releaseDate: releaseDate(release.date, lang),
      installerName: release.installer.name,
      installerSize: megabytes(release.installer.bytes),
      installerUrl: `${download}/${release.installer.name}`,
      installerShaUrl: `${download}/${sha(release.installer.name)}`,
      cliName: release.cli.name,
      cliSize: megabytes(release.cli.bytes),
      cliUrl: `${download}/${release.cli.name}`,
      cliShaUrl: `${download}/${sha(release.cli.name)}`,
      ink_since: INK_RISE,
      ink_space: inkUnderline(ink.space),
      ink_full: inkLoop(ink.full),
      overview: renderOverview(lang, '7d'),
      cssHash: hash(css),
      jsHash: hash(js),
      overviewHash: hash(overviewJs),
    };

    const unused = Object.keys(strings).filter((key) => !template.includes(`{{${key}}}`));
    if (unused.length) console.warn(`strings.${lang}.mjs: not used by the page: ${unused.join(', ')}`);

    const page = fill(template, values, `index.html (${lang})`);
    await mkdir(join(dist, info.dir), { recursive: true });
    await writeFile(join(dist, info.dir, 'index.html'), page);
    console.log(`${info.dir || ''}index.html  ${lang}  ${(page.length / 1024).toFixed(1)} KB`);
  }
  console.log(`DiskDrift ${release.version} (${release.date}) → ${dist}`);
}

await build();
