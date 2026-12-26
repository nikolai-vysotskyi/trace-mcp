/**
 * Regression for GH#2210 — `subproject impact` reported an explicit
 * `fetch('/v1/orders', { method: 'POST' })` as a client of GET /v1/orders with
 * confidence 1, listed no client for POST /v1/orders, and the endpoint-literal
 * pass duplicated each inline call site (`fetch` + `literal-match`).
 *
 * Full pipeline: workspace discovery → contract parsing → client-call scan →
 * endpoint linking → literal post-pass → impact report. After indexing,
 * `listOrders` must appear once under GET and `saveOrder` once under POST.
 */

import fs from 'node:fs';
import path from 'node:path';
import { afterAll, beforeAll, describe, expect, it } from 'vitest';
import { SubprojectManager } from '../../src/subproject/manager.js';
import { TopologyStore } from '../../src/topology/topology-db.js';
import { removeTmpDir, tmpRootOutsideTaskDir } from '../test-utils.js';

describe('subproject impact — fetch method attribution (GH#2210)', () => {
  let workspace: string;
  let store: TopologyStore;
  let manager: SubprojectManager;

  beforeAll(async () => {
    workspace = tmpRootOutsideTaskDir('trace-mcp-2210-');

    // web/ — the caller. listOrders on line 1, saveOrder on line 2.
    fs.mkdirSync(path.join(workspace, 'web'), { recursive: true });
    fs.writeFileSync(path.join(workspace, 'web', 'package.json'), '{"name":"web"}');
    fs.writeFileSync(
      path.join(workspace, 'web', 'views.ts'),
      [
        "export function listOrders() { return fetch('/v1/orders'); }",
        "export function saveOrder() { return fetch('/v1/orders', { method: 'POST' }); }",
        '',
      ].join('\n'),
    );

    // catalog/ — the service exposing GET + POST on /v1/orders.
    fs.mkdirSync(path.join(workspace, 'catalog'), { recursive: true });
    fs.writeFileSync(
      path.join(workspace, 'catalog', 'pyproject.toml'),
      '[project]\nname = "catalog"\n',
    );
    fs.writeFileSync(
      path.join(workspace, 'catalog', 'openapi.json'),
      JSON.stringify({
        openapi: '3.0.3',
        info: { title: 'catalog', version: '1.0.0' },
        servers: [{ url: 'https://catalog.test' }],
        paths: {
          '/v1/orders': {
            get: { operationId: 'list_orders', responses: { '200': { description: 'OK' } } },
            post: { operationId: 'create_order', responses: { '200': { description: 'OK' } } },
          },
        },
      }),
    );

    store = new TopologyStore(path.join(workspace, 'topology.db'));
    manager = new SubprojectManager(store);
    await manager.autoDiscoverSubprojects(workspace);
  });

  afterAll(() => {
    store.close();
    removeTmpDir(workspace);
  });

  it('lists listOrders once under GET and saveOrder once under POST', () => {
    const impacts = manager.getImpact({ service: 'catalog' });
    expect(impacts).toHaveLength(2);

    const get = impacts.find((i) => i.endpoint.method === 'GET');
    const post = impacts.find((i) => i.endpoint.method === 'POST');
    expect(get).toBeDefined();
    expect(post).toBeDefined();

    // The methodless fetch() call — the default verb, GET.
    expect(get!.clients).toHaveLength(1);
    expect(get!.clients[0]).toMatchObject({
      repo: 'web',
      filePath: 'views.ts',
      line: 1,
      callType: 'fetch',
    });

    // The explicit POST call — no longer reported under GET.
    expect(post!.clients).toHaveLength(1);
    expect(post!.clients[0]).toMatchObject({
      repo: 'web',
      filePath: 'views.ts',
      line: 2,
      callType: 'fetch',
    });
  });

  it('stores the explicit method and one call site per source line', () => {
    const web = store.getAllSubprojects().find((r) => r.name === 'web');
    expect(web).toBeDefined();

    const calls = store.getClientCallsByRepo(web!.id);
    // Two inline fetch calls — the literal pass must not re-add the same
    // call sites as `literal-match` entries.
    expect(calls).toHaveLength(2);
    expect(calls.every((c) => c.call_type === 'fetch')).toBe(true);

    const listOrders = calls.find((c) => c.line === 1);
    const saveOrder = calls.find((c) => c.line === 2);
    expect(listOrders?.method).toBeNull();
    expect(saveOrder?.method).toBe('POST');

    // Each call is linked to the endpoint of its own verb.
    const endpoints = store.getAllEndpoints();
    const getOrders = endpoints.find((e) => e.method === 'GET' && e.path === '/v1/orders');
    const postOrders = endpoints.find((e) => e.method === 'POST' && e.path === '/v1/orders');
    expect(getOrders).toBeDefined();
    expect(postOrders).toBeDefined();
    expect(listOrders?.matched_endpoint_id).toBe(getOrders!.id);
    expect(saveOrder?.matched_endpoint_id).toBe(postOrders!.id);
  });
});
