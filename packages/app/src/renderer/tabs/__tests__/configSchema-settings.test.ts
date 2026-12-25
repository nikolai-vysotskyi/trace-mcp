import { describe, expect, it } from 'vitest';
import { CATALOGS } from '../../../shared/i18n/catalog/index.js';
import { CONFIG_SCHEMA, getSectionDefaults } from '../configSchema';

function section(key: string) {
  const found = CONFIG_SCHEMA.find((s) => s.key === key);
  if (!found) throw new Error(`missing section ${key}`);
  return found;
}

describe('settings schema: backend-supported fields and safe defaults', () => {
  it('exposes telemetry settings backed by the daemon config', () => {
    expect(getSectionDefaults(section('telemetry'))).toEqual({
      enabled: false,
      usage_ping: true,
      max_rows: 500_000,
    });
  });

  it('matches the daemon defaults for tool exposure and ignore rules', () => {
    expect(getSectionDefaults(section('tools'))).toEqual({
      preset: 'minimal',
      description_verbosity: 'full',
      instructions_verbosity: 'full',
      meta_fields: true,
      compact_schemas: false,
      client_profile: 'auto',
      agent_behavior: 'off',
      default_format: 'json',
    });
    expect(section('tools').fields.find((f) => f.key === 'preset')?.options).toContain('standard');
    expect(getSectionDefaults(section('ignore'))).toEqual({ gitignore: true });
  });

  it('keeps number ranges and paths aligned with the daemon schema', () => {
    const watch = section('watch');
    const debounce = watch.fields.find((f) => f.key === 'debounceMs');
    expect(debounce?.min).toBe(500);
    expect(debounce?.max).toBe(30_000);
    const logging = section('logging');
    expect(getSectionDefaults(logging).path).toBe('~/.trace/run.log');
  });

  it('resolves every label and one-line description in every shipped locale', () => {
    for (const s of CONFIG_SCHEMA) {
      const keys = [s.label, s.description, ...s.fields.flatMap((f) => [f.label, f.description])]
        .filter((k): k is string => typeof k === 'string' && k.length > 0)
        .map((k) => k.replace(/^settings:/, ''));
      for (const [code, catalog] of Object.entries(CATALOGS)) {
        for (const key of keys) {
          expect(catalog.settings[key], `${code}:${key}`).toBeTruthy();
        }
      }
    }
  });
});
