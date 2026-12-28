import fs from 'node:fs';
import path from 'node:path';
import { afterEach, describe, expect, it } from 'vitest';
import { runCheck, toCompactCheck } from '../../src/tools/verification/checks.js';
import { writePack } from '../../src/tools/verification/pack-store.js';
import type { TaskPack } from '../../src/tools/verification/types.js';
import { verifyPatch } from '../../src/tools/verification/verify-patch.js';
import { WEB_SOUND_CHECK_NAME } from '../../src/tools/verification/web-checks.js';
import {
  WEB_LAYOUT_CHECK_NAME,
  webLayoutCommand,
} from '../../src/tools/verification/web-layout-check.js';
import { createTmpDir, removeTmpDir } from '../test-utils.js';

const NO_BROWSER = process.env.CHROME_BIN;
const dirs: string[] = [];
afterEach(() => {
  process.env.CHROME_BIN = NO_BROWSER;
  for (const dir of dirs.splice(0)) removeTmpDir(dir);
});

async function layout(body: string, css = '') {
  const root = createTmpDir('trace-web-layout-');
  dirs.push(root);
  fs.writeFileSync(
    path.join(root, 'index.html'),
    `<!doctype html>\n<html lang="en"><head><title>T</title><style>body{margin:0}${css}</style></head><body>${body}</body></html>\n`,
  );
  const result = await runCheck(
    {
      name: WEB_LAYOUT_CHECK_NAME,
      command: webLayoutCommand(['index.html'], 60_000),
      timeoutMs: 60_000,
    },
    root,
  );
  // The probe copy must not survive in the checked tree.
  expect(fs.readdirSync(root)).toEqual(['index.html']);
  return toCompactCheck(result);
}

/** A stand-in browser that prints the result real Chrome would dump. */
function fakeBrowser(result: unknown): void {
  const dir = createTmpDir('trace-fake-browser-');
  dirs.push(dir);
  const hex = Buffer.from(JSON.stringify(result)).toString('hex');
  const bin = path.join(dir, 'browser');
  fs.writeFileSync(bin, `#!/bin/sh\necho '<html><title>trace:${hex}:</title></html>'\n`, {
    mode: 0o755,
  });
  process.env.CHROME_BIN = bin;
}

const PASS = { name: WEB_LAYOUT_CHECK_NAME, ok: true, exitCode: 0 };

describe('web-layout without a browser', () => {
  it('passes with a note', async () => {
    const result = await layout('<main style="width:900px">wide</main>');
    expect(result).toMatchObject(PASS);
    expect(result.note).toMatch(/^not judged: layout, no Chrome/);
  });
});

describe.skipIf(process.platform === 'win32')('web-layout verdicts', () => {
  it('reports each problem once, at the smaller size', async () => {
    fakeBrowser({
      0: ['the page is 37px wider than the screen'],
      1: ['the page is 5px wider than the screen'],
    });
    const result = await layout('x');
    expect(result.ok).toBe(false);
    expect(result.failure).toBe(
      'index.html error at 390px: the page is 37px wider than the screen',
    );
  });

  it('is only a note on the last attempt, so a working page is still delivered', async () => {
    fakeBrowser({ 0: ['the page is 37px wider than the screen'], 1: [] });
    const root = createTmpDir('trace-web-layout-');
    dirs.push(root);
    const packId = `test-layout-${process.pid}`;
    writePack(packId, {
      packId,
      task: 'Create a metronome',
      mode: 'create',
      root,
      files: [{ path: 'index.html', status: 'new', content: '' }],
      checks: [],
      maxAttempts: 2,
    } as unknown as TaskPack);
    const html =
      '<!doctype html>\n<html lang="en"><head><title>Demo</title></head><body><h1>Demo</h1>' +
      '<p>A small page used by the layout test.</p></body></html>\n';
    const input = { packId, patch: { files: { 'index.html': html } }, applyOnPass: true };

    const first = await verifyPatch(input, { projectRoot: root });
    expect(first).toMatchObject({ ok: false, applied: false, next: 'fix' });
    expect(fs.existsSync(path.join(root, 'index.html'))).toBe(false);

    const last = await verifyPatch(input, { projectRoot: root });
    expect(last).toMatchObject({ ok: true, applied: true, next: 'done' });
    const note = (name: string) => last.checks?.find((c) => c.name === name)?.note;
    expect(note(WEB_LAYOUT_CHECK_NAME)).toContain('not fixed: index.html error at 390px');
    expect(note(WEB_SOUND_CHECK_NAME)).toContain('not fixed: error: the task asks for sound');
  });
});

