// page-check.mjs <index.html> <out.json> <screenshot.png>
// 1. Loads the page once, as a visitor would: uncaught errors, whether anything rendered, and a 1280x960 screenshot.
// 2. Behavioural check of a phone-style demo. Time and Math.random are frozen, so two replays of the same steps give
//    the same screen; every rule is "replay A must equal replay B". No model calls. Sound is muted.
// Needs Google Chrome (or BENCH_CHROME=/path/to/chrome) and playwright-core, which run.mjs installs in BENCH_TOOLS.
import fs from 'node:fs';
import { createRequire } from 'node:module';
import path from 'node:path';
import url from 'node:url';
const { chromium } = createRequire(path.join(process.env.BENCH_TOOLS, 'x.js'))('playwright-core');
const [file, out, shot] = process.argv.slice(2).map((p) => path.resolve(p));
const widths = [390, 1280];
const BTN = 'button, [role=button], a[href]';
const T0 = new Date('2026-12-27T10:00:00').getTime();

const init = () => {
  let s = 12345;
  Math.random = () => (s = (s * 1103515245 + 12345) & 0x7fffffff) / 0x7fffffff;
  window.__osc = 0;
  const C = window.AudioContext;
  if (!C) return;
  const t = () => performance.now() / 1000;
  Object.defineProperty(BaseAudioContext.prototype, 'currentTime', { get: t });
  for (const k of ['getByteFrequencyData', 'getByteTimeDomainData'])
    AnalyserNode.prototype[k] = (a) => a.fill(128);
  for (const k of ['getFloatFrequencyData', 'getFloatTimeDomainData'])
    AnalyserNode.prototype[k] = (a) => a.fill(0);
  const o = BaseAudioContext.prototype.createOscillator;
  BaseAudioContext.prototype.createOscillator = function () {
    window.__osc++;
    return o.call(this);
  };
};
// What the user can see: visible canvases, visible text, field values. Off-screen live regions are ignored.
const sigFn = () => {
  const vis = (e) => {
    const r = e.getBoundingClientRect(),
      c = getComputedStyle(e);
    return (
      r.width > 2 &&
      r.height > 2 &&
      c.visibility !== 'hidden' &&
      c.display !== 'none' &&
      c.opacity !== '0'
    );
  };
  const h = (t) => {
    let x = 5381;
    for (let i = 0; i < t.length; i++) x = ((x * 33) ^ t.charCodeAt(i)) >>> 0;
    return x.toString(36);
  };
  const parts = [];
  for (const c of document.querySelectorAll('canvas'))
    if (vis(c)) {
      try {
        parts.push(h(c.toDataURL()));
      } catch {
        parts.push('x');
      }
    }
  const w = document.createTreeWalker(document.body, NodeFilter.SHOW_TEXT);
  let txt = '';
  while (w.nextNode()) {
    const n = w.currentNode,
      p = n.parentElement;
    if (n.data.trim() && !/^(SCRIPT|STYLE)$/.test(p.tagName) && vis(p)) txt += n.data.trim() + '|';
  }
  for (const e of document.querySelectorAll('input,textarea'))
    if (vis(e)) txt += '[' + e.value + ']';
  return parts.join(',') + '#' + h(txt);
};

let browser;
const errors = new Map();
let live = 0,
  plays = 0;
const queue = [];
const CAP = 6;
async function play(...a) {
  if (live >= CAP) await new Promise((r) => queue.push(r));
  live++;
  plays++;
  try {
    return await play1(...a);
  } finally {
    live--;
    queue.shift()?.();
  }
}
async function play1(width, steps, end) {
  const ctx = await browser.newContext({
    viewport: { width, height: width < 600 ? 844 : 720 },
    serviceWorkers: 'block',
  });
  try {
    const page = await ctx.newPage();
    page.setDefaultTimeout(1500);
    page.setDefaultNavigationTimeout(20_000);
    page.on('pageerror', (e) => errors.set('exception: ' + e.message, width));
    page.on('console', (m) => {
      if (m.type() === 'error' && !/Failed to load resource|ERR_/.test(m.text()))
        errors.set('console: ' + m.text(), width);
    });
    page.on('dialog', (d) => d.accept());
    await ctx.route(/^https?:/, (r) => r.abort());
    await page.addInitScript(init);
    await page.clock.install({ time: T0 });
    await page.goto(url.pathToFileURL(file).href);
    await page.clock.pauseAt(T0 + 10000);
    await page.clock.runFor(200);
    const btn = (i) => page.locator(BTN).nth(i);
    for (const s of steps) {
      if (s.wait) {
        await page.clock.runFor(s.wait);
        continue;
      }
      if (s.blur) await page.evaluate(() => document.activeElement?.blur());
      else if (s.key) await page.keyboard.press(s.key);
      else if ('click' in s) await btn(s.click).click();
      else if ('focus' in s) {
        await btn(s.focus).focus();
        if (!(await btn(s.focus).evaluate((e) => e === document.activeElement))) return null;
      } else if (s.fill)
        await page.locator('textarea:visible, input:visible').last().pressSequentially(s.fill);
      await page.clock.runFor(120);
    }
    return await end(page);
  } finally {
    await ctx.close();
  }
}
const sample =
  (n = 9, gap = 125) =>
  (page) =>
    page.evaluate(
      async ([src, n, gap]) => {
        const f = eval('(' + src + ')'),
          r = [];
        for (let i = 0; i < n; i++) {
          r.push(f());
          if (i < n - 1) await window.__pwClock.controller.runFor(gap);
        }
        return r;
      },
      [sigFn.toString(), n, gap],
    );
