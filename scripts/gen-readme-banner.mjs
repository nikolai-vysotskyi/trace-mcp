// Generates the README header images — see the private design standard §10.
//
// GitHub renders README images in an isolated context: an SVG's @font-face
// never loads there, so Space Grotesk silently falls back to a system font and
// the layout shifts. These are therefore PNGs at 2× rendered in headless
// Chrome, which does load the self-hosted woff2 files in docs/fonts.
//
// Every number in the banner is read from the same sources the site uses —
// docs/_data/counts.yml and docs/_data/pr_context_bench.json — so a release
// that moves the tool count cannot leave a stale figure baked into a picture.
// Re-run after either file changes:
//
//   node scripts/gen-readme-banner.mjs
//
// Pass part of a file name to render only the matching images, e.g. `effort`
// after docs/_data/nokia_effort_matrix.json changes.
//
// Output: docs/images/readme/*, two themes — and for the banner also a
// narrow cut for phones. README.md picks between them inside one <picture>,
// through <source media="(max-width: 500px)"> and "(prefers-color-scheme: light)".
import { spawn, spawnSync } from 'node:child_process';
import fs from 'node:fs';
import http from 'node:http';
import os from 'node:os';
import path from 'node:path';
import { fileURLToPath } from 'node:url';

const REPO_ROOT = path.resolve(path.dirname(fileURLToPath(import.meta.url)), '..');
const DOCS = path.join(REPO_ROOT, 'docs');
const OUT_DIR = path.join(DOCS, 'images', 'readme');

// Override with CHROME_BIN on Linux or a non-standard install.
const CHROME =
  process.env.CHROME_BIN || '/Applications/Google Chrome.app/Contents/MacOS/Google Chrome';

// ── Data ────────────────────────────────────────────────────────────────────
// counts.yml is three scalars; a YAML parser would be a dependency for that.
// ponytail: regex read of `key: number`, swap for `yaml` if the file grows nesting.
function readCounts() {
  const src = fs.readFileSync(path.join(DOCS, '_data', 'counts.yml'), 'utf8');
  const pick = (key) => {
    const m = src.match(new RegExp(`^${key}:\\s*(\\d+)\\s*$`, 'm'));
    if (!m) throw new Error(`counts.yml has no \`${key}\``);
    return Number(m[1]);
  };
  return { tools: pick('tools'), languages: pick('languages'), frameworks: pick('frameworks') };
}

const counts = readCounts();
const bench = JSON.parse(
  fs.readFileSync(path.join(DOCS, '_data', 'pr_context_bench.json'), 'utf8'),
);

const effortRuns = JSON.parse(
  fs.readFileSync(path.join(DOCS, '_data', 'nokia_effort_matrix.json'), 'utf8'),
).runs;

const fmt = (n) => n.toLocaleString('en-US');

// ── Palette ─────────────────────────────────────────────────────────────────
// Mirrors docs/index.html §1. Red appears here only on the "without" figure,
// which is the thing that is bad; the accent is cobalt.
const THEMES = {
  dark: {
    bg: '#000000',
    surface: '#111111',
    border: '#222222',
    display: '#FFFFFF',
    primary: '#E8E8E8',
    secondary: '#999999',
    disabled: '#848484',
    accent: '#5B8CFF',
    accentSolid: '#2B5FE3',
    onAccent: '#FFFFFF',
    negative: '#E54047',
    success: '#4A9E5C',
    dot: '#1E1E1E',
  },
  light: {
    bg: '#F5F5F5',
    surface: '#FFFFFF',
    border: '#E8E8E8',
    display: '#000000',
    primary: '#1A1A1A',
    secondary: '#595959',
    disabled: '#6D6D6D',
    accent: '#1E4FCB',
    accentSolid: '#2B5FE3',
    onAccent: '#FFFFFF',
    negative: '#B3151C',
    success: '#2E7D3E',
    dot: '#E2E2E2',
  },
};

