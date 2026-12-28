/**
 * Deterministic, dependency-free greenfield web quality gate for `verify_patch`.
 *
 * The check runs one self-contained Node script (no installs, no browser) over
 * the changed web files in the isolated copy. It proves static/structural
 * correctness only:
 *   - HTML document structure: doctype, <html>, <body>, non-empty <title>,
 *     a heading, and a minimum amount of visible text;
 *   - inline <script> syntax (classic scripts via vm.Script, module scripts
 *     via `node --check`) — including single-file apps that have no separate
 *     .js file for the normal syntax check;
 *   - accessible names on controls: button/a/input/select/textarea and
 *     interactive role elements (aria-label/aria-labelledby/title/alt/
 *     placeholder/value/label-for, visible text, or child img alt);
 *   - no external asset/CDN URLs in script/link/img/iframe/audio/video/source/
 *     object/embed/track tags (src/href/data/poster/srcset and unquoted forms),
 *     and no external CSS url()/@import in changed .css files or HTML style
 *     contexts (<style> blocks and style attributes);
 *   - no TODO/FIXME/XXX/PLACEHOLDER markers or lorem ipsum placeholder text;
 *   - a page that loads the delivered browser script or stylesheet, when the
 *     pack offered index.html;
 *   - local script and stylesheet references that point at existing files;
 *   - no page-wide keydown handler that cancels Enter/Space on focused buttons.
 * A second script, `web-sound`, looks for audio code when the task asks for a
 * ringtone, melody or the like.
 *
 * It explicitly does NOT prove rendered layout/viewport fit, visual quality,
 * interaction/behaviour, audio, canvas output or accessibility beyond the
 * static label heuristic. Two companion checks cover part of that:
 * `web-load-check.ts` runs the page's scripts and fails on an uncaught error at
 * load, and `web-layout-check.ts` lays the page out in an installed browser.
 */
import { normalizeRelPath } from './patch-plan.js';
import { WEB_LAYOUT_CHECK_NAME, webLayoutCommand } from './web-layout-check.js';
import { WEB_LOAD_CHECK_NAME, webLoadCommand } from './web-load-check.js';

export const WEB_QUALITY_CHECK_NAME = 'web-quality';
export const WEB_SOUND_CHECK_NAME = 'web-sound';

/** Tasks for something that is heard. A plain "audio" or "music" may be a list or a shop. */
const SOUND_TASK_RE =
  /ring ?tones?\b|melod(?:y|ies)\b|sound effects?\b|metronome|synthesi[sz]er|drum machine|рингтон|мелоди|звуков\S* эффект|метроном|синтезатор/iu;
const SILENT_TASK_RE =
  /\b(?:no|without|muted?|silent)\b[^.]{0,20}(?:sound|audio|ring ?tone|melod)|без\s+(?:звук|мелоди|рингтон)/iu;
const WEB_SOUND_SCRIPT = String.raw`
const req = require;
const fs = req('fs');
const plays = /AudioContext|\bnew\s+Audio\b|<audio\b|createElement\(\s*["']audio/;
if (!process.argv.slice(1).some((f) => fs.existsSync(f) && plays.test(fs.readFileSync(f, 'utf8')))) {
  process.stderr.write('error: the task asks for sound but no code plays any. On the click or key press create an AudioContext and play each note with an oscillator and a gain envelope\n');
  process.exit(1);
}
`;

const WEB_FILE_RE = /\.(?:html?|css|mjs|cjs|js)$/i;
const HTML_FILE_RE = /\.html?$/i;

/**
 * Dependency-free check script executed as `node -e <script> -- <files>` in
 * the isolated copy. Kept free of backticks/`${}` so it embeds cleanly with
 * `String.raw`; plain CommonJS so it works regardless of the project's
 * package.json module type.
 */
