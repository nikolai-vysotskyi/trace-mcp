/**
 * Model-free layout check for greenfield pages: opens each new page at phone
 * and desktop size in an installed Chrome-family browser and fails when
 *   - the page is wider than the screen, or a control is cut off at its edge;
 *   - text is cut off by its own box or by the edge of the canvas it is drawn on,
 *     or the canvas is cropped by its frame;
 *   - text lies under an opaque element, or is too small to read on its canvas;
 *   - a canvas is blank, or covers part of a button, or one button lies on another.
 *
 * Static checks and the built-in DOM of `web-load` have no layout, so this needs
 * a real browser. It is never downloaded: without one the check passes with a
 * note. The browser runs headless with its own sandbox, a throwaway profile and
 * no network. Only the state after load is judged, not later screens.
 */
import { deflateRawSync } from 'node:zlib';
import { MAX_PAGES, NOT_JUDGED_PREFIX, UNPACK } from './web-load-check.js';

export const WEB_LAYOUT_CHECK_NAME = 'web-layout';

const MAX_BROWSER_MS = 20_000;

/** Runs in the page before its own scripts; posts its findings to the parent. */
const PROBE = String.raw`(function () {
var drawn = new Map();
// Frames never fire in this headless run, so a page that draws from them would stay empty.
window.requestAnimationFrame = function (f) { return setTimeout(function () { f(performance.now()); }, 16); };
window.cancelAnimationFrame = clearTimeout.bind(window);
var kinds = new WeakMap();
var draws = false;
var canvas = HTMLCanvasElement.prototype;
var getContext = canvas.getContext;
canvas.getContext = function (kind) {
  var ctx = getContext.apply(this, arguments);
  if (ctx) kinds.set(this, kind);
  return ctx;
};
var transfer = canvas.transferControlToOffscreen;
if (transfer) canvas.transferControlToOffscreen = function () { kinds.set(this, 'offscreen'); return transfer.apply(this, arguments); };
var listen = EventTarget.prototype.addEventListener;
EventTarget.prototype.addEventListener = function (type) {
  if (/^(?:pointer|mouse|touch)move$/.test(type)) draws = true;
  return listen.apply(this, arguments);
};
// A page can also wire the move handler as a property or an inline attribute.
function moves(e) {
  return !!(e && (e.onpointermove || e.onmousemove || e.ontouchmove));
}
function drawing() {
  if (draws) return true;
  var probes = [window, document, document.documentElement, document.body].concat(
    Array.prototype.slice.call(document.querySelectorAll('canvas'))
  );
  for (var i = 0; i < probes.length; i++) if (moves(probes[i])) return true;
  return !!document.querySelector('[onpointermove], [onmousemove], [ontouchmove]');
}
function box(ctx, l, r, t, b) {
  var m = ctx.getTransform();
  var xs = [m.a * l + m.c * t, m.a * r + m.c * t, m.a * l + m.c * b, m.a * r + m.c * b].map(function (x) { return x + m.e; });
  return { l: Math.min.apply(0, xs), r: Math.max.apply(0, xs), y: m.b * l + m.d * t + m.f, h: Math.abs(m.d * (b - t)) };
}
[window.CanvasRenderingContext2D, window.OffscreenCanvasRenderingContext2D].forEach(function (C) {
  if (!C) return;
  var fillText = C.prototype.fillText;
  C.prototype.fillText = function (s, x, y, max) {
    try {
      var m = this.measureText(s);
      var b = box(this, x - m.actualBoundingBoxLeft, x + (max ? Math.min(max, m.actualBoundingBoxRight) : m.actualBoundingBoxRight), y - m.actualBoundingBoxAscent, y + m.actualBoundingBoxDescent);
      s = String(s).trim();
      if (s.length > 1 && b.y < this.canvas.height && b.y + b.h > 0) {
        var at = drawn.get(s) || { xs: new Set() };
        at.xs.add(Math.round(b.l)); at.b = b; at.w = this.canvas.width; at.c = this.canvas; at.px = parseFloat((/([\d.]+)px/.exec(this.font) || [])[1]) * Math.hypot(this.getTransform().b, this.getTransform().d);
        if (drawn.size < 2000) drawn.set(s, at);
      }
    } catch (e) {}
    return fillText.apply(this, arguments);
  };
});
function name(e) {
  var c = typeof e.className === 'string' ? e.className.trim().split(/\s+/)[0] : '';
  return (e.localName + (e.id ? '#' + e.id : c ? '.' + c : '')).slice(0, 40);
}
function quote(s) { s = s.replace(/\s+/g, ' ').trim(); return '"' + (s.length > 28 ? s.slice(0, 27) + '…' : s) + '"'; }
function shown(e) {
  if (e.checkVisibility && !e.checkVisibility({ checkOpacity: true, checkVisibilityCSS: true })) return false;
  for (var n = e; n; n = n.parentElement) if (n.inert || n.getAttribute('aria-hidden') === 'true') return false;
  return true;
}
// The nearest ancestor that cuts or scrolls x overflow; the page's own is not one.
function clipper(e) {
  for (var n = e.parentElement; n && n !== document.body && n !== document.documentElement; n = n.parentElement) if (getComputedStyle(n).overflowX !== 'visible') return n;
  return null;
}
function opaque(e) {
  var c = getComputedStyle(e);
  for (var n = e; n; n = n.parentElement) if (Number(getComputedStyle(n).opacity) < 0.95) return false;
  if (e instanceof SVGElement) return /^(?:rect|path|circle|ellipse|polygon)$/.test(e.localName) && /^rgb\(/.test(c.fill) && Number(c.fillOpacity) > 0.95;
  if (e.localName === 'img' || e.localName === 'video') return false;
  if (c.clipPath !== 'none' || c.maskImage && c.maskImage !== 'none' || c.mixBlendMode !== 'normal') return false;
  if (/^rgb\(/.test(c.backgroundColor)) return true;
  return /gradient\(/.test(c.backgroundImage) && !/rgba\(|url\(|transparent|\/ /.test(c.backgroundImage);
}
function label(e) { return quote(e.getAttribute('aria-label') || e.textContent || name(e)); }
// The share of b that a covers.
function overlap(a, b) {
  var w = Math.min(a.right, b.right) - Math.max(a.left, b.left);
  var h = Math.min(a.bottom, b.bottom) - Math.max(a.top, b.top);
  return w > 0 && h > 0 ? w * h / (b.width * b.height) : 0;
}
function isBlank(c) {
  // Only 2D pixels can be read back after the frame; no context at all is blank.
  if (kinds.get(c) !== '2d') return !kinds.has(c);
  try {
    var p = new Uint32Array(c.getContext('2d').getImageData(0, 0, c.width, c.height).data.buffer);
    return p.every(function (v) { return v === p[0]; });
  } catch (e) { return false; }
}
function measure() {
  var out = [];
  var W = window.innerWidth;
  var root = document.documentElement;
  var hidden = [root, document.body].some(function (e) { return /hidden|clip/.test(getComputedStyle(e).overflowX); });
  var wide = Math.round(root.scrollWidth - W);
  if (wide > 1 && !hidden) {
    var worst = null;
    var far = W;
    document.querySelectorAll('body *').forEach(function (e) {
      var r = e.getBoundingClientRect();
      if (r.width > 0 && r.right > far + 0.5 && !clipper(e)) { worst = e; far = r.right; }
    });
    out.push('the page is ' + wide + 'px wider than the screen' + (worst ? ' (' + name(worst) + ' is ' + Math.round(worst.getBoundingClientRect().width) + 'px wide)' : ''));
  } else {
    var cut = Array.prototype.filter.call(document.querySelectorAll('button, input, select, textarea, canvas, a[href], [role=button]'), function (e) {
      var r = e.getBoundingClientRect();
      return r.width > 2 && r.height > 2 && r.right > 0 && r.left < W && (r.right > W + 2 || r.left < -2) && shown(e) && !clipper(e) && !(e.localName === 'canvas' && r.width > W && getComputedStyle(e).position !== 'static');
    });
    if (cut.length) out.push('the screen edge cuts off ' + name(cut[0]) + (cut.length > 1 ? ' and ' + (cut.length - 1) + ' more' : ''));
  }
  var walker = document.createTreeWalker(document.body, NodeFilter.SHOW_TEXT);
  var seen = new Set();
  var clipped = '';
  var covered = '';
  for (var n = walker.nextNode(); n && seen.size < 600; n = walker.nextNode()) {
    var e = n.parentElement;
    if (n.data.trim().length < 2 || /^(?:script|style|noscript|template|title|option|textarea)$/.test(e.localName) || !shown(e)) continue;
    seen.add(n);
    var range = document.createRange();
    range.selectNodeContents(n);
    var rects = Array.prototype.filter.call(range.getClientRects(), function (r) { return r.width > 2 && r.height > 2; });
    if (!rects.length) continue;
    var own = getComputedStyle(e);
    var b = e.getBoundingClientRect();
    if (b.width < 3 || b.height < 3 || own.clip !== 'auto' || own.clipPath !== 'none') continue; // visually hidden
    var moving = false;
    for (var a = e; a; a = a.parentElement) if (a.getAnimations && a.getAnimations().length) moving = true;
    if (!clipped && !moving && /hidden|clip/.test(own.overflowX) && own.textOverflow !== 'ellipsis' && rects.some(function (r) { return r.right > b.right - parseFloat(own.borderRightWidth) + 2 || r.left < b.left + parseFloat(own.borderLeftWidth) - 2; })) clipped = 'text ' + quote(n.data) + ' is cut off by ' + name(e);
    if (covered || moving) continue;
    var hits = 0;
    var points = 0;
    var by = null;
    rects.forEach(function (r) {
      [0.1, 0.3, 0.5, 0.7, 0.9].forEach(function (f) {
        var x = r.left + r.width * f;
        var y = r.top + r.height / 2;
        if (x < 0 || y < 0 || x >= W || y >= window.innerHeight) return;
        points++;
        var stack = document.elementsFromPoint(x, y);
        if (stack.indexOf(e) < 0) return; // scrolled out, or not hit-testable
        for (var i = 0; stack[i] !== e; i++) if (!e.contains(stack[i]) && !stack[i].contains(e) && opaque(stack[i])) { hits++; by = stack[i]; return; }
      });
    });
    // A pinned bar over scrolling text is normal.
    for (var p = by; p; p = p.parentElement) if (/fixed|sticky/.test(getComputedStyle(p).position)) hits = 0;
    if (points > 0 && hits / points >= 0.2) covered = 'text ' + quote(n.data) + ' is covered by ' + name(by);
  }
  if (covered) out.push(covered);
  if (clipped) out.push(clipped);
  var spilled = '';
  drawn.forEach(function (d, s) {
    var width = d.b.r - d.b.l;
    var lost = Math.max(-d.b.l, d.b.r - d.w);
    // Fully outside is parked, and a changing x is a ticker.
    if (!spilled && d.xs.size === 1 && d.b.r > 0 && d.b.l < d.w && lost > Math.max(1, Math.min(d.b.h * 0.3, width * 0.1))) spilled = 'text ' + quote(s) + ' drawn on the canvas is cut off at its ' + (d.b.l < 0 && -d.b.l === lost ? 'left' : 'right') + ' edge';
  });
  if (!spilled) document.querySelectorAll('canvas').forEach(function (c) {
    var frame = clipper(c);
    if (spilled || !frame || !shown(c) || !/hidden|clip/.test(getComputedStyle(frame).overflowX)) return;
    var r = c.getBoundingClientRect();
    var f = frame.getBoundingClientRect();
    var x = Math.max(f.left - r.left, r.right - f.right);
    var y = Math.max(f.top - r.top, r.bottom - f.bottom);
    if (r.width > 2 && (x > r.width * 0.03 || y > r.height * 0.03)) spilled = name(c) + ' (' + Math.round(r.width) + 'x' + Math.round(r.height) + ') is cropped by ' + name(frame) + ' (' + Math.round(f.width) + 'x' + Math.round(f.height) + ')';
  });
  if (spilled) out.push(spilled);
  var tiny = '';
  drawn.forEach(function (d, s) {
    if (tiny || !(d.c instanceof HTMLCanvasElement) || !d.c.isConnected || !shown(d.c)) return;
    var size = d.px * d.c.getBoundingClientRect().height / d.c.height;
    if (size > 0 && size < 6) tiny = 'text ' + quote(s) + ' on ' + name(d.c) + ' is only ' + size.toFixed(1) + 'px high on screen, too small to read';
  });
  // Drawn on, but without a size on the page: say that, not "small text".
  drawn.forEach(function (d) {
    if (!(d.c instanceof HTMLCanvasElement) || !d.c.isConnected || !shown(d.c)) return;
    var r = d.c.getBoundingClientRect();
    if (r.width < 10 || r.height < 10) tiny = name(d.c) + ' is only ' + Math.round(r.width) + 'x' + Math.round(r.height) + 'px on the page: set its CSS width and height, or the variables they use';
  });
  if (tiny) out.push(tiny);
  var canvases = Array.prototype.filter.call(document.querySelectorAll('canvas'), function (c) { var r = c.getBoundingClientRect(); return r.width > 60 && r.height > 40 && shown(c); });
  var blank = canvases.filter(isBlank)[0];
  // An empty surface is normal where the user draws on it.
  if (blank && !drawing()) out.push(name(blank) + ' is blank after load: draw its first view at start');
  var keys = Array.prototype.filter.call(document.querySelectorAll('button, [role=button]'), shown);
  var hit = '';
  canvases.forEach(function (c) {
    keys.forEach(function (k) {
      if (hit || k.contains(c)) return;
      var part = overlap(c.getBoundingClientRect(), k.getBoundingClientRect());
      // A button wholly on a canvas is an overlay control.
      if (part > 0.15 && part < 0.85) hit = name(c) + ' overlaps the button ' + label(k);
    });
  });
  keys.forEach(function (k) {
    var r = k.getBoundingClientRect();
    var top = document.elementFromPoint(r.left + r.width / 2, r.top + r.height / 2);
    var other = top && top.closest('button, [role=button]');
    if (!hit && other && other !== k && !k.contains(other) && !other.contains(k)) hit = 'the button ' + label(k) + ' is covered by the button ' + label(other);
  });
  // No need to look at labels once a more direct overlap is found. A role=button
  // may be an SVG element, which has textContent but no innerText.
  var loose = !hit && keys.filter(function (k) {
    var text = k.innerText != null ? k.innerText : k.textContent || '';
    if (!text.trim()) return false;
    var range = document.createRange();
    range.selectNodeContents(k);
    var r = k.getBoundingClientRect();
    return r.width > 8 && Array.prototype.some.call(range.getClientRects(), function (t) { return t.width > 2 && t.height > 2 && (t.right > r.right + 4 || t.left < r.left - 4); });
  });
  if (!hit && loose.length) hit = 'the label of the button ' + label(loose[0]) + ' is wider than the button' + (loose.length > 1 ? ', also on ' + (loose.length - 1) + ' more' : '');
  if (hit) out.push(hit);
  return out;
}
var post = window.parent.postMessage.bind(window.parent);
window.addEventListener('load', function () {
  setTimeout(function () {
    var r;
    try { r = measure(); } catch (e) { r = null; }
    post({ traceLayout: r, width: window.innerWidth }, '*');
  }, 4000);
});
if (document.currentScript) document.currentScript.remove();
})();`;

