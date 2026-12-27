import { readFileSync } from 'node:fs';
import { join } from 'node:path';
import { describe, expect, it } from 'vitest';
import YAML from 'yaml';

const workflows = join(import.meta.dirname, '../../.github/workflows');
const release = YAML.parse(readFileSync(join(workflows, 'release.yml'), 'utf8'));
const registry = YAML.parse(readFileSync(join(workflows, 'publish-mcp-registry.yml'), 'utf8'));

describe('MCP Registry release workflow', () => {
  it('calls the Registry workflow only after stable release verification and npm publish', () => {
    const job = release.jobs['publish-mcp-registry'];
    expect(job.uses).toBe('./.github/workflows/publish-mcp-registry.yml');
    expect(job.needs).toEqual(['release-please', 'verify-release-assets', 'publish']);
    expect(job.if).toBe(
      "!cancelled() && needs.verify-release-assets.result == 'success' && needs.publish.result == 'success'",
    );
    expect(job.permissions).toEqual({ contents: 'read', 'id-token': 'write' });
    expect(registry.jobs.publish.permissions).toEqual(job.permissions);
  });

  it('publishes the same tag as npm and keeps manual retries available', () => {
    const job = release.jobs['publish-mcp-registry'];
    expect(job.with.tag).toBe(release.jobs.publish.steps[0].with.ref);
    expect(job.with.tag).toContain('github.event.inputs.publish_tag');
    expect(job.with.tag).toContain('needs.release-please.outputs.tag_name');
    expect(registry.on.workflow_call.inputs.tag).toMatchObject({ required: true, type: 'string' });
    expect(registry.on.workflow_dispatch.inputs.tag.default).toBe('');
    expect(registry.on.release).toBeUndefined();
    expect(registry.jobs.publish.steps[1].with.ref).toBe(
      'refs/tags/${{ steps.release.outputs.tag }}',
    );
  });
});