// Blinking cursors make one state show several frames: equal if any frame is shared.
const same = (a, b) => !!a && !!b && a.some((x) => b.includes(x));
const uniq = (a) => new Set(a).size;
async function pool(items, fn, n = 12) {
  const res = [];
  let i = 0;
  await Promise.all(
    Array.from({ length: n }, async () => {
      while (i < items.length) {
        const k = i++;
        res[k] = await fn(items[k], k);
      }
    }),
  );
  return res;
}

async function check(width) {
  const W = (steps, end = sample()) => play(width, steps, end);
  const defects = [],
    notes = [],
    add = (rule, text, extra) => defects.push({ rule, width, text, ...extra });
  const buttons = (p) =>
    p.locator(BTN).evaluateAll((es) =>
      es
        .map((e, i) => {
          const r = e.getBoundingClientRect(),
            c = getComputedStyle(e);
          return {
            i,
            name: (e.getAttribute('aria-label') || e.innerText || e.id || '')
              .trim()
              .replace(/\s+/g, ' ')
              .slice(0, 60),
            text: (e.innerText || e.textContent || '').trim(),
            data: JSON.stringify(e.dataset) + e.id,
            ok:
              !e.disabled &&
              e.tagName !== 'A' &&
              r.width > 2 &&
              r.height > 2 &&
              c.visibility !== 'hidden',
          };
        })
        .filter((b) => b.ok),
    );
  const start = await W([]),
    bs = await W([], buttons),
    blur = { blur: 1 },
    E = { key: 'Enter' };
  const hasField = (p) =>
    p.locator('textarea:visible, input[type=text]:visible, input:not([type]):visible').count();
  const find = (re) =>
    bs.filter((b) => re.test(b.name + ' ' + b.data)).map((b) => [{ click: b.i }]);
  const menu = [];
  for (const post of [[], [E]])
    for (const pre of [[], [E]])
      for (let j = 0; j < 7; j++)
        menu.push([...pre, ...Array(j).fill({ key: 'ArrowDown' }), E, ...post]);

  // --- find modes by behaviour ---
  const starts = (bs2) => [
    [],
    [blur, E],
    [blur, { key: 'Space' }],
    ...bs2.filter((b) => /старт|начать|start|play/i.test(b.name)).map((b) => [{ click: b.i }]),
    [blur, { key: 'ArrowRight' }],
  ];
  async function asSnake(route) {
    for (const st of starts(await W(route, buttons))) {
      const go = [...route, ...st];
      const r = await W(go, async (p) => {
        const f = await sample(9, 150)(p);
        return { f, osc: await p.evaluate(() => window.__osc) };
      });
      if (uniq(r.f) < 4 || r.osc > 7) continue;
      const base = await W([...go, blur, { wait: 200 }]);
      for (const k of ['ArrowDown', 'ArrowUp']) {
        const t = await W([...go, blur, { key: k }, { wait: 80 }], sample(9));
        if (!same(base.slice(4), t.slice(4))) return { route, start: st };
      }
    }
  }
  async function asSms(route) {
    if (await W(route, hasField)) return { route, type: [{ fill: 'ab' }], field: true };
    const two = (await W(route, buttons)).find((b) => /^2/.test(b.text)),
      base = await W([...route, { wait: 2000 }]);
    if (!two) return;
    const c = { click: two.i },
      one = await W([...route, c, { wait: 2000 }]),
      del = await W([...route, c, c, { key: 'Backspace' }, { wait: 2000 }]);
    if (!same(base, one) && same(base, del) && !same(base, start))
      return { route, type: [c, { wait: 1500 }, c] };
  }
  async function first(cands, fn) {
    for (let i = 0; i < cands.length; i += 12) {
      const r = await pool(cands.slice(i, i + 12), (c) => fn(c).catch(() => null));
      const k = r.find(Boolean);
      if (k) return k;
    }
  }
  const snake = await first([...find(/snake|змей/i), ...menu], asSnake);
  const sms = await first([...find(/sms|message|сообщ|compose/i), ...menu], asSms);
  if (!snake) notes.push('snake mode not found');
  if (!sms) notes.push('sms mode not found');
  const modes = { start: { route: [] }, ...(snake && { snake }), ...(sms && { sms }) };

  // --- rule: Enter on a focused control must do what clicking that control does ---
  for (const [name, m] of Object.entries(modes)) {
    const list = await W(m.route, buttons),
      bad = [];
    await pool(list, async (b) => {
      const x = [...m.route, { focus: b.i }, E],
        y = [...m.route, { wait: 120 }, { click: b.i }];
      const once = async () => {
        const [a, c] = [await W(x).catch(() => null), await W(y).catch(() => null)];
        return a && c ? [a, c] : null;
      };
      const r = await once();
      if (!r || same(...r)) return;
      const r2 = await once();
      if (!r2 || same(...r2) || !same(r[0], r2[0]) || !same(r[1], r2[1])) return; // unstable screen, not evidence
      const g = await W([...m.route, blur, E]);
      bad.push({ name: b.name || b.text, hijack: same(g, r[0]) });
    });
    if (bad.length)
      add(
        'enter-focus',
        `On the ${name} screen, pressing Enter while a phone button has keyboard focus does not activate that button${bad.some((b) => b.hijack) ? '; the page-wide Enter action runs instead' : ''}. Affected: ${bad.map((b) => '"' + b.name + '"').join(', ')}.`,
        { screen: name, count: bad.length, of: list.length },
      );
  }

  if (snake && sms) {
    // Known way from mode M to mode N: a visible direct button, else Escape xE, Down xJ, Enter.
    const direct = (m) => m.route.length === 1 && 'click' in m.route[0];
    const homes = [
      [],
      [{ key: 'Escape' }],
      [{ key: 'Escape' }, { key: 'Escape' }],
      ...bs
        .filter((b) => /назад|меню|back|menu|^c\b/i.test(b.name + ' ' + b.text))
        .map((b) => [{ click: b.i }]),
    ];
    const ways = (N) =>
      direct(N)
        ? homes.map((h) => [blur, ...h, ...N.route])
        : [1, 2, 3, 0].flatMap((e) =>
            [0, 1, 2, 3, 4, 5, 6, -1, -2, -3, -4].flatMap((j) =>
              [[], [E]].flatMap((pre) =>
                [[], [E]].map((post) => [
                  blur,
                  ...Array(e).fill({ key: 'Escape' }),
                  ...pre,
                  ...Array(Math.abs(j)).fill({ key: j < 0 ? 'ArrowUp' : 'ArrowDown' }),
                  E,
                  ...post,
                ]),
              ),
            ),
          );
    const reach = async (from, N, goal) =>
      first(ways(N), async (w) =>
        same(goal, await W([...from, ...w, { wait: 2500 }]).catch(() => null)) ? w : null,
      );
    const settle = { wait: 2500 };
    const fresh = {
      snake: await W([...snake.route, settle]),
      sms: await W([...sms.route, settle]),
    };

    // --- rule: input acts only on the active mode ---
    for (const [mn, nn] of [
      ['sms', 'snake'],
      ['snake', 'sms'],
    ]) {
      const M = modes[mn],
        N = modes[nn],
        way = await reach(M.route, N, fresh[nn]);
      if (!way) {
        notes.push(`no return path ${mn}->${nn}; cross-mode input not checked`);
        continue;
      }
      const modeBtns = Object.values(modes).flatMap((m) => (direct(m) ? [m.route[0].click] : []));
      const inputs = [
        ...['Enter', 'Space', 'ArrowDown', 'ArrowLeft', 'p', 'r', '2'].map((k) => ({
          label: `key ${k}`,
          s: [blur, { key: k }],
        })),
        ...(await W(M.route, buttons))
          .filter((b) => !modeBtns.includes(b.i))
          .map((b) => ({ label: `click "${b.name || b.text}"`, s: [{ click: b.i }] })),
      ];
      const bad = [];
      await pool(inputs, async (q) => {
        const got = await W([...M.route, ...q.s, settle, ...way, settle]).catch(() => null);
        if (!got || same(got, fresh[nn])) return;
        if (!direct(N)) {
          // the key may have moved us inside the menu: look for any path that still shows an untouched N
          if (await reach([...M.route, ...q.s, settle], N, fresh[nn])) return;
          notes.push(`inconclusive: ${q.label} on ${mn}, then ${nn} not recognised`);
          return;
        }
        bad.push(q.label);
      });
      if (bad.length)
        add(
          'active-mode',
          `Input on the ${mn} screen changes the hidden ${nn} mode: ${bad.join(', ')}. Opening ${nn} afterwards shows a different state than without that input.`,
          { screen: mn, inputs: bad },
        );
    }

    // --- rule: leaving the game stops it ---
    const running = [...snake.route, ...snake.start, { wait: 450 }];
    const homeWay = [blur, { key: 'Escape' }];
    const away = (direct(sms) && (await reach(snake.route, sms, fresh.sms))) || homeWay,
      back = await reach([...snake.route, ...away], snake, fresh.snake);
    if (!back) notes.push('no way back into the game; leave-stops-game not checked');
    else {
      const at = async (w) =>
        (await W([...running, ...away, ...(w ? [{ wait: w }] : []), ...back], sample(1)))[0];
      const a = await at(0);
      if (same([a], start) && !same(start, fresh.snake))
        notes.push('return to the game not recognised; leave-stops-game not checked');
      else {
        // Offsets absorb blinking; two base waits so that a wrapping snake cannot land on the same cell in both.
        const stopped = async (base) =>
          (await pool([0, 125, 250, 375, 500, 625, 750, 875], (o) => at(base + o))).includes(a);
        if (!((await stopped(4300)) && (await stopped(5900))))
          add(
            'leave-stops-game',
            `After starting Snake and leaving to ${away !== homeWay ? 'SMS' : 'the menu'}, the hidden game keeps running: coming back after about 5 s shows a different game position than coming back at once.`,
            {},
          );
      }
    }
  }

  const states = {
    start: [],
    ...(snake && { snake: [...snake.route, ...snake.start, { wait: 450 }] }),
    ...(sms && { sms: [...sms.route, ...sms.type, { wait: 300 }] }),
  };
  return {
    width,
    states,
    modes: Object.fromEntries(
      Object.entries(modes).map(([k, v]) => [
        k,
        v.route.map((s) => s.key || `click#${s.click}`).join(' ') || '-',
      ]),
    ),
    defects,
    notes,
  };
}
async function layout(width, states) {
  // --- rule: no horizontal overflow ---
  const defects = [],
    add = (rule, text, extra) => defects.push({ rule, width, text, ...extra });
  for (const [name, steps] of Object.entries(states))
    await play(width, steps, async (p) => {
      const o = await p.evaluate((sel) => {
        const w = innerWidth,
          d = document.documentElement;
        return {
          page: d.scrollWidth - w,
          cut: [...document.querySelectorAll(sel + ',canvas')].filter((e) => {
            const r = e.getBoundingClientRect();
            return r.width > 2 && (r.right > w + 1 || r.left < -1);
          }).length,
        };
      }, BTN);
      if (o.page > 0 || o.cut)
        add(
          'overflow',
          `At ${width}px the ${name} screen overflows horizontally by ${Math.max(o.page, 0)}px (${o.cut} controls cut off).`,
          { screen: name },
        );
    });
  return defects;
}
/** A page that hangs or crashes is a result of the model, so it is reported like any other load error. */
async function load() {
  const load_errors = [];
  const visit = async () => {
    const page = await browser.newPage({
      viewport: { width: 960, height: 720 },
      deviceScaleFactor: 4 / 3,
    });
    page.on('pageerror', (e) => load_errors.push(e.message));
    await page.clock.install({ time: T0 });
    await page.goto(url.pathToFileURL(file).href);
    await page.waitForTimeout(2500);
    await page.screenshot({ path: shot });
    return page.evaluate(
      () =>
        document.body.innerText.trim().length + document.querySelectorAll('canvas,button').length >
        0,
    );
  };
  // evaluate() has no timeout of its own and never returns while a script blocks the page.
  let timer;
  const deadline = new Promise((_, reject) => {
    timer = setTimeout(() => reject(new Error('page did not respond within 60 s')), 60_000);
  });
  try {
    return { load_errors, rendered: await Promise.race([visit(), deadline]) };
  } catch (e) {
    return {
      load_errors: [...load_errors, `page check: ${e.message.split('\n')[0]}`],
      rendered: false,
    };
  } finally {
    clearTimeout(timer);
  }
}
browser = await chromium.launch({
  ...(process.env.BENCH_CHROME
    ? { executablePath: process.env.BENCH_CHROME }
    : { channel: 'chrome' }),
  args: ['--mute-audio'],
});
try {
  const result = await load();
  const save = (more) => fs.writeFileSync(out, JSON.stringify({ ...result, ...more }, null, 1));
  // Saved first: if the behavioural part fails, the load result still counts.
  save({ defects: null, notes: [], check_error: 'behaviour check did not finish' });
  if (!result.rendered) save({ defects: null, notes: [], check_error: 'page did not load' });
  else {
    const { states, defects, notes } = await check(Math.max(...widths));
    const overflow = (await Promise.all(widths.map((w) => layout(w, states)))).flat();
    const js = [...errors.keys()].map((text) => ({ rule: 'js-error', text }));
    save({ defects: [...defects, ...overflow, ...js], notes, check_error: null });
  }
} finally {
  await browser.close();
}