// The banner used to set the wordmark in Space Grotesk beside the icon PNG,
// which is a third rendering of the logo alongside the site's and the app's.
// It now inlines the generated row lockup, so all three come from one place
// and a geometry change lands everywhere at once (the private design standard §1b).
const LOCKUP = fs.readFileSync(path.join(DOCS, 'images', 'logo', 'lockup-row-inherit.svg'), 'utf8');

/** The lockup at a given height, coloured for the theme it is dropped into. */
function lockup(t, height) {
  return LOCKUP.replace('<svg ', `<svg class="lockup" style="height:${height}px;width:auto" `)
    .replace(/currentColor/g, t.display)
    .replace(/var\(--accent, #5B8CFF\)/g, t.accent);
}

const BANNER_W = 1200;
// The phone cut. GitHub scales the banner to the README column (~390 CSS px on
// a phone), so the 1200px cut arrives at 0.33 scale and its 25px tagline lands
// at 8px. Rendering the same copy at 480 makes that scale ~0.8 instead.
const BANNER_NARROW_W = 480;
const EFFORT_W = 1000;
const BUTTON_W = 400;
const BUTTON_H = 108;
// The phone cut of the buttons. `width="250"` cannot be varied per breakpoint —
// one attribute serves every viewport — so the desktop row is sized by an srcset
// density descriptor instead, and the phone cut is simply drawn wider than any
// phone column: 500 CSS px, which `max-width: 100%` then clamps to the full
// column. That clamp is the whole point — it removes the empty margin either
// side of a 250px plate.
//
// Densities for README.md, and mind that a shot comes out at 4x, not 2x:
// deviceScaleFactor and the capture clip scale both apply.
//   desktop  400 CSS x 4 = 1600 px, laid out at 250 -> `6.4x`
//   phone    500 CSS x 4 = 2000 px, laid out at 500 -> `4x`
const BUTTON_NARROW_W = 500;
const BUTTON_NARROW_H = 110;
// Everything below 500 CSS px is clamped, so the art is always scaled down by
// roughly 0.72. Type is drawn that much larger to land at the desktop size.

function css(t) {
  return `
    @font-face { font-family: 'Space Grotesk'; src: url('../fonts/space-grotesk-variable-latin.woff2') format('woff2'); font-weight: 300 700; font-display: block; }
    @font-face { font-family: 'Space Mono'; src: url('../fonts/space-mono-400-latin.woff2') format('woff2'); font-weight: 400; font-display: block; }
    @font-face { font-family: 'Space Mono'; src: url('../fonts/space-mono-700-latin.woff2') format('woff2'); font-weight: 700; font-display: block; }
    * { margin: 0; padding: 0; box-sizing: border-box; }
    body { background: ${t.bg}; font-family: 'Space Grotesk', sans-serif; -webkit-font-smoothing: antialiased; }
    .label { font-family: 'Space Mono', monospace; font-size: 11px; letter-spacing: 0.1em; text-transform: uppercase; }

    /* The dot lattice, same 24px pitch as the site. */
    .banner {
      width: ${BANNER_W}px; height: 340px; background: ${t.bg};
      background-image: radial-gradient(circle, ${t.dot} 1px, transparent 1px);
      background-size: 24px 24px;
      padding: 44px 64px 36px; display: flex; flex-direction: column; justify-content: space-between;
    }
    .top { display: flex; gap: 56px; align-items: flex-start; }
    .brandcol { flex: 1 1 auto; min-width: 0; }
    .lockup { display: block; margin-bottom: 22px; }
    .tagline { font-size: 25px; line-height: 1.3; font-weight: 300; letter-spacing: -0.02em; color: ${t.primary}; max-width: 560px; }
    .tagline b { font-weight: 600; color: ${t.display}; }

    .receipt {
      flex: 0 0 400px; border: 1px solid ${t.border}; background: ${t.surface};
      border-radius: 14px; padding: 22px 24px 18px;
    }
    .receipt .head { color: ${t.disabled}; margin-bottom: 16px; }
    .row { display: flex; align-items: baseline; justify-content: space-between; gap: 16px; }
    .row + .row { margin-top: 10px; }
    .row .k { font-family: 'Space Mono', monospace; font-size: 13px; color: ${t.secondary}; }
    .row .v { font-family: 'Space Mono', monospace; font-size: 22px; font-weight: 700; }
    .row.bad .v { color: ${t.negative}; }
    .row.good .k { color: ${t.primary}; }
    .row.good .v { color: ${t.success}; }
    .rule { height: 1px; background: ${t.border}; margin: 14px 0; }
    .foot { color: ${t.disabled}; line-height: 1.5; font-family: 'Space Mono', monospace; font-size: 10px; letter-spacing: 0.04em; }
    .save { color: ${t.display}; font-weight: 700; }

    .stats { display: flex; align-items: center; gap: 14px; color: ${t.disabled}; }
    .stats b { color: ${t.primary}; font-weight: 700; }
    .stats .sep { width: 3px; height: 3px; border-radius: 50%; background: ${t.border}; }

    /* The narrow cut: one column, and only the sizes that break at 480px are
       overridden — palette and copy stay shared, so a colour or wording change
       lands in both cuts at once. */
    .banner.narrow {
      width: ${BANNER_NARROW_W}px; height: auto;
      padding: 32px 32px 28px; gap: 26px;
    }
    .banner.narrow .top { flex-direction: column; gap: 24px; }
    .banner.narrow .lockup { margin-bottom: 18px; }
    .banner.narrow .tagline { font-size: 22px; max-width: none; }
    .banner.narrow .receipt { flex: 0 0 auto; width: 100%; padding: 20px 22px 16px; }
    .banner.narrow .foot { font-size: 11px; }
    /* Two lines at this width — wrapping beats shrinking the type further. */
    .banner.narrow .stats { flex-wrap: wrap; row-gap: 8px; font-size: 12px; }

    /* One plate per button so the three sit flush against each other and the
       banner above, instead of floating on GitHub's own canvas. */
    .plate {
      width: ${BUTTON_W}px; height: ${BUTTON_H}px; background: ${t.bg};
      display: flex; align-items: center; justify-content: center;
    }
    .btn {
      display: inline-flex; flex-direction: column; align-items: center; justify-content: center;
      gap: 4px; width: 344px; height: 64px; border-radius: 999px;
    }
    /* The label is body type, not a service label. Monospaced caps at this size
       is the least readable pair there is: a monospace has no per-letter width
       and caps removes the ascenders and descenders, so both cues a reader
       recognises a word by are gone. 10px technical sub-labels get away with
       it; the thing you click does not. */
    .btn .t {
      font-family: 'Space Grotesk', sans-serif;
      font-size: 17px; font-weight: 600; letter-spacing: -0.01em;
    }
    .btn .s {
      font-family: 'Space Mono', monospace;
      font-size: 10px; letter-spacing: 0.08em; text-transform: uppercase;
    }
    /* A shell command is never set in caps: \`-G\` and \`-g\` are different npm
       flags, so anyone retyping an upper-cased command from a picture gets an
       error. Lowercase, no tracking — exactly how it looks in a terminal. */
    .btn .s.cmd { text-transform: none; letter-spacing: 0; }
    .btn.solid { background: ${t.accentSolid}; }
    .btn.solid .t { color: ${t.onAccent}; }
    .btn.solid .s { color: ${t.onAccent}; } /* full white: 5.46:1, the tinted version was 4.34 */
    .btn.ghost { border: 1px solid ${t.border}; background: ${t.surface}; }
    .btn.ghost .t { color: ${t.display}; }
    .btn.ghost .s { color: ${t.disabled}; }

    /* Phone cut: the plate runs the full width it will be clamped to, so the
       pill sits on colour edge to edge instead of on a 250px island. */
    .plate.narrow { width: ${BUTTON_NARROW_W}px; height: ${BUTTON_NARROW_H}px; }
    .plate.narrow .btn { width: ${BUTTON_NARROW_W - 24}px; height: 88px; gap: 6px; }
    .plate.narrow .btn .t { font-size: 24px; }
    .plate.narrow .btn .s { font-size: 14px; }

    .effort { width: ${EFFORT_W}px; padding: 32px; background: ${t.bg}; color: ${t.primary}; }
    .effort h2 { font-size: 28px; line-height: 1.2; font-weight: 600; letter-spacing: -0.02em; color: ${t.display}; }
    .effort .sub { margin-top: 8px; font-size: 16px; line-height: 1.4; color: ${t.secondary}; }
    .shots { display: grid; grid-template-columns: repeat(3, 1fr); gap: 16px; margin: 22px 0 24px; }
    .shots figcaption { margin-bottom: 8px; font-size: 15px; font-weight: 600; color: ${t.display}; }
    .pair { display: grid; grid-template-columns: 1fr 1fr; gap: 6px; }
    .pair div { font-size: 13px; color: ${t.secondary}; }
    .pair img { display: block; width: 100%; height: 190px; object-fit: cover; margin-bottom: 5px; border-radius: 6px; }
    .matrix { width: 100%; border-collapse: collapse; table-layout: fixed; font-size: 15px; }
    .matrix th { padding: 9px 10px 9px 0; text-align: left; font-weight: 600; vertical-align: top; color: ${t.display}; }
    .matrix th:first-child { width: 20%; }
    .matrix td { padding: 9px 10px 9px 0; vertical-align: top; }
    .matrix tbody tr { border-top: 1px solid ${t.border}; }
    .matrix .cell { display: grid; grid-template-columns: 92px 1fr; line-height: 1.45; font-variant-numeric: tabular-nums; }
    .matrix b { font-weight: 600; }
    .matrix .less { color: ${t.success}; }
    .matrix .more, .matrix .failed { color: ${t.negative}; }
    .matrix .raw { color: ${t.secondary}; white-space: nowrap; }
    .effort .note { margin-top: 16px; font-size: 13px; line-height: 1.5; color: ${t.secondary}; }

    .effort.narrow { width: ${BANNER_NARROW_W}px; padding: 24px 20px; }
    .effort.narrow h2 { font-size: 25px; }
    .effort.narrow .shots { gap: 8px; }
    .effort.narrow .pair { gap: 3px; }
    .effort.narrow .pair img { height: 130px; }
    .effort.narrow .matrix { font-size: 14px; }
    .effort.narrow .matrix th:first-child { width: 28%; }
    .effort.narrow .matrix .cell { display: block; }
    .effort.narrow .matrix .cell b { display: block; }
    .effort.narrow .matrix .cell .raw { display: none; }
  `;
}

function bannerHtml(t, narrow = false) {
  return `<div class="banner${narrow ? ' narrow' : ''}" id="shot">
    <div class="top">
      <div class="brandcol">
        ${lockup(t, narrow ? 49 : 58)}
        <div class="tagline">trace-mcp indexes what your agent keeps re-reading, and <b>serves the answer instead</b>.</div>
      </div>
      <div class="receipt">
        <div class="label head">Context to review one pull request</div>
        <div class="row bad"><span class="k">without</span><span class="v">${fmt(bench.baseline_median_tokens)} tok</span></div>
        <div class="row good"><span class="k">with trace-mcp</span><span class="v">${fmt(bench.trace_median_tokens)} tok</span></div>
        <div class="rule"></div>
        <div class="foot"><span class="save">${bench.median_savings_pct}% less</span> &mdash; median over ${bench.pr_count} merged PRs<br />in ${bench.repo_count} open-source repos that are not ours</div>
      </div>
    </div>
    <div class="stats label">
      <span><b>${counts.tools}</b> tools</span><span class="sep"></span>
      <span><b>${counts.languages}</b> languages</span><span class="sep"></span>
      <span><b>${counts.frameworks}</b> framework integrations</span><span class="sep"></span>
      <span>your code stays <b>local</b></span><span class="sep"></span>
      <span><b>MIT</b></span>
    </div>
  </div>`;
}

const BUTTONS = [
  {
    name: 'macos',
    style: 'solid',
    title: 'Download for macOS',
    sub: 'Apple Silicon · Intel · .dmg',
  },
  { name: 'windows', style: 'ghost', title: 'Download for Windows', sub: '.exe installer' },
  {
    name: 'npm',
    style: 'ghost',
    title: 'Install via npm',
    sub: 'npm install -g trace-mcp',
    subIsCommand: true,
  },
];

function buttonHtml(b, narrow = false) {
  return `<div class="plate${narrow ? ' narrow' : ''}" id="shot"><div class="btn ${b.style}">
    <span class="t">${b.title}</span><span class="s${b.subIsCommand ? ' cmd' : ''}">${b.sub}</span>
  </div></div>`;
}

// ── Effort comparison ───────────────────────────────────────────────────────
const EFFORTS = ['low', 'medium', 'high'];
// A model may run other levels; its row then gets its own column labels.
const effortsOf = (model) => [
  ...new Set(effortRuns.filter((r) => r.model === model).map((r) => r.effort)),
];
const EFFORT_SHOTS_MODEL = 'claude-sonnet-5-6';

const effortPair = (model, effort) =>
  ['without', 'with'].map((arm) =>
    effortRuns.find((r) => r.model === model && r.effort === effort && r.arm === arm),
  );

// Only cells where both arms passed and have a price can be compared on cost.
function effortSummary() {
  const priced = [...new Set(effortRuns.map((r) => r.model))]
    .flatMap((m) => effortsOf(m).map((e) => effortPair(m, e)))
    .filter(([a, b]) => a?.status === 'ok' && b?.status === 'ok' && a.cost_usd && b.cost_usd);
  const cheaper = priced.filter(([a, b]) => b.cost_usd < a.cost_usd).length;
  const slower = priced.filter(([a, b]) => b.seconds > a.seconds).length;
  return {
    title: `Lower cost in ${cheaper} of ${priced.length} priced pairs`,
    detail: `Cost more in ${priced.length - cheaper}, took longer in ${slower}`,
  };
}

function effortDelta(from, to, unit, show) {
  const pct = Math.round((to / from - 1) * 100);
  const sign = pct > 0 ? '+' : pct < 0 ? '−' : '';
  const tone = pct > 0 ? 'more' : pct < 0 ? 'less' : '';
  return `<b class="${tone}">${sign}${Math.abs(pct)}% ${unit}</b><span class="raw">${show(from)} → ${show(to)}</span>`;
}

function effortCell(model, effort) {
  const [a, b] = effortPair(model, effort);
  const failed = [a, b].filter((r) => r.status !== 'ok').map((r) => r.arm);
  if (failed.length) return `<b class="failed">${failed.join(' and ')}: failed</b>`;
  const usd = (n) => `$${n < 0.1 ? n.toPrecision(2) : n.toFixed(2)}`;
  const sec = (n) => `${Math.round(n)} s`;
  const cost = a.cost_usd && b.cost_usd ? effortDelta(a.cost_usd, b.cost_usd, 'cost', usd) : '';
  return `<div class="cell">${cost}${effortDelta(a.seconds, b.seconds, 'time', sec)}</div>`;
}

function effortHtml(narrow) {
  const labels = new Map(effortRuns.map((r) => [r.model, r.label]));
  const { title, detail } = effortSummary();
  const cap = (s) => s[0].toUpperCase() + s.slice(1);
  const heads = (efforts) => efforts.map((e) => `<th>${cap(e)}</th>`).join('');
  const row = ([m, l]) => {
    const own = effortsOf(m);
    const head = own.join() === EFFORTS.join() ? '' : `<tr><th></th>${heads(own)}</tr>`;
    return `${head}<tr><th>${l}</th>${own.map((e) => `<td>${effortCell(m, e)}</td>`).join('')}</tr>`;
  };
  const shotsLabel = labels.get(EFFORT_SHOTS_MODEL);
  const shot = (effort, arm) =>
    `<div><img src="effort/${EFFORT_SHOTS_MODEL}_${effort}_${arm}.webp" />${cap(arm)}${narrow ? '' : ' trace-mcp'}</div>`;
  return `<div class="effort${narrow ? ' narrow' : ''}" id="shot">
    <h2>${title}</h2>
    <p class="sub">${detail}. Same Nokia 3310 task, trace-mcp oneshot against the agent alone.</p>
    <div class="shots">${EFFORTS.map(
      (e) =>
        `<figure><figcaption>${narrow ? cap(e) : `${shotsLabel}, ${e}`}</figcaption><div class="pair">${shot(e, 'without')}${shot(e, 'with')}</div></figure>`,
    ).join('')}</div>
    <table class="matrix"><thead><tr><th>Effort</th>${heads(EFFORTS)}</tr></thead>
    <tbody>${[...labels].map(row).join('')}</tbody></table>
    <p class="note">${narrow ? `Screenshots: ${shotsLabel}. ` : ''}Change with trace-mcp 4.1.0, one run per cell. Costs are list-price equivalents. Qwen4 runs locally and has no price; another job on its server inflated the times. Its server treats medium as high, so it ran xhigh instead.</p>
  </div>`;
}

// ── Chrome ──────────────────────────────────────────────────────────────────
async function withChrome(fn) {
  const tmp = fs.mkdtempSync(path.join(os.tmpdir(), 'banner-chrome-'));
  const port = 9700 + Math.floor(Math.random() * 200);
  const chrome = spawn(CHROME, [
    '--headless',
    `--remote-debugging-port=${port}`,
    '--remote-allow-origins=*',
    `--user-data-dir=${tmp}`,
    '--allow-file-access-from-files',
    '--hide-scrollbars',
    '--disable-gpu',
    '--no-first-run',
    'about:blank',
  ]);
  try {
    let wsUrl = null;
    for (let i = 0; i < 100 && !wsUrl; i++) {
      try {
        const list = await new Promise((res, rej) => {
          http
            .get(`http://127.0.0.1:${port}/json/list`, (r) => {
              let b = '';
              r.on('data', (d) => (b += d));
              r.on('end', () => res(b));
            })
            .on('error', rej);
        });
        wsUrl = JSON.parse(list).find(
          (t) => t.type === 'page' && t.webSocketDebuggerUrl,
        )?.webSocketDebuggerUrl;
      } catch {
        /* not listening yet */
      }
      if (!wsUrl) await new Promise((r) => setTimeout(r, 200));
    }
    if (!wsUrl) throw new Error('Could not connect to Chrome CDP');

    const ws = new WebSocket(wsUrl);
    await new Promise((res, rej) => {
      ws.onopen = res;
      ws.onerror = rej;
    });
    let id = 1;
    const send = (method, params = {}) =>
      new Promise((resolve, reject) => {
        const mid = id++;
        const handler = (e) => {
          const r = JSON.parse(e.data);
          if (r.id === mid) {
            ws.removeEventListener('message', handler);
            r.error ? reject(new Error(r.error.message)) : resolve(r.result);
          }
        };
        ws.addEventListener('message', handler);
        ws.send(JSON.stringify({ id: mid, method, params }));
      });
    await send('Page.enable');
    await send('Runtime.enable');
    const out = await fn(send);
    ws.close();
    return out;
  } finally {
    // If Chrome already died — port clash, bad binary path, crash during the
    // CDP wait — `close` has fired and will never fire again, so awaiting it
    // hangs the script forever and the temp profile is never removed. Only
    // wait when the process is still alive, and cap that wait.
    if (chrome.exitCode === null && chrome.signalCode === null) {
      chrome.kill('SIGTERM');
      await Promise.race([
        new Promise((r) => chrome.on('close', r)),
        new Promise((r) => setTimeout(r, 2000)),
      ]);
    }
    fs.rmSync(tmp, { recursive: true, force: true });
  }
}

// The dot lattice costs most of the file size and quantises to a palette with
// no visible loss. Optional on purpose: pngquant is a brew/apt install, and a
// contributor without it should still be able to regenerate the header.
// ponytail: shells out rather than pulling in an image dependency.
function quantise(file) {
  const r = spawnSync('pngquant', [
    '--force',
    '--skip-if-larger',
    '--quality',
    '70-95',
    '--output',
    file,
    '--',
    file,
  ]);
  if (r.error) return null;
  return Math.round(fs.statSync(file).size / 1024);
}

const only = process.argv[2];

async function shoot(send, { file, body, theme, width, height }) {
  if (only && !path.basename(file).includes(only)) return;
  const t = THEMES[theme];
  const html = `<!doctype html><html><head><meta charset="utf-8"><style>${css(t)}</style></head><body>${body}</body></html>`;
  // Written inside docs/ so the relative ../fonts/*.woff2 URLs resolve; a
  // data: URL would be same-origin-less and the fonts would not load.
  const tmpHtml = path.join(DOCS, 'images', `.banner-tmp-${theme}.html`);
  fs.writeFileSync(tmpHtml, html);
  try {
    await send('Emulation.setDeviceMetricsOverride', {
      width,
      height,
      deviceScaleFactor: 2,
      mobile: false,
    });
    await send('Page.navigate', { url: `file://${tmpHtml}` });
    await new Promise((r) => setTimeout(r, 600));
    await send('Runtime.evaluate', { expression: 'document.fonts.ready', awaitPromise: true });
    const box = await send('Runtime.evaluate', {
      expression: `JSON.stringify((r=>({x:r.x,y:r.y,width:r.width,height:r.height}))(document.getElementById('shot').getBoundingClientRect()))`,
      returnByValue: true,
    });
    const webp = file.endsWith('.webp'); // photos: a fraction of the PNG size
    const clip = { ...JSON.parse(box.result.value), scale: webp ? 1 : 2 };
    const shot = await send('Page.captureScreenshot', {
      format: webp ? 'webp' : 'png',
      ...(webp && { quality: 88 }),
      clip,
      fromSurface: true,
    });
    fs.writeFileSync(file, Buffer.from(shot.data, 'base64'));
    const raw = fs.statSync(file).size;
    const kb = webp ? Math.round(raw / 1024) : quantise(file);
    console.log(
      `  ${path.relative(REPO_ROOT, file)}  ${clip.width}×${clip.height} @2x  ${Math.round(raw / 1024)} KB${kb === null ? ' (pngquant not installed — committed unoptimised)' : ` → ${kb} KB`}`,
    );
  } finally {
    fs.rmSync(tmpHtml, { force: true });
  }
}

// README.md repeats the image's headline in its alt text.
const effortClaim = `${effortSummary().title}. ${effortSummary().detail}.`;
if (!fs.readFileSync(path.join(REPO_ROOT, 'README.md'), 'utf8').includes(effortClaim)) {
  throw new Error(`README.md effort image alt text must say: ${effortClaim}`);
}

fs.mkdirSync(OUT_DIR, { recursive: true });
console.log(
  `trace-mcp README header — ${counts.tools} tools, ${fmt(bench.baseline_median_tokens)} → ${fmt(bench.trace_median_tokens)} tok`,
);
await withChrome(async (send) => {
  for (const theme of ['dark', 'light']) {
    await shoot(send, {
      file: path.join(OUT_DIR, `banner-${theme}.png`),
      body: bannerHtml(THEMES[theme]),
      theme,
      width: BANNER_W,
      height: 400,
    });
    await shoot(send, {
      file: path.join(OUT_DIR, `banner-narrow-${theme}.png`),
      body: bannerHtml(THEMES[theme], true),
      theme,
      width: BANNER_NARROW_W,
      height: 900,
    });
    for (const narrow of [false, true]) {
      await shoot(send, {
        file: path.join(OUT_DIR, `effort${narrow ? '-narrow' : ''}-${theme}.webp`),
        body: effortHtml(narrow),
        theme,
        width: narrow ? BANNER_NARROW_W : EFFORT_W,
        height: 1200,
      });
    }
    for (const b of BUTTONS) {
      await shoot(send, {
        file: path.join(OUT_DIR, `btn-${b.name}-${theme}.png`),
        body: buttonHtml(b),
        theme,
        width: BUTTON_W,
        height: BUTTON_H,
      });
      await shoot(send, {
        file: path.join(OUT_DIR, `btn-${b.name}-narrow-${theme}.png`),
        body: buttonHtml(b, true),
        theme,
        width: BUTTON_NARROW_W,
        height: BUTTON_NARROW_H,
      });
    }
  }
});
