import crypto from 'node:crypto';
import fs from 'node:fs';
import path from 'node:path';
import { afterEach, describe, expect, it } from 'vitest';
import { createTmpDir, removeTmpDir } from '../test-utils.js';
import { resolveChecks, runCheck } from '../../src/tools/verification/checks.js';
import { writePack } from '../../src/tools/verification/pack-store.js';
import type { TaskPack } from '../../src/tools/verification/types.js';
import { verifyPatch } from '../../src/tools/verification/verify-patch.js';
import {
  WEB_QUALITY_CHECK_NAME,
  WEB_SOUND_CHECK_NAME,
  detectWebQualityChecks,
} from '../../src/tools/verification/web-checks.js';
import { WEB_LAYOUT_CHECK_NAME } from '../../src/tools/verification/web-layout-check.js';
import { WEB_LOAD_CHECK_NAME } from '../../src/tools/verification/web-load-check.js';
import { compactVerifyFeedback } from '../../src/oneshot/prompt.js';

const dirs: string[] = [];

function tmp(prefix = 'trace-web-quality-'): string {
  const dir = createTmpDir(prefix);
  dirs.push(dir);
  return dir;
}

function writeFile(root: string, rel: string, content: string): void {
  const abs = path.join(root, rel);
  fs.mkdirSync(path.dirname(abs), { recursive: true });
  fs.writeFileSync(abs, content, 'utf8');
}

afterEach(() => {
  for (const dir of dirs.splice(0)) removeTmpDir(dir);
});

const GOOD_HTML =
  '<!doctype html>\n<html lang="en"><head><meta charset="utf-8"><title>Demo</title>' +
  '</head><body><main><h1>Demo</h1><p>A short page used to test the web quality gate.</p>' +
  '<button type="button" aria-label="Do something">Do</button></main></body></html>\n';

function writeCreatePack(
  root: string,
  files: string[],
  checks: TaskPack['checks'] = [],
  optional = false,
): string {
  const packId = `test-${crypto.randomBytes(6).toString('hex')}`;
  writePack(packId, {
    packId,
    task: 'create a page',
    mode: 'create',
    root,
    base: null,
    files: files.map((file) => ({ path: file, status: 'new', content: '', optional })),
    checks: checks ?? [],
    maxAttempts: 3,
    attempts: 0,
    failedAttempts: 0,
    patchContract: {
      files: 'map path -> full new content',
      edits: 'array of {file, old, new}',
    },
    tokenBudget: 3000,
    estimatedTokens: 100,
  } as unknown as TaskPack);
  return packId;
}

function basePack(mode: TaskPack['mode']): TaskPack {
  return {
    packId: 'test-web-pack',
    mode,
    files: [{ path: 'index.html', status: 'new' }],
    checks: [],
    maxAttempts: 3,
  };
}

