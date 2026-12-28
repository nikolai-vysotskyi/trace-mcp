import fs from 'node:fs';
import http from 'node:http';
import type { AddressInfo } from 'node:net';
import path from 'node:path';
import { afterEach, describe, expect, it } from 'vitest';
import { runCheck, toCompactCheck } from '../../src/tools/verification/checks.js';
import {
  WEB_LOAD_CHECK_NAME,
  webLoadCommand,
} from '../../src/tools/verification/web-load-check.js';
import { createTmpDir, removeTmpDir } from '../test-utils.js';

const dirs: string[] = [];
afterEach(() => {
  for (const dir of dirs.splice(0)) removeTmpDir(dir);
});

async function load(files: Record<string, string>, timeoutMs = 30_000) {
  const root = createTmpDir('trace-web-load-');
  dirs.push(root);
  for (const [rel, content] of Object.entries(files)) {
    fs.mkdirSync(path.dirname(path.join(root, rel)), { recursive: true });
    fs.writeFileSync(path.join(root, rel), content);
  }
  const pages = Object.keys(files).filter((f) => f.endsWith('.html'));
  return toCompactCheck(
    await runCheck(
      { name: WEB_LOAD_CHECK_NAME, command: webLoadCommand(pages, timeoutMs), timeoutMs },
      root,
    ),
  );
}

const page = (body: string, head = '') =>
  `<!doctype html>\n<html lang="en"><head><title>T</title>${head}</head>\n<body>${body}</body></html>\n`;
const app = (script: string, body = '<canvas id="lcd" width="84" height="48"></canvas>') =>
  load({ 'index.html': page(`${body}<script src="app.js"></script>`), 'app.js': script });
const PASS = { name: WEB_LOAD_CHECK_NAME, ok: true, exitCode: 0 };

describe('web-load: errors at load', () => {
  it('fails with the file, line and message of an uncaught error', async () => {
    const result = await app('const snake = { reset() {} };\n\nsnake.placeFood();\n');
    expect(result.ok).toBe(false);
    expect(result.failure).toBe(
      'app.js:3: uncaught TypeError when the page loads: snake.placeFood is not a function',
    );
  });

  it.each([
    ['temporal dead zone', 'draw(); let score = 0; function draw() { score++; }', 'before init'],
    ['missing element', "document.getElementById('nope').textContent = 'x';", 'of null'],
    ['undefined name', 'startGame();', 'startGame is not defined'],
    ['timer', 'setTimeout(() => { missing(); }, 500);', 'missing is not defined'],
    ['animation frame', 'requestAnimationFrame(() => missing());', 'missing is not defined'],
    ['load listener', "addEventListener('load', () => missing());", 'missing is not defined'],
    ['rejected promise', '(async () => { missing(); })();', 'missing is not defined'],
    ['NodeList is no array', "document.querySelectorAll('canvas').map((c) => c);", 'map is not'],
    [
      'after a layout read',
      'const c = document.querySelector("canvas"); c.width = c.clientWidth * 2; missing();',
      'missing is not defined',
    ],
  ])('fails on: %s', async (_name, script, message) => {
    const result = await app(script);
    expect(result.ok).toBe(false);
    expect(result.failure).toContain(message);
  });

  it('explains a canvas lookup that finds an SVG element with the same id', async () => {
    const result = await load({
      'index.html': page(
        '<svg><defs><linearGradient id="screen"></linearGradient></defs></svg><canvas id="screen"></canvas>' +
          '<script>document.getElementById("screen").getContext("2d");</script>',
      ),
    });
    expect(result.ok).toBe(false);
    expect(result.failure).toContain(
      'getContext is not a function: that element is not a <canvas>',
    );
  });

  it('runs a classic script before the elements below it exist', async () => {
    const script = "document.getElementById('late').click();";
    const files = (attr: string) => ({
      'index.html': page('<button id="late">x</button>', `<script src="app.js"${attr}></script>`),
      'app.js': script,
    });
    expect((await load(files(''))).failure).toContain('of null');
    expect(await load(files(' defer'))).toEqual(PASS);
  });

  it('links ES modules and reports a missing export', async () => {
    const html = page('<p>x</p>', '<script type="module" src="./js/main.js"></script>');
    const main = "import { start } from './game.js';\nstart();\n";
    expect(
      await load({
        'index.html': html,
        'js/main.js': main,
        'js/game.js': 'export const start = () => {};',
      }),
    ).toEqual(PASS);
    const bad = await load({
      'index.html': html,
      'js/main.js': main,
      'js/game.js': 'export const go = 1;',
    });
    expect(bad.failure).toContain("does not provide an export named 'start'");
  });

  it.each([
    ['attribute', '<body onload="init()">', ''],
    ['property', '<body>', 'document.body.onload = init;'],
  ])('runs the body onload %s as the window load handler', async (_name, tag, extra) => {
    const html = (code: string) =>
      page(`<script>const snake = {}; function init() { ${code} }\n${extra}</script>`).replace(
        '<body>',
        tag,
      );
    const bad = await load({ 'index.html': html('snake.placeFood();') });
    expect(bad.failure).toContain('snake.placeFood is not a function');
    expect(await load({ 'index.html': html('if (this !== window) missing();') })).toEqual(PASS);
  });

  it('gives inline scripts their line in the page', async () => {
    const result = await load({ 'index.html': page('\n<script>\n\nboom();\n</script>') });
    expect(result.failure).toContain('index.html:6: uncaught ReferenceError');
  });
});