const WEB_QUALITY_SCRIPT = String.raw`
const req = require;
const fs = req('fs');
const vm = req('vm');
const path = req('path');
const os = req('os');
const cp = req('child_process');
const args = process.argv.slice(1);
const files = args.filter((a) => a.indexOf('--page=') !== 0);
const offeredPage = args.filter((a) => a.indexOf('--page=') === 0).map((a) => a.slice(7))[0];
const scripts = [];
let hasButtons = false;
const issues = [];
const INTERACTIVE_ROLE_RE = /^(button|link|checkbox|tab|menuitem|option|switch|textbox|combobox)$/;
const EXTERNAL_URL_RE = /^(?:https?:)?\/\//i;
function add(file, msg) { if (issues.length < 40) issues.push(file + ': ' + msg); }
function read(file) { try { return fs.readFileSync(file, 'utf8'); } catch (e) { add(file, 'cannot read file'); return null; } }
function stripTags(s) { return String(s).replace(/<[^>]*>/g, ' ').replace(/&[a-z#0-9]+;/gi, ' '); }
function scanMarkers(file, text) {
  const m = text.match(/\b(?:TODO|FIXME|XXX|PLACEHOLDER)\b/);
  if (m) add(file, 'placeholder marker ' + m[0] + ' left in source');
  if (/lorem ipsum/i.test(text)) add(file, 'lorem ipsum placeholder text left in source');
}
function oneLine(s) {
  const parts = String(s || '').split(/\r?\n/).map((x) => x.trim()).filter((x) => x.length > 0);
  return (parts[0] || 'syntax error').slice(0, 140);
}
function parseAttrs(raw) {
  const attrs = {};
  const re = /([^\s"'<>\/=]+)(?:\s*=\s*(?:"([^"]*)"|'([^']*)'|([^\s"'=<>]+)))?/g;
  let m;
  while ((m = re.exec(raw || '')) !== null) {
    const key = m[1].toLowerCase();
    if (Object.prototype.hasOwnProperty.call(attrs, key)) continue;
    attrs[key] = m[2] !== undefined ? m[2] : m[3] !== undefined ? m[3] : m[4] !== undefined ? m[4] : '';
  }
  return attrs;
}
function isExternalUrl(value) { return EXTERNAL_URL_RE.test(String(value || '').trim()); }
function externalUrlInSrcset(value) {
  const parts = String(value || '').split(',');
  for (const part of parts) {
    const url = part.trim().split(/\s+/)[0] || '';
    if (url && isExternalUrl(url)) return url;
  }
  return '';
}
function inlineImgAlt(inner) {
  const alts = [];
  const re = /<img\b([^>]*)>/gi;
  let m;
  while ((m = re.exec(inner || '')) !== null) {
    const attrs = parseAttrs(m[1] || '');
    if (attrs.alt && attrs.alt.trim()) alts.push(attrs.alt.trim());
  }
  return alts.join(' ');
}
function accessibleText(inner) {
  return (stripTags(inner || '') + ' ' + inlineImgAlt(inner)).replace(/\s+/g, ' ').trim();
}
function checkInlineScripts(file, html) {
  const re = /<script\b([^>]*)>([\s\S]*?)<\/script>/gi;
  let m;
  while ((m = re.exec(html)) !== null) {
    const attrs = parseAttrs(m[1] || '');
    const code = m[2] || '';
    if (typeof attrs.src === 'string') continue;
    const type = (attrs.type || '').toLowerCase();
    if (type && !/(javascript|ecmascript|module)/.test(type)) continue;
    if (!code.trim()) continue;
    scripts.push({ file: file, code: code });
    if (type === 'module') {
      const tmp = path.join(os.tmpdir(), 'trace-web-check-' + process.pid + '-' + Math.random().toString(36).slice(2) + '.mjs');
      try {
        fs.writeFileSync(tmp, code);
        const r = cp.spawnSync(process.execPath, ['--check', tmp], { encoding: 'utf8' });
        if (r.status !== 0) add(file, 'inline module script syntax error: ' + oneLine(r.stderr || r.stdout));
      } catch (e) {
        add(file, 'inline module script check failed: ' + oneLine(e && e.message || e));
      } finally {
        try { fs.unlinkSync(tmp); } catch (e) {}
      }
    } else {
      try {
        new vm.Script(code, { filename: file + '#inline-script' });
      } catch (e) {
        add(file, 'inline script syntax error: ' + oneLine(e && e.message || e));
      }
    }
  }
}
function checkCss(file, css, where) {
  const label = where ? ' (' + where + ')' : '';
  if (/url\(\s*["']?\s*(?:https?:)?\/\//i.test(css)) add(file, 'external CSS URL' + label);
  if (/@import\s+(?:url\()?\s*["']?(?:https?:)?\/\//i.test(css)) add(file, 'external CSS @import' + label);
}
function checkControls(file, html) {
  let scan = html
    .replace(/<!--[\s\S]*?-->/g, ' ')
    .replace(/<(script|style|template|noscript)\b[^>]*>[\s\S]*?<\/\1>/gi, ' ');
  const labelIds = {};
  const labelRe = /<label\b([^>]*)>/gi;
  let lm;
  while ((lm = labelRe.exec(scan)) !== null) {
    const labelAttrs = parseAttrs(lm[1] || '');
    if (labelAttrs.for) labelIds[labelAttrs.for] = true;
  }
  scan = scan.replace(/<label\b[^>]*>[\s\S]*?<\/label>/gi, ' ');
  function hasName(attrs) {
    for (const key of ['aria-label', 'aria-labelledby', 'title', 'alt', 'placeholder', 'value']) {
      if (typeof attrs[key] === 'string' && attrs[key].trim().length > 0) return true;
    }
    if (attrs.id && labelIds[attrs.id]) return true;
    return false;
  }
  const pairRe = /<(button|a)\b([^>]*)>([\s\S]*?)<\/\1>/gi;
  let pm;
  while ((pm = pairRe.exec(scan)) !== null) {
    const tag = pm[1].toLowerCase();
    const attrs = parseAttrs(pm[2] || '');
    if (tag === 'a' && typeof attrs.href !== 'string') continue;
    const text = accessibleText(pm[3] || '');
    if (text.length === 0 && !hasName(attrs)) {
      add(file, 'interactive <' + tag + '> has no accessible label or text');
    }
  }
  const tagRe = /<([a-zA-Z][\w:-]*)((?:\s+[^\s"'<>\/=]+(?:\s*=\s*(?:"[^"]*"|'[^']*'|[^\s"'=<>]+))?)*)\s*\/?>/g;
  let tm;
  while ((tm = tagRe.exec(scan)) !== null) {
    const name = tm[1].toLowerCase();
    if (name === 'button' || name === 'a') continue;
    const attrs = parseAttrs(tm[2] || '');
    const hiddenInput = name === 'input' && /^hidden$/i.test(attrs.type || '');
    const isNativeControl =
      name === 'select' || name === 'textarea' || (name === 'input' && !hiddenInput);
    if (isNativeControl) {
      if (!hasName(attrs)) add(file, 'interactive <' + name + '> has no accessible label');
      continue;
    }
    // Non-native elements with an interactive role: visible content
    // (including descendant img alt) or an explicit accessible name passes.
    const role = (attrs.role || '').toLowerCase();
    if (!INTERACTIVE_ROLE_RE.test(role)) continue;
    const selfClosing = /\/>$/.test(tm[0]);
    let inner = '';
    if (!selfClosing) {
      const rest = scan.slice(tagRe.lastIndex);
      const closeRe = new RegExp('</' + name + '\\s*>', 'i');
      const closeMatch = closeRe.exec(rest);
      inner = closeMatch ? rest.slice(0, closeMatch.index) : '';
    }
    const text = accessibleText(inner);
    if (text.length === 0 && !hasName(attrs)) {
      add(file, 'interactive <' + name + ' role=' + role + '> has no accessible label or text');
    }
  }
}
// A referenced script or stylesheet that does not exist leaves the page dead.
function checkLocalRef(file, ref) {
  const clean = String(ref || '').trim().split(/[?#]/)[0];
  // Skip URLs with a scheme or host (reported elsewhere) and template syntax.
  if (!clean || /^(?:[a-z][a-z0-9+.-]*:|\/\/)|[{}<>$]/i.test(clean)) return;
  let target = clean;
  try { target = decodeURIComponent(clean); } catch (e) {}
  // "/x" is relative to whatever serves the page: the root, public/ or its folder.
  const rooted = target.charAt(0) === '/';
  const rel = target.replace(/^\/+/, '');
  const bases = rooted ? ['.', 'public', path.dirname(file)] : [path.dirname(file)];
  if (!bases.some((base) => fs.existsSync(path.join(base, rel)))) add(file, 'missing local file ' + clean.slice(0, 80) + ': write it or remove the reference');
}
function checkHtml(file, html) {
  if (!/<!doctype\s+html/i.test(html)) add(file, 'missing <!doctype html>');
  if (!/<html[\s>]/i.test(html)) add(file, 'missing <html> element');
  if (!/<body[\s>]/i.test(html)) add(file, 'missing <body> element');
  const title = /<title[^>]*>([\s\S]*?)<\/title>/i.exec(html);
  if (!title || stripTags(title[1]).replace(/\s+/g, ' ').trim().length === 0) add(file, 'missing non-empty <title>');
  const heading = /<h[1-6][^>]*>([\s\S]*?)<\/h[1-6]>/i.exec(html);
  const headingText = heading ? stripTags(heading[1]).replace(/\s+/g, ' ').trim() : '';
  const roleHeading = /<[^>]+\brole\s*=\s*["']?heading["']?[^>]*>/i.test(html);
  if (headingText.length === 0 && !roleHeading) add(file, 'missing page heading (h1-h6)');
  const visible = html
    .replace(/<!--[\s\S]*?-->/g, ' ')
    .replace(/<head\b[^>]*>[\s\S]*?<\/head>/gi, ' ')
    .replace(/<(script|style|template|noscript|svg)\b[^>]*>[\s\S]*?<\/\1>/gi, ' ')
    .replace(/<[^>]+>/g, ' ')
    .replace(/&[a-z#0-9]+;/gi, ' ')
    .replace(/\s+/g, ' ')
    .trim();
  if (visible.length < 20) add(file, 'too little visible text (' + visible.length + ' chars; need at least 20)');
  const markup = html
    .replace(/<!--[\s\S]*?-->/g, ' ')
    .replace(/(<script\b[^>]*>)[\s\S]*?(<\/script>)/gi, '$1$2')
    .replace(/(<style\b[^>]*>)[\s\S]*?(<\/style>)/gi, '$1$2');
  const noScripts = html
    .replace(/<!--[\s\S]*?-->/g, ' ')
    .replace(/<script\b[^>]*>[\s\S]*?<\/script>/gi, ' ');
  const assetRe = /<(script|link|img|iframe|audio|video|source|object|embed|track|input)\b([^>]*)>/gi;
  let am;
  while ((am = assetRe.exec(markup)) !== null) {
    const tag = am[1].toLowerCase();
    const attrs = parseAttrs(am[2] || '');
    if (tag === 'input' && !/^image$/i.test(attrs.type || '')) continue;
    if (tag === 'link') {
      const rel = (attrs.rel || '').toLowerCase();
      if (rel && /^(canonical|alternate|preconnect|dns-prefetch|license|author|me|next|prev)$/.test(rel)) continue;
    }
    const stylesheet = tag === 'link' && /(?:^|\s)stylesheet(?:\s|$)/i.test(attrs.rel || '');
    if (!/<base\b/i.test(markup) && (tag === 'script' || stylesheet)) {
      checkLocalRef(file, tag === 'script' ? attrs.src : attrs.href);
    }
    for (const key of ['src', 'href', 'data', 'poster', 'background']) {
      if (typeof attrs[key] === 'string' && isExternalUrl(attrs[key])) {
        add(file, 'external asset URL in <' + tag + '>: ' + attrs[key].slice(0, 80));
      }
    }
    for (const key of ['srcset', 'imagesrcset']) {
      if (typeof attrs[key] === 'string') {
        const bad = externalUrlInSrcset(attrs[key]);
        if (bad) add(file, 'external asset URL in <' + tag + ' ' + key + '>: ' + bad.slice(0, 80));
      }
    }
  }
  const styleBlockRe = /<style\b[^>]*>([\s\S]*?)<\/style>/gi;
  let sm;
  while ((sm = styleBlockRe.exec(noScripts)) !== null) checkCss(file, sm[1] || '', '<style>');
  const openTagRe = /<[a-zA-Z][^>]*>/g;
  let tg;
  while ((tg = openTagRe.exec(markup)) !== null) {
    const match = /^<([a-zA-Z][\w:-]*)([\s\S]*?)\/?>$/.exec(tg[0]);
    if (!match) continue;
    const attrs = parseAttrs(match[2] || '');
    if (typeof attrs.style === 'string' && attrs.style.length > 0) {
      checkCss(file, attrs.style, 'style attribute');
    }
  }
  checkInlineScripts(file, html);
  checkControls(file, html);
}
// The body of the handler that starts at "from": inline, or a named function.
function handlerBody(code, from) {
  let rest = code.slice(from);
  const named = /^\s*([A-Za-z_$][\w$]*)\s*[),;\n]/.exec(rest);
  if (named) {
    const n = named[1].replace(/\$/g, '\\$');
    const def = new RegExp('(?:function\\s+' + n + '\\s*(?=\\()|\\b' + n + '\\s*=\\s*(?=function\\b|\\(|[\\w$]+\\s*=>))').exec(code);
    if (!def) return '';
    rest = code.slice(def.index + def[0].length);
  }
  const head = /^\s*(?:async\s*)?(?:(?:function\b[^(]*)?\([^)]*\)\s*(?:=>)?|[A-Za-z_$][\w$]*\s*=>)\s*\{/.exec(rest);
  if (!head) return '';
  let depth = 1;
  let i = head[0].length;
  for (; i < rest.length && depth > 0; i++) {
    if (rest[i] === '{') depth++;
    else if (rest[i] === '}') depth--;
  }
  return rest.slice(head[0].length, i);
}
// Cancelling keydown for Enter/Space page-wide also cancels the click of a
// focused button, so the handler has to look at where the key was pressed.
function checkKeyboard() {
  if (!hasButtons && !scripts.some((s) => /createElement\(\s*["']button/.test(s.code))) return;
  if (!scripts.some((s) => /["'](?:Enter| |Space|Spacebar)["']|\bEnter\s*:/.test(s.code))) return;
  for (const script of scripts) {
    const re = /(?:\b(?:window|document|document\.body)\s*\.\s*|(?<![.\w$]))(?:addEventListener\s*\(\s*["']keydown["']\s*,|onkeydown\s*=(?!=))/g;
    while (re.exec(script.code) !== null) {
      const body = handlerBody(script.code, re.lastIndex);
      if (!/preventDefault\s*\(/.test(body)) continue;
      // Arrow-only handler: no activation key named and no key table lookup.
      if (/Arrow/.test(body) && !/["'](?:Enter| |Space|Spacebar)["']|\[\s*\w+\.(?:key|code)\s*\]/.test(body)) continue;
      if (/\.target\b|\btarget\s*[,}]|activeElement|composedPath|HTMLButtonElement|tagName/.test(body)) continue;
      add(script.file, 'page-wide keydown handler cancels Enter/Space, so focused buttons cannot be pressed from the keyboard; ' +
        'return early when event.target is a button and the key is Enter or Space');
      return;
    }
  }
}
for (const file of files) {
  const text = read(file);
  if (text === null) continue;
  scanMarkers(file, text);
  if (/\.[mc]?js$/i.test(file)) scripts.push({ file: file, code: text });
  if (/<button\b/i.test(text)) hasButtons = true;
  if (/\.html?$/i.test(file)) checkHtml(file, text);
  else if (/\.css$/i.test(file)) checkCss(file, text);
}
checkKeyboard();
if (offeredPage && !fs.existsSync(offeredPage)) {
  const needsPage = files.some((f) => /\.css$/i.test(f)) ||
    scripts.some((s) => /\b(?:document|window)\s*\./.test(s.code));
  if (needsPage) add(offeredPage, 'missing: the browser script/stylesheet has no page to load it; return the complete app');
}
if (issues.length > 0) {
  process.stderr.write(issues.slice(0, 12).join('\n') + (issues.length > 12 ? '\n(+' + (issues.length - 12) + ' more)' : '') + '\n');
  process.exit(1);
}
process.exit(0);
`;