describe('greenfield web quality check detection', () => {
  it('adds the web-quality check only for create-mode packs with a changed HTML file', () => {
    const root = tmp();
    expect(detectWebQualityChecks([], 30000)).toEqual([]);
    expect(detectWebQualityChecks(['style.css', 'app.js'], 30000)).toEqual([]);
    const checks = detectWebQualityChecks(['index.html', 'style.css', 'app.js'], 30000);
    expect(checks.map((c) => c.name)).toEqual([
      WEB_QUALITY_CHECK_NAME,
      WEB_LOAD_CHECK_NAME,
      WEB_LAYOUT_CHECK_NAME,
    ]);
    expect(checks[0]!.timeoutMs).toBe(30000);

    const create = resolveChecks(basePack('create'), {}, ['index.html', 'style.css'], root);
    expect(create.map((c) => c.name)).toContain(WEB_QUALITY_CHECK_NAME);

    const edit = resolveChecks(basePack('edit'), {}, ['index.html'], root);
    expect(edit.map((c) => c.name)).not.toContain(WEB_QUALITY_CHECK_NAME);
    const understand = resolveChecks(basePack('understand'), {}, ['index.html'], root);
    expect(understand.map((c) => c.name)).not.toContain(WEB_QUALITY_CHECK_NAME);

    const disabledDetection = resolveChecks(
      basePack('create'),
      { run_detected: false, checks: [] },
      ['index.html'],
      root,
    );
    expect(disabledDetection.map((c) => c.name)).not.toContain(WEB_QUALITY_CHECK_NAME);

    const pack: TaskPack = {
      ...basePack('create'),
      checks: [{ name: 'custom-check', command: 'true', timeoutMs: 5000 }],
    };
    const withConfigured = resolveChecks(pack, { checks: [] }, ['index.html'], root);
    expect(withConfigured.map((c) => c.name)).toEqual([
      'custom-check',
      WEB_QUALITY_CHECK_NAME,
      WEB_LOAD_CHECK_NAME,
      WEB_LAYOUT_CHECK_NAME,
    ]);
  });

  it('looks for audio code only when the task asks for a sound', async () => {
    const sound = (task: string) =>
      detectWebQualityChecks(['index.html', 'app.js'], 30000, [], task).find(
        (c) => c.name === WEB_SOUND_CHECK_NAME,
      );
    for (const task of [
      'Create a page',
      'Create a music shop page',
      'Create a phone without a ringtone',
      'Создайте телефон без рингтона',
    ])
      expect(sound(task), task).toBeUndefined();
    const check = sound('Создайте телефон с визуализатором классического рингтона');
    expect(sound('Create a metronome')).toEqual(check);

    const root = tmp();
    writeFile(root, 'index.html', GOOD_HTML);
    writeFile(root, 'app.js', 'const notes = [[659, 125]];\n');
    const silent = await runCheck(check!, root);
    expect(silent.ok).toBe(false);
    expect(silent.failure).toContain('no code plays any');
    writeFile(root, 'app.js', 'const audio = new (window.AudioContext || webkitAudioContext)();\n');
    expect((await runCheck(check!, root)).ok).toBe(true);
  });

  it('passes a complete accessible page and extracts inline script syntax', async () => {
    const root = tmp();
    writeFile(root, 'index.html', GOOD_HTML);
    const [check] = detectWebQualityChecks(['index.html'], 30000);
    const ok = await runCheck(check!, root);
    expect(ok.ok).toBe(true);
    expect(ok.exitCode).toBe(0);

    const singleFile = GOOD_HTML.replace(
      '</body>',
      '<script>const label = "ok"; console.log(label);</script></body>',
    );
    writeFile(root, 'index.html', singleFile);
    expect((await runCheck(check!, root)).ok).toBe(true);
  });

  it('reports concrete structural, accessibility and placeholder failures', async () => {
    const root = tmp();
    const [check] = detectWebQualityChecks(['index.html'], 30000);
    const run = async (html: string) => {
      writeFile(root, 'index.html', html);
      return runCheck(check!, root);
    };

    const missingTitle = await run(GOOD_HTML.replace('<title>Demo</title>', '<title> </title>'));
    expect(missingTitle.ok).toBe(false);
    expect(missingTitle.failure).toContain('missing non-empty <title>');

    const missingHeading = await run(GOOD_HTML.replace('<h1>Demo</h1>', ''));
    expect(missingHeading.ok).toBe(false);
    expect(missingHeading.failure).toContain('missing page heading');

    const missingBody = await run(
      '<!doctype html>\n<html><head><title>Demo</title></head><h1>Demo</h1>' +
        '<p>Enough visible text to pass the text length requirement.</p></html>\n',
    );
    expect(missingBody.ok).toBe(false);
    expect(missingBody.failure).toContain('missing <body> element');

    const externalAsset = await run(
      GOOD_HTML.replace('</head>', '<script src="https://cdn.example.com/app.js"></script></head>'),
    );
    expect(externalAsset.ok).toBe(false);
    expect(externalAsset.failure).toContain('external asset URL in <script>');

    const unlabeled = await run(
      GOOD_HTML.replace(
        '<button type="button" aria-label="Do something">Do</button>',
        '<button type="button"><svg viewBox="0 0 1 1"></svg></button>',
      ),
    );
    expect(unlabeled.ok).toBe(false);
    expect(unlabeled.failure).toContain('interactive <button> has no accessible label or text');

    const todo = await run(GOOD_HTML.replace('</main>', '<!-- TODO polish --></main>'));
    expect(todo.ok).toBe(false);
    expect(todo.failure).toContain('placeholder marker TODO');

    const inlineBad = await run(
      GOOD_HTML.replace('</body>', '<script>const broken = ;</script></body>'),
    );
    expect(inlineBad.ok).toBe(false);
    expect(inlineBad.failure).toContain('inline script syntax error');

    const tiny = await run('<!doctype html>\n<html><body><h1>Hi</h1></body></html>\n');
    expect(tiny.ok).toBe(false);
    expect(tiny.failure).toContain('too little visible text');
  });

  it('scopes CSS checks to changed CSS and HTML style contexts, and catches srcset/poster/unquoted URLs', async () => {
    const root = tmp();
    const [htmlCheck] = detectWebQualityChecks(['index.html', 'style.css'], 30000);
    writeFile(root, 'index.html', GOOD_HTML);
    writeFile(root, 'style.css', 'body { margin: 0; }\n');

    const ok = await runCheck(htmlCheck!, root);
    expect(ok.ok).toBe(true);

    // Inline script URL(...) calls are not CSS and must not be rejected.
    const scriptUrl = GOOD_HTML.replace(
      '</body>',
      '<script>const endpoint = new URL("https://api.example.com/x"); console.log(endpoint);</script></body>',
    );
    writeFile(root, 'index.html', scriptUrl);
    expect((await runCheck(htmlCheck!, root)).ok).toBe(true);

    // Changed .css files are scanned for external @import/url().
    writeFile(root, 'index.html', GOOD_HTML);
    writeFile(root, 'style.css', '@import url("https://fonts.googleapis.com/css2");\n');
    const externalCss = await runCheck(htmlCheck!, root);
    expect(externalCss.ok).toBe(false);
    expect(externalCss.failure).toContain('external CSS @import');

    writeFile(root, 'style.css', 'body { background: url(https://cdn.example.com/bg.png); }\n');
    const cssUrl = await runCheck(htmlCheck!, root);
    expect(cssUrl.ok).toBe(false);
    expect(cssUrl.failure).toContain('external CSS URL');

    writeFile(root, 'style.css', 'body { margin: 0; }\n');
    const styleBlock = await runCheck(
      htmlCheck!,
      (() => {
        writeFile(
          root,
          'index.html',
          GOOD_HTML.replace(
            '</head>',
            '<style>@import "https://fonts.googleapis.com/css2";</style></head>',
          ),
        );
        return root;
      })(),
    );
    expect(styleBlock.ok).toBe(false);
    expect(styleBlock.failure).toContain('external CSS @import (<style>)');

    writeFile(
      root,
      'index.html',
      GOOD_HTML.replace('<main>', '<main style="background: url(https://cdn.example.com/bg.png)">'),
    );
    const styleAttr = await runCheck(htmlCheck!, root);
    expect(styleAttr.ok).toBe(false);
    expect(styleAttr.failure).toContain('external CSS URL (style attribute)');

    writeFile(root, 'index.html', GOOD_HTML);
    const srcset = await runCheck(htmlCheck!, root);
    expect(srcset.ok).toBe(true);

    writeFile(
      root,
      'index.html',
      GOOD_HTML.replace(
        '</main>',
        '<img src="logo.svg" srcset="https://cdn.example.com/logo@2x.png 2x" alt="Logo"></main>',
      ),
    );
    const badSrcset = await runCheck(htmlCheck!, root);
    expect(badSrcset.ok).toBe(false);
    expect(badSrcset.failure).toContain('srcset');

    writeFile(
      root,
      'index.html',
      GOOD_HTML.replace(
        '</main>',
        '<video poster="https://cdn.example.com/poster.png" aria-label="Demo"></video></main>',
      ),
    );
    const badPoster = await runCheck(htmlCheck!, root);
    expect(badPoster.ok).toBe(false);
    expect(badPoster.failure).toContain('poster');

    writeFile(
      root,
      'index.html',
      GOOD_HTML.replace('</head>', '<script src=https://cdn.example.com/app.js></script></head>'),
    );
    const unquoted = await runCheck(htmlCheck!, root);
    expect(unquoted.ok).toBe(false);
    expect(unquoted.failure).toContain('external asset URL in <script>');
  });

  it('accepts valid accessible-name sources: child img alt, unquoted attrs and visible role text', async () => {
    const root = tmp();
    const [check] = detectWebQualityChecks(['index.html'], 30000);
    const run = async (html: string) => {
      writeFile(root, 'index.html', html);
      return runCheck(check!, root);
    };

    const imageLink = await run(
      GOOD_HTML.replace(
        '<button type="button" aria-label="Do something">Do</button>',
        '<a href="/"><img src="logo.svg" alt="Home"></a>',
      ),
    );
    expect(imageLink.ok).toBe(true);

    const unquotedName = await run(
      GOOD_HTML.replace(
        '<button type="button" aria-label="Do something">Do</button>',
        '<button type=button aria-label=Close></button>',
      ),
    );
    expect(unquotedName.ok).toBe(true);

    const roleWithText = await run(
      GOOD_HTML.replace(
        '<button type="button" aria-label="Do something">Do</button>',
        '<div role="button">Save</div>',
      ),
    );
    expect(roleWithText.ok).toBe(true);

    const roleWithImg = await run(
      GOOD_HTML.replace(
        '<button type="button" aria-label="Do something">Do</button>',
        '<div role="button"><img src="save.svg" alt="Save"></div>',
      ),
    );
    expect(roleWithImg.ok).toBe(true);

    const roleUnlabeled = await run(
      GOOD_HTML.replace(
        '<button type="button" aria-label="Do something">Do</button>',
        '<div role="button"></div>',
      ),
    );
    expect(roleUnlabeled.ok).toBe(false);
    expect(roleUnlabeled.failure).toContain('role=button');
  });
});

