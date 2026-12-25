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
 *   - social controls (button/a/input/select/textarea/[role]) with an
 *     accessible name (aria-label/aria-labelledby/title/alt/placeholder/
 *     value/label-for or visible text);
 *   - no external asset/CDN URLs in script/link/img/iframe/audio/video/source/
 *     object/embed tags or CSS url()/@import;
 *   - no TODO/FIXME/XXX/PLACEHOLDER markers or lorem ipsum placeholder text.
 *
 * It explicitly does NOT prove rendered layout/viewport fit, visual quality,
 * interaction/behaviour, audio, canvas output or accessibility beyond the
 * static label heuristic — those need a real browser probe.
 */
import { normalizeRelPath } from './patch-plan.js';

export const WEB_QUALITY_CHECK_NAME = 'web-quality';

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
const files = process.argv.slice(1);
const issues = [];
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
function checkInlineScripts(file, html) {
  const re = /<script\b([^>]*)>([\s\S]*?)<\/script>/gi;
  let m;
  while ((m = re.exec(html)) !== null) {
    const attrs = m[1] || '';
    const code = m[2] || '';
    if (/\bsrc\s*=/i.test(attrs)) continue;
    const typeMatch = /type\s*=\s*["']?([^"'\s>]+)/i.exec(attrs);
    const type = typeMatch ? typeMatch[1].toLowerCase() : '';
    if (type && !/(javascript|ecmascript|module)/.test(type)) continue;
    if (!code.trim()) continue;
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
function checkControls(file, html) {
  let scan = html
    .replace(/<!--[\s\S]*?-->/g, ' ')
    .replace(/<(script|style|template|noscript)\b[^>]*>[\s\S]*?<\/\1>/gi, ' ');
  const labelIds = {};
  const labelRe = /<label\b([^>]*)>/gi;
  let lm;
  while ((lm = labelRe.exec(scan)) !== null) {
    const fm = /for\s*=\s*["']([^"']+)["']/i.exec(lm[1] || '');
    if (fm) labelIds[fm[1]] = true;
  }
  scan = scan.replace(/<label\b[^>]*>[\s\S]*?<\/label>/gi, ' ');
  function hasName(attrs) {
    if (/\baria-label\s*=\s*["'][^"']*[^"'\s][^"']*["']/i.test(attrs)) return true;
    if (/\baria-labelledby\s*=\s*["'][^"']+["']/i.test(attrs)) return true;
    if (/\btitle\s*=\s*["'][^"']+["']/i.test(attrs)) return true;
    if (/\balt\s*=\s*["'][^"']+["']/i.test(attrs)) return true;
    if (/\bplaceholder\s*=\s*["'][^"']+["']/i.test(attrs)) return true;
    if (/\bvalue\s*=\s*["'][^"']+["']/i.test(attrs)) return true;
    const idm = /\bid\s*=\s*["']([^"']+)["']/i.exec(attrs);
    if (idm && labelIds[idm[1]]) return true;
    return false;
  }
  const pairRe = /<(button|a)\b([^>]*)>([\s\S]*?)<\/\1>/gi;
  let pm;
  while ((pm = pairRe.exec(scan)) !== null) {
    const tag = pm[1].toLowerCase();
    const attrs = pm[2] || '';
    if (tag === 'a' && !/\bhref\s*=/i.test(attrs)) continue;
    const text = stripTags(pm[3] || '').replace(/\s+/g, ' ').trim();
    if (text.length === 0 && !hasName(attrs)) add(file, 'interactive <' + tag + '> has no accessible label or text');
  }
  const tagRe = /<([a-zA-Z][\w:-]*)((?:\s+[^\s"'<>\/=]+(?:\s*=\s*(?:"[^"]*"|'[^']*'|[^\s"'=<>]+))?)*)\s*\/?>/g;
  let tm;
  while ((tm = tagRe.exec(scan)) !== null) {
    const name = tm[1].toLowerCase();
    const attrs = tm[2] || '';
    const roleM = /\brole\s*=\s*["']?([^"'\s>]+)/i.exec(attrs);
    const role = roleM ? roleM[1].toLowerCase() : '';
    const isControl =
      name === 'select' ||
      name === 'textarea' ||
      (name === 'input' && !/type\s*=\s*["']?hidden/i.test(attrs)) ||
      /^(button|link|checkbox|tab|menuitem|option|switch|textbox|combobox)$/.test(role);
    if (!isControl) continue;
    if (!hasName(attrs)) add(file, 'interactive <' + name + '> has no accessible label');
  }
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
  const assetRe = /<(script|link|img|iframe|audio|video|source|object|embed)\b([^>]*)>/gi;
  let am;
  while ((am = assetRe.exec(html)) !== null) {
    const tag = am[1].toLowerCase();
    const attrs = am[2] || '';
    if (tag === 'link') {
      const rel = /\brel\s*=\s*["']?([^"'\s>]+)/i.exec(attrs);
      if (rel && /^(canonical|alternate|preconnect|dns-prefetch|license|author|me|next|prev)$/i.test(rel[1])) continue;
    }
    const url = /(?:src|href|data)\s*=\s*["']\s*((?:https?:)?\/\/[^"'\s]+)/i.exec(attrs);
    if (url) add(file, 'external asset URL in <' + tag + '>: ' + url[1].slice(0, 80));
  }
  if (/url\(\s*["']?\s*(?:https?:)?\/\//i.test(html)) add(file, 'external CSS URL');
  if (/@import\s+(?:url\()?\s*["']https?:/i.test(html)) add(file, 'external CSS @import');
  checkInlineScripts(file, html);
  checkControls(file, html);
}
for (const file of files) {
  const text = read(file);
  if (text === null) continue;
  scanMarkers(file, text);
  if (/\.html?$/i.test(file)) checkHtml(file, text);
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
 * Build the greenfield web quality check for a patch's changed web files.
 * Returns no check unless at least one changed file is HTML, so non-HTML
 * create tasks keep their existing check set.
 */
export function detectWebQualityChecks(
  changedFiles: readonly string[],
  defaultTimeout: number,
): WebQualityCheck[] {
  const changed = changedFiles
    .map((file) => normalizeRelPath(file) ?? file)
    .filter((file) => WEB_FILE_RE.test(file));
  if (!changed.some((file) => HTML_FILE_RE.test(file))) return [];
  const targets = [...new Set(changed)];
  return [
    {
      name: WEB_QUALITY_CHECK_NAME,
      command: [
        process.execPath,
        '--input-type=commonjs',
        '-e',
        WEB_QUALITY_SCRIPT,
        '--',
        ...targets,
      ],
      timeoutMs: defaultTimeout,
    },
  ];
}