export interface WebQualityCheck {
  name: string;
  command: string[];
  timeoutMs: number;
}

/**
 * Build the greenfield web checks (static quality, page load, then layout) for a patch's changed web files.
 * Returns no check unless a changed file is HTML, or the pack offered
 * index.html and the patch changes a script or stylesheet without any page.
 */
export function detectWebQualityChecks(
  changedFiles: readonly string[],
  defaultTimeout: number,
  packFiles: readonly string[] = [],
  task = '',
): WebQualityCheck[] {
  const changed = changedFiles
    .map((file) => normalizeRelPath(file) ?? file)
    .filter((file) => WEB_FILE_RE.test(file));
  const hasPage = changed.some((file) => HTML_FILE_RE.test(file));
  // Only the default greenfield names: other names (a userscript, a content
  // script) do not promise a page of their own.
  const pageOwed =
    !hasPage &&
    packFiles.includes('index.html') &&
    changed.some((file) => file === 'app.js' || file === 'style.css');
  if (!hasPage && !pageOwed) return [];
  const targets = [...new Set(changed)];
  const pages = hasPage ? targets.filter((file) => HTML_FILE_RE.test(file)) : ['index.html'];
  return [
    {
      name: WEB_QUALITY_CHECK_NAME,
      command: [
        process.execPath,
        '--input-type=commonjs',
        '-e',
        WEB_QUALITY_SCRIPT,
        '--',
        ...(pageOwed ? ['--page=index.html'] : []),
        ...targets,
      ],
      timeoutMs: defaultTimeout,
    },
    ...(SOUND_TASK_RE.test(task) && !SILENT_TASK_RE.test(task)
      ? [
          {
            name: WEB_SOUND_CHECK_NAME,
            command: [
              process.execPath,
              '--input-type=commonjs',
              '-e',
              WEB_SOUND_SCRIPT,
              '--',
              ...targets,
            ],
            timeoutMs: defaultTimeout,
          },
        ]
      : []),
    {
      name: WEB_LOAD_CHECK_NAME,
      command: webLoadCommand(pages, defaultTimeout),
      timeoutMs: defaultTimeout,
    },
    {
      name: WEB_LAYOUT_CHECK_NAME,
      command: webLayoutCommand(pages, defaultTimeout),
      timeoutMs: defaultTimeout,
    },
  ];
}