describe('verify_patch — greenfield web quality gate', () => {
  it('fails a low-quality create patch with concrete feedback, then applies a repaired patch', async () => {
    const root = tmp();
    const packId = writeCreatePack(root, ['index.html']);
    const badHtml = '<!doctype html>\n<html><body><p>Hi</p></body></html>\n';

    const failed = await verifyPatch(
      {
        packId,
        patch: { files: { 'index.html': badHtml } },
        applyOnPass: true,
      },
      { projectRoot: root, config: { verify: { checks: [] } } },
    );
    expect(failed.ok).toBe(false);
    expect(failed.applied).toBe(false);
    expect(failed.next).toBe('fix');
    expect(failed.attempt).toBe(1);
    const webCheck = failed.checks?.find((c) => c.name === WEB_QUALITY_CHECK_NAME);
    expect(webCheck?.ok).toBe(false);
    expect(webCheck?.failure).toContain('missing non-empty <title>');
    expect(fs.existsSync(path.join(root, 'index.html'))).toBe(false);

    const feedback = compactVerifyFeedback(failed);
    expect(feedback).toContain('check failed: web-quality');
    expect(feedback).toContain('missing non-empty <title>');

    const repaired = await verifyPatch(
      {
        packId,
        patch: { files: { 'index.html': GOOD_HTML } },
        applyOnPass: true,
      },
      { projectRoot: root, config: { verify: { checks: [] } } },
    );
    expect(repaired.ok).toBe(true);
    expect(repaired.applied).toBe(true);
    expect(repaired.next).toBe('done');
    expect(repaired.checks?.map((c) => c.name)).toEqual([
      WEB_QUALITY_CHECK_NAME,
      WEB_LOAD_CHECK_NAME,
      WEB_LAYOUT_CHECK_NAME,
    ]);
    expect(repaired.checks?.every((c) => c.ok)).toBe(true);
    expect(fs.readFileSync(path.join(root, 'index.html'), 'utf8')).toBe(GOOD_HTML);
  });

  it('fails a create patch whose changed style.css imports an external stylesheet', async () => {
    const root = tmp();
    const packId = writeCreatePack(root, ['index.html', 'style.css']);
    const result = await verifyPatch(
      {
        packId,
        patch: {
          files: {
            'index.html': GOOD_HTML,
            'style.css': '@import url("https://fonts.googleapis.com/css2?family=Inter");\n',
          },
        },
        applyOnPass: true,
      },
      { projectRoot: root, config: { verify: { checks: [] } } },
    );
    expect(result.ok).toBe(false);
    expect(result.applied).toBe(false);
    const webCheck = result.checks?.find((c) => c.name === WEB_QUALITY_CHECK_NAME);
    expect(webCheck?.ok).toBe(false);
    expect(webCheck?.failure).toContain('external CSS @import');
  });
});

