// The page works without this file. With it:
//  - the overview at the top answers its three period buttons; its bars grow
//    from the axis and its big figure counts up by what each bar adds;
//  - blocks further down rise into place as they scroll into view, and each
//    ink mark is drawn over its screenshot;
//  - the two commands type themselves, and their output follows line by line;
//  - the short film starts from the disc on its poster.
// The movement itself is in styles.css; this file only says when. Someone
// whose system asks for less motion gets the buttons and none of the movement.

import { describe, formatSizeAs, growth, renderBody } from './overview.mjs';

const still = window.matchMedia('(prefers-reduced-motion: reduce)').matches;
const canWatch = 'IntersectionObserver' in window;

/** cubic-bezier(x1, y1, x2, y2) as a function of time, both from 0 to 1. */
function bezier(x1, y1, x2, y2) {
  const along = (a, b, t) => 3 * a * t * (1 - t) ** 2 + 3 * b * t * t * (1 - t) + t ** 3;
  return (x) => {
    if (x <= 0) return 0;
    if (x >= 1) return 1;
    let low = 0;
    let high = 1;
    let t = x;
    for (let i = 0; i < 24; i += 1) {
      const at = along(x1, x2, t);
      if (Math.abs(at - x) < 1e-4) break;
      if (at < x) low = t;
      else high = t;
      t = (low + high) / 2;
    }
    return along(y1, y2, t);
  };
}
const ease = bezier(0.2, 0.8, 0.2, 1); // --ease in styles.css

// ── the overview ──

function overview(app) {
  const lang = app.dataset.lang;
  const body = app.querySelector('[data-app-body]');
  const group = app.querySelector('.app-segmented');
  const status = document.querySelector('[data-app-status]');
  let period = group.querySelector('[aria-pressed="true"]').dataset.period;
  let shown = still ? growth(period).delta : 0; // the bytes the big figure shows now
  let frame = 0;
  let watcher = null;

  // The dark ground under the pressed button is one piece that slides.
  const placeThumb = () => {
    const pressed = group.querySelector('[aria-pressed="true"]');
    group.style.setProperty('--thumb-x', `${pressed.offsetLeft}px`);
    group.style.setProperty('--thumb-w', `${pressed.offsetWidth}px`);
  };
  placeThumb();
  group.classList.add('has-thumb');
  if ('ResizeObserver' in window) new ResizeObserver(placeThumb).observe(group);

  /** When the bars start, how far apart, and how long each takes (milliseconds). */
  const pace = (start, step, bar) => {
    app.style.setProperty('--start', `${start}ms`);
    app.style.setProperty('--step', `${step}ms`);
    app.style.setProperty('--bar', `${bar}ms`);
  };

  /** Count the figure to `target`; `bytesAt(elapsed)` says what it shows on the way. */
  const count = (target, bytesAt, duration) => {
    cancelAnimationFrame(frame);
    const figure = body.querySelector('[data-count]');
    // A screen reader gets the figure it ends on, not the ones in between.
    figure.setAttribute('aria-hidden', 'true');
    figure.insertAdjacentHTML('afterend', `<span class="sr-only">${target.label}</span>`);
    const began = performance.now();
    const tick = (now) => {
      const elapsed = now - began;
      if (elapsed >= duration) {
        shown = target.delta;
        figure.textContent = target.label;
        figure.removeAttribute('aria-hidden');
        figure.nextElementSibling.remove();
        return;
      }
      shown = bytesAt(elapsed);
      figure.textContent = formatSizeAs(shown, target.delta);
      frame = requestAnimationFrame(tick);
    };
    tick(began);
  };

  /** The first time the chart is seen: the period plays out, one snapshot after another. */
  const play = () => {
    if (app.classList.contains('is-live')) return;
    const start = 80;
    const step = 110;
    const bar = 700;
    const target = growth(period);
    // What the period gained before the first bar that is drawn.
    const before = target.delta - target.bars.reduce((sum, delta) => sum + delta, 0);
    pace(start, step, bar);
    app.classList.add('is-live', 'is-first');
    count(
      target,
      (elapsed) => before + target.bars.reduce((sum, delta, i) => sum + delta * ease((elapsed - start - i * step) / bar), 0),
      start + (target.bars.length - 1) * step + bar,
    );
  };

  if (still || !canWatch) {
    app.classList.add('is-live');
  } else {
    watcher = new IntersectionObserver(
      (entries) => {
        if (!entries.some((entry) => entry.isIntersecting)) return;
        watcher.disconnect();
        // On a tall screen the chart is in view at once: let the window arrive first.
        setTimeout(play, Math.max(0, 900 - performance.now()));
      },
      { threshold: 0.6 },
    );
    watcher.observe(body.querySelector('.app-chart'));
  }

  app.addEventListener('click', (event) => {
    const button = event.target.closest('button[data-period]');
    if (!button || button.getAttribute('aria-pressed') === 'true') return;
    for (const other of group.querySelectorAll('button[data-period]')) {
      other.setAttribute('aria-pressed', String(other === button));
    }
    placeThumb();
    period = button.dataset.period;
    const target = growth(period);
    const from = shown;

    if (watcher) watcher.disconnect();
    cancelAnimationFrame(frame);
    pace(0, 32, 480);
    app.classList.remove('is-first');
    app.classList.add('is-live');
    body.innerHTML = renderBody(lang, period);
    if (status) status.textContent = describe(lang, period);

    if (still) shown = target.delta;
    else count(target, (elapsed) => from + (target.delta - from) * ease(elapsed / 520), 520);
  });
}

