/**
 * Client-call scanner: HTTP call extraction for cross-project API linking.
 *
 * Regression for the real-world Nuxt→Laravel case where most calls go through a
 * `$fetch.create` plugin (`$api(...)`) or a `useApiFetch` composable wrapper, and
 * paths are frequently dynamic (template literals / string concatenation). Those
 * were previously dropped, so the cross-project graph "didn't connect".
 */

import fs from 'node:fs';
import { afterAll, beforeAll, describe, expect, it } from 'vitest';
import {
  scanClientCalls,
  scanEndpointLiterals,
  type ScannedClientCall,
} from '../../src/subproject/scanner.js';
import { createTmpDir, removeTmpDir, writeFixtureFile } from '../test-utils.js';

describe('scanClientCalls — Nuxt client patterns', () => {
  let dir: string;

  beforeAll(() => {
    dir = createTmpDir('trace-mcp-scanner-');
    writeFixtureFile(
      dir,
      'app/stores/useAuthStore.ts',
      [
        'const { $api } = useNuxtApp()',
        'export const useAuthStore = () => {',
        '  async function login() { return $api("/login", { method: "POST" }) }',
        '  async function user() { return useApiFetch("/api/user") }',
        '  async function fav(id: number) { return $api(`/api/favorited/participant/${id}`) }',
        '  async function media(id: number) { return $api("/api/favorited/media/" + id) }',
        '  async function get(id: number) { return $api.get(`/api/video/${id}`) }',
        '  return { login, user, fav, media, get }',
        '}',
      ].join('\n'),
    );
  });

  afterAll(() => removeTmpDir(dir));

  async function urls(): Promise<string[]> {
    return [...new Set((await scanClientCalls(dir)).map((c) => c.urlPattern))];
  }

  it('captures $api(...) plugin-client calls (literal path)', async () => {
    expect(await urls()).toContain('/login');
  });

  it('captures useApiFetch(...) composable calls', async () => {
    expect(await urls()).toContain('/api/user');
  });

  it('normalizes template-literal interpolation to a {*} param', async () => {
    const u = await urls();
    expect(u).toContain('/api/favorited/participant/{*}');
    expect(u).toContain('/api/video/{*}');
  });

  it('normalizes string concatenation to a {*} param', async () => {
    expect(await urls()).toContain('/api/favorited/media/{*}');
  });

  it('extracts the HTTP method from $api.get(...)', async () => {
    const getCall = (await scanClientCalls(dir)).find((c) => c.urlPattern === '/api/video/{*}');
    expect(getCall?.method).toBe('GET');
  });

  it('extracts the method from $api("/login", { method: "POST" }) options', async () => {
    const loginCall = (await scanClientCalls(dir)).find((c) => c.urlPattern === '/login');
    expect(loginCall?.method).toBe('POST');
  });
});

/**
 * Regression for GH#2210: the fetch scanner returned a null method for
 * `fetch('/v1/orders', { method: 'POST' })`, so the linker reported the write
 * as a GET client with confidence 1. The verb must be extracted from the
 * options object (and from the axios config object), without letting a
 * `method:` key inside a nested object hijack the result.
 */
