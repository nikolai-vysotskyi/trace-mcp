import fs from 'node:fs';
import path from 'node:path';
import { describe, expect, it } from 'vitest';

const SECURITY = path.resolve(__dirname, '../../SECURITY.md');

describe('SECURITY.md contact and daemon boundary docs', () => {
  it('uses the current security contact address and no stale mailbox', () => {
    const text = fs.readFileSync(SECURITY, 'utf-8');
    expect(text).toContain('nikolai@assetfeed.com');
    expect(text.toLowerCase()).not.toContain('vysotskiy@outlook.com');
  });

  it('documents the daemon HTTP boundary, token, and settings rules', () => {
    const text = fs.readFileSync(SECURITY, 'utf-8');
    expect(text).toContain('## Daemon HTTP Boundary');
    expect(text).toContain('daemon-token');
    expect(text).toContain('X-Trace-Token');
    expect(text).toContain('trace-app://app');
    expect(text).toContain('__TRACE_API_KEY_REDACTED__');
    expect(text).toContain('lsp.servers');
  });
});