// ── arriving on scroll ──

/** When each block started to arrive, so an ink mark can wait for its screenshot. */
const arrived = new WeakMap();

function reveals() {
  const blocks = document.querySelectorAll('[data-reveal]');
  if (!canWatch) {
    for (const block of blocks) block.classList.add('is-in');
    return;
  }
  const watcher = new IntersectionObserver(
    (entries) => {
      let together = 0;
      for (const entry of entries) {
        // A page opened part-way down: what is already above the screen does not wait.
        const passed = entry.boundingClientRect.bottom <= 0;
        if (!entry.isIntersecting && !passed) continue;
        if (entry.isIntersecting) {
          const wait = Math.min(together, 5) * 90;
          entry.target.style.setProperty('--wait', `${wait}ms`);
          arrived.set(entry.target, performance.now() + wait);
          together += 1;
        }
        entry.target.classList.add('is-in');
        watcher.unobserve(entry.target);
      }
    },
    { rootMargin: '0px 0px -8% 0px' },
  );
  for (const block of blocks) watcher.observe(block);
}

function inkMarks() {
  const marks = document.querySelectorAll('.ink');
  if (!canWatch) {
    for (const mark of marks) mark.classList.add('is-drawn');
    return;
  }
  const watcher = new IntersectionObserver(
    (entries) => {
      for (const entry of entries) {
        if (!entry.isIntersecting) continue;
        const mark = entry.target;
        watcher.unobserve(mark);
        // The pen waits until the screenshot under it has come to rest.
        const since = performance.now() - (arrived.get(mark.closest('[data-reveal]')) ?? -Infinity);
        setTimeout(() => mark.classList.add('is-drawn'), still ? 0 : Math.max(0, 800 - since));
      }
    },
    { threshold: 0.55 },
  );
  for (const mark of marks) watcher.observe(mark);
}

// ── the short film ──

/** The page's own play mark starts the film; from then on the browser's controls are there. */
function film(frame) {
  const video = frame.querySelector('video');
  const button = frame.querySelector('.film-play');
  const started = () => {
    video.controls = true;
    button.hidden = true;
  };
  video.addEventListener('play', started);
  button.addEventListener('click', () => {
    started();
    video.focus();
    // If it cannot start by itself, the controls are showing now.
    video.play().catch(() => {});
  });
  video.controls = false;
  button.hidden = false;
}

// ── the commands type themselves ──

function terminal(term) {
  if (still || !canWatch) return;
  const code = term.querySelector('code');
  // No tag in the listing runs over a line end, so each line can be wrapped as it is.
  code.innerHTML = code.innerHTML
    .split('\n')
    .map((line) => `<span class="term-line">${line}</span>`)
    .join('\n');

  // One clock for the whole listing: when each line shows, and when each command is typed.
  let at = 150;
  let last = null;
  for (const line of code.querySelectorAll('.term-line')) {
    line.style.setProperty('--at', `${at}ms`);
    const command = line.querySelector('b');
    if (command) {
      const letters = command.textContent.length;
      const typing = Math.min(1000, letters * 22);
      command.classList.add('term-cmd');
      command.innerHTML = `<span class="term-typed">${command.innerHTML}</span><span class="term-caret"></span>`;
      command.style.setProperty('--n', letters);
      command.style.setProperty('--type', `${typing}ms`);
      command.style.setProperty('--from', `${at + 320}ms`);
      at += 320 + typing + 340;
    } else if (line.textContent.trim()) {
      at += 28;
    }
    last = line;
  }
  term.classList.add('is-armed');

  const watcher = new IntersectionObserver(
    (entries) => {
      if (!entries.some((entry) => entry.isIntersecting)) return;
      watcher.disconnect();
      term.classList.add('is-typing');
      last.addEventListener('animationend', () => term.classList.remove('is-armed', 'is-typing'), { once: true });
    },
    { threshold: 0.3 },
  );
  watcher.observe(term);
}

// ── start ──

try {
  const app = document.querySelector('[data-app]');
  if (app) overview(app);
  reveals();
  inkMarks();
  const term = document.querySelector('[data-term]');
  if (term) terminal(term);
  const reel = document.querySelector('[data-film]');
  if (reel) film(reel);
  // The page stops waiting for this file after a few seconds (see index.html).
  window.ddReady = true;
} catch (error) {
  // Nothing may stay hidden because of a fault here.
  document.documentElement.classList.remove('js');
  console.error(error);
}