describe('web-load: never fails a page it cannot judge', () => {
  it.each([
    ['unimplemented API', 'new IntersectionObserver(() => {}).observe(document.body);'],
    ['feature detection', "if (typeof AudioContext === 'undefined') throw new Error('no audio');"],
    ['unknown element member', 'document.body.animate([], 1).finished.then(() => {});'],
    ['made-up sizes', 'const g = []; g[document.body.clientWidth].x = 1;'],
    ['unknown selector', "document.querySelector('p:nth-of-type(2n)').remove();"],
    [
      'inline handler with its own scope',
      "document.body.setAttribute('onclick', 'title.x.y()'); document.body.click();",
    ],
    [
      'unmodelled setter',
      "document.querySelector('canvas').ariaLabel = 'x'; document.querySelector('[aria-label]').id;",
    ],
    ['unlisted browser class', 'new RTCPeerConnection();'],
  ])('passes with a note: %s', async (_name, script) => {
    const result = await app(script);
    expect(result.ok).toBe(true);
    expect(result.note).toMatch(/^not judged: /);
  });

  it('passes with a note when loading does not finish', async () => {
    const result = await load({ 'index.html': page('<script>for (;;) {}</script>') }, 2_000);
    expect(result.ok).toBe(true);
    expect(result.note).toContain('did not finish loading');
  });

  it('passes a page that uses the common DOM surface', async () => {
    const script = `
      const $ = (s) => document.querySelector(s);
      const eq = (a, b) => { if (JSON.stringify(a) !== JSON.stringify(b)) throw new TypeError(JSON.stringify(a) + ' != ' + JSON.stringify(b)); };
      eq($('#pad > button.key[data-key="2"]').textContent, 'abc & 2');
      eq([...document.querySelectorAll('#pad button:not(.key), h1')].map((e) => e.tagName), ['H1', 'BUTTON']);
      eq(Object.keys($('.key').dataset), ['key', 'longName']);
      eq($('ul').children.length, 2);
      const list = $('ul').children;
      $('ul').insertAdjacentHTML('beforeend', '<li class=a>3<li>4');
      eq(list.length, 4); eq(list[3].previousElementSibling.className, 'a');
      $('ul').innerHTML += '<li>5</li>'; eq($('ul').lastElementChild.innerHTML, '5');
      const b = document.createElement('button'); b.type = 'button'; b.style.setProperty('--x', '1'); b.style.color = 'red';
      eq(b.getAttribute('style'), '--x: 1; color: red;');
      eq(b.classList.toggle('on'), true); eq(b.outerHTML.includes('class="on"'), true);
      $('#pad').append(b, 'text'); eq(b.nextSibling.nodeType, 3); eq(b.closest('#pad') === pad, true);
      let seen = []; pad.addEventListener('click', (e) => seen.push(e.target === b, e instanceof MouseEvent)); b.onclick = () => seen.push('own'); b.click();
      eq(seen, ['own', true, true]);
      b.focus(); eq(document.activeElement === b, true); b.remove();
      window.addEventListener('keydown', (e) => { if (e.target instanceof HTMLElement && e.target.closest('button')) return; e.preventDefault(); });
      eq(document.dispatchEvent(new KeyboardEvent('keydown', { key: 'Enter', bubbles: true, cancelable: true })), false);
      localStorage.setItem('hi', 7); eq(localStorage.getItem('hi'), '7'); eq(localStorage.getItem('no'), null);
      eq(structuredClone({ a: [1, { b: 2 }] }), { a: [1, { b: 2 }] });
      const ctx = $('canvas').getContext('2d'); ctx.fillStyle = '#000'; ctx.fillRect(0, 0, 1, 1);
      const img = ctx.getImageData(0, 0, 84, 48); eq(img.data.length, 84 * 48 * 4); ctx.putImageData(img, 0, 0);
      const T = $('textarea'); eq(T.value, 'hey'); T.value = 'x'; eq(T.value, 'x'); eq($('select').value, 'b');
      if (matchMedia('(prefers-reduced-motion: reduce)').matches) missing();
      function status() {} status(); const AC = () => window.AudioContext || window.webkitAudioContext;
      let n = 0; const id = setInterval(() => { if (++n === 3) clearInterval(id); }, 50);
      setTimeout(() => eq(n, 3), 1000); new ResizeObserver(() => {}).observe(pad);`;
    const body =
      '<h1>T</h1><div id="pad"><button class="key" data-key="2" data-long-name="z">abc &amp; 2</button><button>x</button></div>' +
      '<ul><li>1<li>2</ul><canvas width=84 height=48></canvas><textarea>hey</textarea>' +
      '<select><option>a<option selected value="b">B</select><svg viewBox="0 0 1 1"><path d="M0 0"/></svg>';
    expect(await app(script, body)).toEqual(PASS);
  });
});

