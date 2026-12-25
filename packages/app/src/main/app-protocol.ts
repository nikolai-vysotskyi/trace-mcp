/**
 * The desktop app's renderer is served from a registered custom scheme instead
 * of `file://`.
 *
 * Two reasons, both security:
 *
 * 1. `file://` documents send `Origin: null` on cross-origin requests, which
 *    the daemon must not accept (any web page can forge a request from a
 *    sandboxed iframe and present the same origin).
 * 2. A standard, secure scheme gives the renderer a real tuple origin
 *    (`trace-app://app`) that the daemon's boundary can allow-list, plus a
 *    normal CORS preflight path for the authenticated app channel.
 */
import { net, protocol } from 'electron';
import fs from 'node:fs';
import path from 'node:path';
import { pathToFileURL } from 'node:url';

export const APP_SCHEME = 'trace-app';
export const APP_HOST = 'app';
export const APP_RENDERER_ORIGIN = `${APP_SCHEME}://${APP_HOST}`;
export const APP_RENDERER_URL = `${APP_RENDERER_ORIGIN}/index.html`;

/** Must run before `app.whenReady()` so the scheme is privileged on first load. */
export function registerAppScheme(): void {
  protocol.registerSchemesAsPrivileged([
    {
      scheme: APP_SCHEME,
      privileges: {
        standard: true,
        secure: true,
        supportFetchAPI: true,
        corsEnabled: true,
        stream: true,
      },
    },
  ]);
}

/** Serve the built renderer from `trace-app://app/<path>` with path containment. */
export function serveAppProtocol(rendererRoot: string): void {
  const root = path.resolve(rendererRoot);
  const rootPrefix = root.endsWith(path.sep) ? root : `${root}${path.sep}`;
  protocol.handle(APP_SCHEME, async (request) => {
    let url: URL;
    try {
      url = new URL(request.url);
    } catch {
      return new Response('Bad request', { status: 400 });
    }
    if (url.host !== APP_HOST) {
      return new Response('Not found', { status: 404 });
    }
    let pathname: string;
    try {
      pathname = decodeURIComponent(url.pathname);
    } catch {
      return new Response('Bad request', { status: 400 });
    }
    const relative = pathname.replace(/^\/+/, '') || 'index.html';
    const target = path.resolve(root, relative);
    if (target !== root && !target.startsWith(rootPrefix)) {
      return new Response('Forbidden', { status: 403 });
    }
    if (!fs.existsSync(target) || !fs.statSync(target).isFile()) {
      return new Response('Not found', { status: 404 });
    }
    return net.fetch(pathToFileURL(target).toString());
  });
}
