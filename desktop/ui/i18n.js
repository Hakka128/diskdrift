'use strict';

// The interface in Simplified Chinese or English.
//
// The Chinese wording is the key: the pages are written in Chinese, and
// `t('快照 #{id} 已保存', { id })` gives the English from EN when English is
// on. `{name}` marks where a value goes; an English entry may be a function
// of the values, for plurals. The text of index.html is translated the same
// way, node by node, by `applyStaticText`.

const I18N = {
  lang: 'zh', // 'zh' | 'en'
  statics: null, // [{ node, text } | { node, attr, text }]: index.html's own wording
};

const many = (n, one, other) => (Number(n) === 1 ? one : other);

/** English for the Chinese key (filled in below; missing keys stay Chinese). */
const EN = {};

/** The wording for `text` in the language on, with `{name}` values filled in. */
function t(text, params) {
  let out = text;
  if (I18N.lang === 'en' && Object.prototype.hasOwnProperty.call(EN, text)) {
    const entry = EN[text];
    out = typeof entry === 'function' ? entry(params || {}) : entry;
  }
  if (!params) return out;
  return out.replace(/\{(\w+)\}/g, (whole, name) => (name in params ? String(params[name]) : whole));
}

const HAS_CHINESE = /[　-〿一-鿿＀-￯]/;
const STATIC_ATTRS = ['aria-label', 'title', 'placeholder'];

/**
 * Put index.html's own wording into the language on. The first call notes
 * every Chinese text node and attribute as written; later calls translate
 * from those notes, so switching back and forth never compounds.
 */
function applyStaticText() {
  if (!I18N.statics) {
    I18N.statics = [];
    const walker = document.createTreeWalker(document.body, NodeFilter.SHOW_ELEMENT | NodeFilter.SHOW_TEXT);
    for (let node = walker.currentNode; node; node = walker.nextNode()) {
      if (node.nodeType === Node.TEXT_NODE) {
        if (HAS_CHINESE.test(node.nodeValue)) I18N.statics.push({ node, text: node.nodeValue });
        continue;
      }
      if (node.tagName === 'SCRIPT' || node.tagName === 'STYLE') continue;
      for (const attr of STATIC_ATTRS) {
        const value = node.getAttribute(attr);
        if (value && HAS_CHINESE.test(value)) I18N.statics.push({ node, attr, text: value });
      }
    }
  }
  for (const item of I18N.statics) {
    const [, lead, core, trail] = item.text.match(/^(\s*)([\s\S]*?)(\s*)$/);
    const text = lead + t(core) + trail;
    if (item.attr) item.node.setAttribute(item.attr, text);
    else item.node.nodeValue = text;
  }
  document.documentElement.lang = I18N.lang === 'en' ? 'en' : 'zh-CN';
}