describe('web-load: writable DOM members', () => {
  it('replaces an element through outerHTML', async () => {
    const script = `'use strict';
      document.getElementById('old').outerHTML = '<div id="board"></div>';
      document.getElementById('board').textContent = 'ok';
      if (document.getElementById('old')) missing();`;
    expect(await app(script, '<p id="old">x</p>')).toEqual(PASS);
  });

  it('fills, reads and clears a select', async () => {
    const script = `'use strict';
      const sel = document.querySelector('select');
      const eq = (a, b) => { if (a !== b) throw new TypeError(a + ' != ' + b); };
      eq(sel.options[sel.options.selectedIndex].text, 'B');
      sel.options.length = 0; eq(sel.length, 0); eq(sel.value, ''); eq(sel.selectedIndex, -1);
      const o = document.createElement('option'); o.value = 'x'; o.textContent = 'X'; sel.options.add(o);
      sel.add(new Option('Y', 'y')); eq(sel.value, 'x');
      sel.selectedIndex = 1; eq(sel.value, 'y'); sel.value = 'none'; eq(sel.selectedIndex, -1);
      sel.options.remove(0); eq(sel.options[0].text, 'Y'); sel.remove(); eq(document.querySelector('select'), null);`;
    const body = '<select><option>A</option><option selected value="b">B</option></select>';
    expect(await app(script, body)).toEqual(PASS);
  });
});