/** `node -e <unpack> -- <launcher> <ms> <pages>`, run in the isolated copy. */
const LAUNCHER = String.raw`
const fs = require('fs');
const os = require('os');
const path = require('path');
const cp = require('child_process');
const { pathToFileURL } = require('url');
// PROBE is the constant above, never page or user input.
const PROBE = ${JSON.stringify(PROBE)}; // nosemgrep: javascript.lang.security.audit.unknown-value-with-script-tag.unknown-value-with-script-tag
const NOTE = ${JSON.stringify(NOT_JUDGED_PREFIX)};
const SIZES = [[390, 844], [1280, 720]];
function browser() {
  const set = process.env.CHROME_BIN || process.env.CHROME_PATH;
  if (set) return fs.existsSync(set) ? set : '';
  const found = [];
  if (process.platform === 'darwin') {
    for (const n of ['Google Chrome', 'Chromium', 'Microsoft Edge', 'Brave Browser']) for (const d of ['/Applications', path.join(os.homedir(), 'Applications')]) found.push(path.join(d, n + '.app/Contents/MacOS', n));
  } else if (process.platform === 'win32') {
    for (const n of ['Google/Chrome/Application/chrome.exe', 'Chromium/Application/chrome.exe', 'Microsoft/Edge/Application/msedge.exe']) for (const d of [process.env.PROGRAMFILES, process.env['PROGRAMFILES(X86)'], process.env.LOCALAPPDATA]) if (d) found.push(path.join(d, n));
  } else {
    for (const n of ['google-chrome', 'google-chrome-stable', 'chromium', 'chromium-browser', 'microsoft-edge']) for (const d of (process.env.PATH || '').split(':')) if (d) found.push(path.join(d, n));
  }
  return found.find((f) => fs.existsSync(f)) || '';
}
const limit = Number(process.argv[2]);
const pages = process.argv.slice(3);
const bin = browser();
const root = fs.realpathSync('.');
const temp = [];
const profile = fs.mkdtempSync(path.join(os.tmpdir(), 'trace-layout-'));
let child = null;
let done = false;
function stop() {
  if (!child) return;
  try { if (process.platform === 'win32') cp.spawnSync('taskkill', ['/pid', String(child.pid), '/t', '/f'], { windowsHide: true }); else process.kill(-child.pid, 'SIGKILL'); } catch (e) {}
}
function finish(failed, note) {
  if (done) return;
  done = true;
  for (const f of temp) fs.rmSync(f, { force: true });
  const clean = () => { try { fs.rmSync(profile, { recursive: true, force: true, maxRetries: 5, retryDelay: 100 }); } catch (e) {} };
  // A dying browser still writes to its profile: delete it once it is gone.
  if (child && child.pid && child.exitCode === null && child.signalCode === null) child.once('exit', () => setTimeout(clean, 200)); else setTimeout(clean, child ? 200 : 0);
  stop();
  if (failed.length > 0) process.stderr.write(failed.join('\n') + '\n');
  else if (note) process.stdout.write(NOTE + note + '\n');
  process.exitCode = failed.length > 0 ? 1 : 0;
}
function main() {
  if (!bin) return finish([], 'layout, no Chrome, Chromium or Edge found (set CHROME_BIN)');
  const frames = [];
  for (const page of pages) {
    let real = '';
    try { real = fs.realpathSync(page); } catch (e) { continue; }
    if (real.indexOf(root + path.sep) !== 0) continue;
    const html = fs.readFileSync(real, 'utf8');
    const head = /^(?:\s|<!--[\s\S]*?-->|<!doctype[^>]*>|<html\b[^>]*>|<head\b[^>]*>)*/i.exec(html)[0];
    const copy = path.join(path.dirname(real), '.trace-layout-' + process.pid + '-' + temp.length + '.html');
    temp.push(copy);
    fs.writeFileSync(copy, head + '<script>' + PROBE + '</scr' + 'ipt>' + html.slice(head.length), { flag: 'wx' });
    for (const s of SIZES) frames.push({ page: page, size: s, src: pathToFileURL(copy).href });
  }
  if (frames.length === 0) return finish([], '');
  const host = path.join(profile, 'host.html');
  // The result is hex, so nothing the page says can look like markup.
  fs.writeFileSync(host, '<!doctype html><meta charset="utf-8"><body>' + frames.map((f) => '<iframe width="' + f.size[0] + '" height="' + f.size[1] + '" style="border:0;display:block" src="' + f.src + '"></iframe>').join('') +
    '<script>const got={};addEventListener("message",(m)=>{const i=Array.from(document.querySelectorAll("iframe")).findIndex((f)=>f.contentWindow===m.source);if(i>=0&&!(i in got)&&m.data&&"traceLayout" in m.data){got[i]=m.data.traceLayout;' +
    'if(Object.keys(got).length===' + frames.length + ')document.title="trace:"+Array.from(new TextEncoder().encode(JSON.stringify(got)),(b)=>b.toString(16).padStart(2,"0")).join("")+":"}})</scr' + 'ipt>');
  child = cp.spawn(bin, ['--headless=new', '--disable-gpu', '--hide-scrollbars', '--mute-audio', '--no-first-run', '--no-default-browser-check', '--disable-extensions', '--disable-background-networking', '--disable-component-update', '--disable-sync', '--use-mock-keychain',
    '--force-device-scale-factor=1', '--window-size=1400,1000', '--user-data-dir=' + profile, '--proxy-server=http://127.0.0.1:9', '--proxy-bypass-list=<-loopback>', '--host-resolver-rules=MAP * ~NOTFOUND', '--force-webrtc-ip-handling-policy=disable_non_proxied_udp',
    '--virtual-time-budget=9000', '--dump-dom', pathToFileURL(host).href], { stdio: ['ignore', 'pipe', 'ignore'], detached: process.platform !== 'win32', windowsHide: true });
  let text = '';
  const ended = () => {
    const m = /trace:([0-9a-f]+):/.exec(text);
    if (!m) return finish([], 'layout, the browser gave no result');
    let got = {};
    try { got = JSON.parse(Buffer.from(m[1], 'hex').toString('utf8')); } catch (e) {}
    const failed = [];
    const seen = new Set();
    frames.forEach((f, i) => {
      for (const issue of Array.isArray(got[i]) ? got[i] : []) {
        const key = f.page + String(issue).replace(/\d+/g, '');
        if (seen.has(key)) continue;
        seen.add(key);
        failed.push(f.page + ' error at ' + f.size[0] + 'px: ' + String(issue).slice(0, 150));
      }
    });
    finish(failed.slice(0, 8), '');
  };
  const timer = setTimeout(() => finish([], 'layout, the browser did not finish in ' + limit + ' ms'), limit);
  child.on('error', () => { clearTimeout(timer); finish([], 'layout, the browser could not be started'); });
  child.on('close', () => { clearTimeout(timer); ended(); });
  // Chrome helpers can outlive the dump and hold the pipe open.
  child.stdout.on('data', (d) => { text += d; if (/<\/html>/.test(text) || text.length > 5e6) { clearTimeout(timer); ended(); } });
}
try { main(); } catch (e) { finish([], 'layout, ' + String(e && e.message || e).split('\n')[0].slice(0, 120)); }
`;

const PACKED_LAUNCHER = deflateRawSync(LAUNCHER).toString('base64');

/** The command that lays out `pages` (relative paths in the isolated copy). */
export function webLayoutCommand(pages: readonly string[], timeoutMs: number): string[] {
  // Stay well inside the check's own timeout, which would count as a failure.
  const limit = Math.min(MAX_BROWSER_MS, Math.floor(timeoutMs * 0.6));
  return [
    process.execPath,
    '--input-type=commonjs',
    '-e',
    UNPACK,
    '--',
    PACKED_LAUNCHER,
    String(limit),
    ...pages.slice(0, MAX_PAGES),
  ];
}