const REAL = [
  '/Applications/Google Chrome.app/Contents/MacOS/Google Chrome',
  '/usr/bin/google-chrome',
].find((bin) => fs.existsSync(bin));
describe.skipIf(!REAL)('web-layout in a real browser', { timeout: 60_000 }, () => {
  const inBrowser = (body: string, css?: string) => {
    process.env.CHROME_BIN = REAL;
    return layout(body, css);
  };

  const bad: Array<[string, string, string, RegExp]> = [
    [
      'a page wider than a phone',
      '<main id="hero">Hello there</main>',
      '#hero{width:427px}',
      /390px: the page is 37px wider than the screen \(main#hero is 427px wide\)/,
    ],
    [
      'a control cut off by a page that hides overflow',
      '<button style="position:absolute;left:350px;width:90px">Send</button>',
      'body{overflow:hidden}',
      /390px: the screen edge cuts off button/,
    ],
    [
      'a canvas cropped by its frame',
      '<div class="screen"><canvas id="lcd" width="84" height="48"></canvas></div>',
      '.screen{width:240px;overflow:hidden}canvas{width:264px;height:151px;display:block}',
      /canvas#lcd \(264x151\) is cropped by div\.screen \(240x151\)/,
    ],
    [
      'canvas text past the edge',
      '<canvas id="lcd" width="84" height="48"></canvas><script>const c=document.getElementById("lcd").getContext("2d");c.font="bold 11px sans-serif";c.fillText("Messages",60,40)</script>',
      '',
      /text "Messages" drawn on the canvas is cut off at its right edge/,
    ],
    [
      'help text under the hero',
      '<p>Arrows move, Enter selects, Esc goes back</p><div class="phone"></div>',
      'p{margin:0}.phone{position:absolute;top:0;left:0;width:200px;height:400px;background:linear-gradient(#223,#445)}',
      /text "Arrows move, Enter selects,…" is covered by div\.phone/,
    ],
    [
      'text cut by its own box',
      '<div class="label">Ringtone composer</div>',
      '.label{width:60px;overflow:hidden;white-space:nowrap}',
      /text "Ringtone composer" is cut off by div\.label/,
    ],
    [
      'canvas text cut off in a view drawn from an animation frame',
      '<canvas id="lcd" width="84" height="48"></canvas><script>const c=document.getElementById("lcd").getContext("2d");c.font="bold 11px sans-serif";requestAnimationFrame(()=>c.fillText("Messages",60,40))</script>',
      '',
      /text "Messages" drawn on the canvas is cut off at its right edge/,
    ],
    [
      'canvas text too small to read',
      '<canvas id="lcd" width="600" height="300"></canvas><script>const c=document.getElementById("lcd").getContext("2d");c.font="10px sans-serif";c.fillText("Messages",60,40)</script>',
      'canvas{width:300px}',
      /text "Messages" on canvas#lcd is only 5\.0px high on screen/,
    ],
    [
      'a canvas whose box has no size',
      '<canvas id="lcd" width="84" height="48"></canvas><script>const c=document.getElementById("lcd").getContext("2d");c.fillText("Messages",6,20)</script>',
      'canvas{width:0;height:0;border:1px solid}',
      /canvas#lcd is only 2x2px on the page: set its CSS width and height/,
    ],
    [
      'a screen that stays empty',
      '<canvas id="lcd" width="84" height="48"></canvas><script>const c=document.getElementById("lcd").getContext("2d");c.fillStyle="#9b8";c.fillRect(0,0,84,48)</script>',
      '',
      /canvas#lcd is blank after load/,
    ],
    [
      'a screen that covers part of a key',
      '<canvas id="lcd" width="84" height="48"></canvas><button style="position:absolute;top:30px;left:10px;height:40px">Menu</button><script>const c=document.getElementById("lcd").getContext("2d");c.fillRect(0,0,9,9)</script>',
      '',
      /canvas#lcd overlaps the button "Menu"/,
    ],
    [
      'a key under another key',
      '<button class="k">Up</button><button class="k">Select</button>',
      '.k{position:absolute;top:0;left:0;width:60px;height:40px}',
      /the button "Up" is covered by the button "Select"/,
    ],
    [
      'a label wider than its key',
      '<button>7 PQRS</button>',
      'button{width:30px;padding:0;white-space:nowrap}',
      /the label of the button "7 PQRS" is wider than the button/,
    ],
  ];
  it.each(bad)('fails %s', async (_name, body, css, message) => {
    const result = await inBrowser(body, css);
    expect(result.ok).toBe(false);
    expect(result.failure).toMatch(message);
  });

  it('passes normal designs that look similar', async () => {
    const result = await inBrowser(
      '<div class="glow"></div><span class="sr">Screen reader only text</span>' +
        '<div class="card"><p>Readable text</p><i class="glass"></i></div>' +
        '<button class="shine">Send</button>' +
        '<div class="ellipsis">A long title that is shortened on purpose</div>' +
        '<div class="scroller"><button style="width:900px">Wide table</button></div>' +
        '<canvas id="t" width="84" height="20"></canvas>' +
        '<script>const c=document.getElementById("t").getContext("2d");let x=84;setInterval(()=>{c.clearRect(0,0,84,20);c.fillText("ticker text",x--,12)},50)</script>',
      'body{overflow-x:hidden}.glow{position:absolute;left:-60px;width:520px;height:90px;pointer-events:none}' +
        '.sr{position:absolute;width:1px;height:1px;overflow:hidden;white-space:nowrap}.card{position:relative;padding:20px}' +
        '.glass{position:absolute;inset:0;background:linear-gradient(rgba(255,255,255,.3),transparent)}' +
        '.shine{position:relative;overflow:hidden}.shine::after{content:"";position:absolute;inset:0;transform:translateX(100%)}' +
        '.ellipsis{width:120px;overflow:hidden;white-space:nowrap;text-overflow:ellipsis}.scroller{overflow-x:auto}',
    );
    expect(result).toEqual(PASS);
  });

  it('accepts an empty drawing surface and controls laid over a canvas', async () => {
    const result = await inBrowser(
      '<canvas id="pad" width="300" height="200"></canvas><button style="position:absolute;top:20px;left:20px">Clear</button>' +
        '<script>const p=document.getElementById("pad");p.getContext("2d");p.addEventListener("pointermove",()=>{})</script>',
    );
    expect(result).toEqual(PASS);
  });

  it.each([
    [
      'a canvas onmousemove property',
      '<canvas id="pad" width="300" height="200"></canvas><script>const p=document.getElementById("pad");p.getContext("2d");p.onmousemove=()=>{}</script>',
    ],
    [
      'an inline onpointermove attribute',
      '<canvas id="pad" width="300" height="200" onpointermove="void 0"></canvas><script>document.getElementById("pad").getContext("2d")</script>',
    ],
    [
      'a window onpointermove handler',
      '<canvas id="pad" width="300" height="200"></canvas><script>document.getElementById("pad").getContext("2d");window.onpointermove=()=>{}</script>',
    ],
  ])('accepts a blank drawing surface with %s', async (_name, body) => {
    const result = await inBrowser(body);
    expect(result).toEqual(PASS);
  });

  it('keeps a cut-off finding when a role=button is an SVG element', async () => {
    const result = await inBrowser(
      '<svg role="button" aria-label="Menu" width="24" height="24"><circle cx="12" cy="12" r="10"></circle></svg>' +
        '<button style="position:absolute;left:350px;width:90px">Send</button>',
      'body{overflow:hidden}',
    );
    expect(result.ok).toBe(false);
    expect(result.failure).toMatch(/390px: the screen edge cuts off button/);
  });

  it('keeps a covered-button finding when a role=button is an SVG element', async () => {
    const result = await inBrowser(
      '<svg role="button" aria-label="Menu" width="24" height="24" style="position:absolute;left:300px;top:0"><circle cx="12" cy="12" r="10"></circle></svg>' +
        '<button class="k">Up</button><button class="k">Select</button>',
      '.k{position:absolute;top:0;left:0;width:60px;height:40px}',
    );
    expect(result.ok).toBe(false);
    expect(result.failure).toMatch(/the button "Up" is covered by the button "Select"/);
  });

  it('keeps the page off the network', async () => {
    const result = await inBrowser(
      '<p id="s">Loading the page</p><script>fetch("http://127.0.0.1:1/").catch(()=>{});' +
        'fetch("https://example.com/",{mode:"no-cors"}).then(()=>{document.body.style.width="2000px"},()=>{})</script>',
    );
    expect(result).toEqual(PASS);
  });
});