describe('greenfield web app completeness and keyboard use', () => {
  const OFFERED = ['app.js', 'index.html', 'style.css'];

  async function verifyFiles(files: Record<string, string>) {
    const root = tmp();
    // Unnamed greenfield defaults are optional, so no file is required by name.
    const packId = writeCreatePack(root, OFFERED, [], true);
    const result = await verifyPatch(
      { packId, patch: { files }, applyOnPass: true },
      { projectRoot: root, config: { verify: { checks: [] } } },
    );
    return { ok: result.ok, failure: result.checks?.find((c) => !c.ok)?.failure ?? '' };
  }

  const page = (script: string) => ({ 'index.html': GOOD_HTML, 'app.js': script });

  it('rejects a browser script or stylesheet delivered without a page', async () => {
    for (const files of [
      { 'app.js': 'document.body.textContent = "hi";\n' },
      { 'style.css': 'body { margin: 0 }\n' },
    ]) {
      const result = await verifyFiles(files);
      expect(result.ok).toBe(false);
      expect(result.failure).toContain('index.html: missing');
    }
  });

  it('accepts a script with no DOM use and no page', async () => {
    expect((await verifyFiles({ 'app.js': 'console.log("cli");\n' })).ok).toBe(true);
  });

  it.each([
    "window.addEventListener('keydown', e => { if (e.key === 'Enter') go(); e.preventDefault(); });",
    "const KEYS = { ' ': 'ok' };\nfunction onKey(e) { if (!KEYS[e.key]) return; e.preventDefault(); }\ndocument.addEventListener('keydown', onKey);",
    "const KEYS = { Enter: 'ok' };\nwindow.addEventListener('keydown', e => { const k = KEYS[e.key]; if (!k) return; e.preventDefault(); });",
    'document.onkeydown = function (e) { if (e.key === "Enter") { e.preventDefault(); } };',
  ])('rejects a page-wide handler that swallows Enter/Space: %s', async (script) => {
    const result = await verifyFiles(page(script));
    expect(result.ok).toBe(false);
    expect(result.failure).toContain('focused buttons');
  });

  it.each([
    "window.addEventListener('keydown', e => { if (e.target.closest('button') && e.key === 'Enter') return; e.preventDefault(); });",
    "document.addEventListener('keydown', e => { if (e.key.startsWith('Arrow')) e.preventDefault(); });",
    "const input = document.querySelector('input');\ninput.addEventListener('keydown', e => { if (e.key === 'Enter') e.preventDefault(); });",
  ])('accepts keyboard handling that leaves buttons usable: %s', async (script) => {
    expect((await verifyFiles(page(script))).ok).toBe(true);
  });

  const linking = (head: string) => GOOD_HTML.replace('</head>', head + '</head>');

  it('rejects a page whose local script or stylesheet was never written', async () => {
    const result = await verifyFiles({
      'index.html': linking(
        '<link rel="stylesheet" href="style.css"><script src="./app.js?v=1" defer></script>',
      ),
    });
    expect(result.ok).toBe(false);
    expect(result.failure).toContain('missing local file style.css');
    expect(result.failure).toContain('missing local file ./app.js');
  });

  it('accepts references that are delivered or are not local files', async () => {
    const result = await verifyFiles({
      'index.html': linking(
        '<link rel="stylesheet" href="/style.css"><link rel="icon" href="favicon.ico">' +
          '<script src="js/app%20main.js#x"></script><script src="data:text/javascript,0"></script>' +
          '<!-- <script src="old.js"></script> -->',
      ),
      'style.css': 'body { margin: 0 }\n',
      'js/app main.js': 'console.log(1);\n',
    });
    expect(result).toEqual({ ok: true, failure: '' });
  });
});