describe('scanClientCalls — explicit method in options object (GH#2210)', () => {
  let dir: string;

  beforeAll(() => {
    dir = createTmpDir('trace-mcp-scanner-method-');
    writeFixtureFile(
      dir,
      'views.ts',
      [
        "export function listOrders() { return fetch('/v1/orders'); }",
        "export function saveOrder() { return fetch('/v1/orders', { method: 'POST' }); }",
        "export function renameOrder(id: number) { return fetch(`/v1/orders/${id}`, { method: 'PATCH' }); }",
        "export function deepOptions() { return fetch('/v1/deep', { headers: { a: '1' }, body: JSON.stringify({ method: 'GET' }), method: 'POST' }); }",
        "export function quotedKey() { return fetch('/v1/quoted', { 'method': 'DELETE' }); }",
        "export function dynamicMethod(m: string) { return fetch('/v1/dynamic', { method: m }); }",
        'export function multiLine() {',
        '  return fetch(',
        "    '/v1/multiline',",
        "    { method: 'PUT' },",
        '  );',
        '}',
      ].join('\n'),
    );
    writeFixtureFile(
      dir,
      'axios.ts',
      [
        "export function a() { return axios({ url: '/v1/orders', method: 'POST' }) }",
        "export function b() { return axios({ method: 'PUT', url: '/v1/orders' }) }",
      ].join('\n'),
    );
  });

  afterAll(() => removeTmpDir(dir));

  async function calls(): Promise<ScannedClientCall[]> {
    return scanClientCalls(dir);
  }

  it('keeps method null for a bare fetch() — the default verb is resolved at match time', async () => {
    const bare = (await calls()).find(
      (c) => c.filePath === 'views.ts' && c.urlPattern === '/v1/orders' && c.line === 1,
    );
    expect(bare?.method).toBeNull();
  });

  it("extracts 'POST' from fetch('/v1/orders', { method: 'POST' })", async () => {
    const post = (await calls()).find(
      (c) => c.filePath === 'views.ts' && c.urlPattern === '/v1/orders' && c.line === 2,
    );
    expect(post?.method).toBe('POST');
  });

  it('extracts the method from a template-literal URL with options', async () => {
    const patch = (await calls()).find((c) => c.urlPattern === '/v1/orders/{*}');
    expect(patch?.method).toBe('PATCH');
  });

  it('ignores a method: key nested inside another object (JSON body)', async () => {
    const deep = (await calls()).find((c) => c.urlPattern === '/v1/deep');
    expect(deep?.method).toBe('POST');
  });

  it('extracts a quoted "method" key', async () => {
    const quoted = (await calls()).find((c) => c.urlPattern === '/v1/quoted');
    expect(quoted?.method).toBe('DELETE');
  });

  it('leaves method null when the option value is not a static string', async () => {
    const dynamic = (await calls()).find((c) => c.urlPattern === '/v1/dynamic');
    expect(dynamic?.method).toBeNull();
  });

  it('extracts the method from a multi-line options object', async () => {
    const multi = (await calls()).find((c) => c.urlPattern === '/v1/multiline');
    expect(multi?.method).toBe('PUT');
    // The match spans `fetch(` … the URL's closing quote — the literal pass
    // uses endLine to tell those lines are already covered.
    expect(multi?.endLine).toBeGreaterThan(multi?.line ?? 0);
  });

  it('extracts the method from the axios config object, before or after url', async () => {
    const axiosCalls = (await calls()).filter((c) => c.callType === 'axios-config');
    expect(axiosCalls.map((c) => c.method).sort()).toEqual(['POST', 'PUT']);
  });

  it('records endLine on single-line calls as the same line', async () => {
    const single = (await calls()).find(
      (c) => c.filePath === 'views.ts' && c.urlPattern === '/v1/orders' && c.line === 2,
    );
    expect(single?.endLine).toBe(single?.line);
  });
});

/**
 * GH#2210 (third cause): the endpoint-literal pass re-added URL literals that
 * were already part of an inline fetch call, listing the same call site twice
 * under one endpoint (`fetch` + `literal-match`). Literals inside an inline
 * match's line span must be skipped; literals elsewhere (route tables, factory
 * helpers) must survive.
 */
describe('scanEndpointLiterals — dedup against inline calls (GH#2210)', () => {
  let dir: string;
  const endpoints = [
    { method: 'GET', path: '/v1/orders' },
    { method: 'POST', path: '/v1/orders' },
  ];

  beforeAll(() => {
    dir = createTmpDir('trace-mcp-scanner-literals-');
    writeFixtureFile(
      dir,
      'routes.ts',
      [
        "export const ROUTES = { orders: '/v1/orders' };",
        "export function listOrders() { return fetch('/v1/orders'); }",
        "export function saveOrder() { return fetch('/v1/orders', { method: 'POST' }); }",
        'export function multiLine() {',
        '  return fetch(',
        "    '/v1/orders',",
        "    { method: 'PUT' },",
        '  );',
        '}',
      ].join('\n'),
    );
  });

  afterAll(() => removeTmpDir(dir));

  it('skips literals that sit inside an inline call match', async () => {
    const inline = await scanClientCalls(dir);
    const literals = await scanEndpointLiterals(dir, endpoints, inline);
    // Only the route-table line (1) survives; the inline fetch lines (2, 3)
    // and the multi-line call's URL line (6) are already captured.
    expect(literals).toHaveLength(1);
    expect(literals[0]).toMatchObject({ filePath: 'routes.ts', line: 1 });
  });

  it('still reports every literal when no inline scan is provided', async () => {
    const literals = await scanEndpointLiterals(dir, endpoints);
    const lines = literals.map((l) => l.line).sort();
    expect(lines).toEqual([1, 2, 3, 6]);
  });
});