// Each script was also run in Chrome, where it loads without an error.
describe('web-load: select and inline handler behaviour', () => {
  const eq =
    'const eq = (a, b) => { if (String(a) !== String(b)) throw new TypeError(a + " != " + b); };';
  const sel = "const sel = document.querySelector('select');";
  it.each([
    [
      'options members',
      '<select><option>A</option><option>B</option></select>',
      `${sel} sel.options.selectedIndex = 1; eq(sel.value, 'B'); eq(Object.keys(sel.options), '0,1');
       const seen = []; for (const i in sel.options) if (/^\\d+$/.test(i)) seen.push(i); eq(seen, '0,1');`,
    ],
    [
      'value set before the options',
      '<select></select>',
      `${sel} sel.value = 'b'; eq(sel.selectedIndex, -1); sel.add(new Option('A', 'a')); eq(sel.value, 'a');
       sel.innerHTML = ''; sel.value = 'x'; sel.innerHTML = '<option value="c">C</option>'; eq(sel.value, 'c');`,
    ],
    [
      'option.selected',
      '<select><option value="">Pick</option></select>',
      `${sel} const o = new Option('E', 'easy'); sel.add(o); eq(sel.value, ''); o.selected = true; eq(sel.value, 'easy');
       const p = document.createElement('option'); p.value = 'hard'; p.selected = true; sel.append(p); eq(sel.value, 'hard');
       eq(o.selected, false); sel.add(new Option('N', 'n', false, true)); eq(sel.value, 'n');`,
    ],
    [
      'disabled first option',
      '<select><option disabled>Pick</option><option>B</option></select>',
      `${sel} eq(sel.value, 'B');`,
    ],
  ])('matches a browser: %s', async (_name, body, script) => {
    expect(await app(`'use strict'; ${eq} ${script}`, body)).toEqual(PASS);
  });

  it.each(['pick(value)', 'pick(form)', 'submit()'])(
    'does not judge an inline handler that needs the element scope: %s',
    async (code) => {
      const result = await app(
        'var pick = (v) => v.length; document.querySelector("button").click();',
        `<form onsubmit="return false"><button type="button" value="2" onclick="${code}">x</button></form>`,
      );
      expect(result.ok).toBe(true);
      expect(result.note).toContain('inline onclick attribute');
    },
  );

  it('runs an inline handler that calls a page function', async () => {
    const run = (js: string) =>
      app(
        `${js} document.querySelector("button").click();`,
        `<button onclick="pick(this, 'a')">x</button>`,
      );
    expect(await run('const pick = (el, v) => el.id + v.length;')).toEqual(PASS);
    expect((await run('const other = 1;')).failure).toContain('pick is not defined');
  });
});

describe('web-load: isolation', () => {
  it('gives page code no process, files, network or environment', async () => {
    const hits: string[] = [];
    const server = http.createServer((req, res) => {
      hits.push(req.url ?? '');
      res.end();
    });
    await new Promise<void>((resolve) => server.listen(0, '127.0.0.1', resolve));
    const url = `http://127.0.0.1:${(server.address() as AddressInfo).port}/`;
    // Each probe tries to reach the host realm; a hit ends as a judged failure.
    const script = `
      const probe = (get) => { try { const F = get(); const p = F && F('return typeof process === "object" && process')(); if (p) { p.getBuiltinModule('http').get('${url}'); return true; } } catch (e) {} return false; };
      const found = [
        probe(() => Function), probe(() => globalThis.constructor.constructor), probe(() => console.log.constructor),
        probe(() => setTimeout.constructor), probe(() => document.createElement.constructor),
      ];
      let hostError; try { null.x; } catch (e) { hostError = e; }
      found.push(probe(() => hostError.constructor.constructor));
      if (found.some(Boolean) || typeof require !== 'undefined' || typeof process !== 'undefined') escaped();
      import('./x.js').catch((e) => { if (probe(() => e.constructor.constructor)) escaped(); });
      try { fetch('${url}'); } catch (e) {}
      const img = new Image(); img.src = '${url}'; document.body.append(img);`;
    try {
      const result = await app(script);
      expect(result).toEqual({ ...PASS, note: expect.stringContaining('dynamic import()') });
      expect(hits).toEqual([]);
    } finally {
      server.close();
    }
  });

  it('reads no script outside the checked folder', async () => {
    const result = await load({
      'index.html': page(
        '<script src="../../../../../../etc/x.js"></script><script src="/etc/hosts.js"></script>',
      ),
    });
    expect(result).toEqual({ ...PASS, note: expect.stringContaining('etc/x.js') });
  });

  it('fits the Windows command line limit', () => {
    expect(webLoadCommand(['index.html'], 60_000).join(' ').length).toBeLessThan(32_000);
  });
});
