// Checks that every piece of the desktop interface has its English.
//
//   node desktop/scripts/check-i18n.mjs          (exit 1 on a problem)
//   node desktop/scripts/check-i18n.mjs --keys   (list the keys found)
//
// The pages are written in Chinese and `t('…')` looks the English up in EN
// (desktop/ui/i18n.js). This finds every Chinese string in the page scripts
// and every Chinese text and label in index.html, and fails when one has no
// English, when the two disagree on their {placeholders}, or when Chinese is
// built into a template string instead of going through t().

import fs from 'node:fs';
import path from 'node:path';
import vm from 'node:vm';
import { fileURLToPath } from 'node:url';

const ui = path.join(path.dirname(fileURLToPath(import.meta.url)), '..', 'ui');
const CHINESE = /[\u3000-\u303f\u4e00-\u9fff\uff00-\uffef]/;

// Written in both languages on purpose, or only ever shown in Chinese.
const BILINGUAL = new Set(['跟随系统 · Use the system language', '简体中文', '选择语言', '语言 · Language']);
const CHINESE_ONLY_TEMPLATES = ['${} 月 ${} 日', '${} 年 ${}'];

const { EN } = vm.runInNewContext(`${fs.readFileSync(path.join(ui, 'i18n.js'), 'utf8')}\n;({ EN })`, {
  document: {},
  Node: {},
  NodeFilter: {},
});

/** The string literals of a script: { kind, value, translated }. */
function strings(source) {
  const found = [];
  let i = 0;
  let last = ''; // the last significant character of code, to tell a regex from a division
  const regexCanStart = () => last === '' || '(,=:[!&|?{};+-*%<>~^'.includes(last);
  while (i < source.length) {
    const c = source[i];
    const next = source[i + 1];
    if (c === '/' && next === '/') {
      i = source.indexOf('\n', i);
      if (i < 0) break;
      continue;
    }
    if (c === '/' && next === '*') {
      i = source.indexOf('*/', i + 2) + 2;
      continue;
    }
    if (c === '/' && regexCanStart()) {
      let j = i + 1;
      let inClass = false;
      while (j < source.length) {
        if (source[j] === '\\') j += 2;
        else if (source[j] === '[') (inClass = true), j++;
        else if (source[j] === ']') (inClass = false), j++;
        else if (source[j] === '/' && !inClass) break;
        else j++;
      }
      i = j + 1;
      last = 'r';
      continue;
    }
    if (c === "'" || c === '"') {
      let j = i + 1;
      let value = '';
      while (source[j] !== c) {
        if (source[j] === '\\') {
          value += JSON.parse(`"${source.slice(j, j + 2).replace(/\\'/, "'")}"`);
          j += 2;
        } else value += source[j++];
      }
      const before = source.slice(Math.max(0, i - 40), i);
      found.push({ kind: 'quoted', value, translated: /\bt\(\s*$/.test(before) });
      i = j + 1;
      last = 's';
      continue;
    }
    if (c === '`') {
      // A template: its text parts; the ${…} parts are code, read recursively.
      let j = i + 1;
      let text = '';
      while (source[j] !== '`') {
        if (source[j] === '\\') {
          text += source.slice(j, j + 2);
          j += 2;
        } else if (source[j] === '$' && source[j + 1] === '{') {
          let depth = 1;
          let k = j + 2;
          while (depth) {
            if (source[k] === '{') depth++;
            else if (source[k] === '}') depth--;
            else if (source[k] === "'" || source[k] === '"' || source[k] === '`') {
              const quote = source[k];
              k++;
              while (source[k] !== quote) k += source[k] === '\\' ? 2 : 1;
            }
            k++;
          }
          const inner = source.slice(j + 2, k - 1);
          found.push(...strings(inner));
          text += "${}";
          j = k;
        } else text += source[j++];
      }
      found.push({ kind: 'template', value: text, translated: false });
      i = j + 1;
      last = 's';
      continue;
    }
    if (!/\s/.test(c)) last = c;
    i++;
  }
  return found;
}

/** The text nodes and labels of index.html that contain Chinese. */
function htmlTexts(html) {
  const texts = [];
  const body = html.replace(/<script[\s\S]*?<\/script>/g, '').replace(/<!--[\s\S]*?-->/g, '');
  for (const match of body.matchAll(/(?:aria-label|title|placeholder)="([^"]*)"/g)) {
    if (CHINESE.test(match[1])) texts.push(match[1]);
  }
  for (const part of body.replace(/<[^>]*>/g, '\n').split('\n')) {
    const text = part.trim();
    if (text && CHINESE.test(text)) texts.push(text.replace(/&amp;/g, '&'));
  }
  return texts;
}

const placeholders = (text) => [...text.matchAll(/\{(\w+)\}/g)].map((m) => m[1]).sort().join(',');

const problems = [];
const keys = new Map(); // key -> where
const add = (key, where) => keys.set(key, keys.get(key) || where);

for (const file of fs.readdirSync(ui).filter((f) => f.endsWith('.js') && f !== 'i18n.js')) {
  for (const s of strings(fs.readFileSync(path.join(ui, file), 'utf8'))) {
    if (!CHINESE.test(s.value) || BILINGUAL.has(s.value)) continue;
    if (s.kind === 'template') {
      if (!CHINESE_ONLY_TEMPLATES.includes(s.value)) problems.push(`${file}: Chinese in a template string: \`${s.value}\``);
      continue;
    }
    add(s.value, file);
  }
}
for (const text of htmlTexts(fs.readFileSync(path.join(ui, 'index.html'), 'utf8'))) {
  if (!BILINGUAL.has(text)) add(text, 'index.html');
}

if (process.argv.includes('--keys')) {
  for (const [key, where] of keys) console.log(`${where}\t${key}`);
  process.exit(0);
}

for (const [key, where] of keys) {
  if (!Object.prototype.hasOwnProperty.call(EN, key)) {
    problems.push(`${where}: no English for ${JSON.stringify(key)}`);
    continue;
  }
  const english = EN[key];
  if (typeof english === 'string') {
    if (placeholders(english) !== placeholders(key)) problems.push(`${where}: placeholders differ: ${JSON.stringify(key)}`);
    if (CHINESE.test(english)) problems.push(`${where}: the English is Chinese: ${JSON.stringify(key)}`);
  } else if (typeof english !== 'function') {
    problems.push(`${where}: English is neither text nor a function: ${JSON.stringify(key)}`);
  }
}
const unused = Object.keys(EN).filter((key) => !keys.has(key));
for (const key of unused) problems.push(`i18n.js: English that nothing uses: ${JSON.stringify(key)}`);

if (problems.length) {
  console.error(problems.join('\n'));
  console.error(`\n${problems.length} problem(s); ${keys.size} keys.`);
  process.exit(1);
}
console.log(`ok: ${keys.size} keys, each with its English.`);
