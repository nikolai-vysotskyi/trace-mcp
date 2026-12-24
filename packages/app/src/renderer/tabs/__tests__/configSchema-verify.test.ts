import { describe, expect, it } from 'vitest';
import { CONFIG_SCHEMA, getSectionDefaults, validateSection } from '../configSchema';
import { CATALOGS } from '../../../shared/i18n/catalog/index.js';

const VERIFY_KEYS = [
  'schema.verify.label',
  'schema.verify.description',
  'schema.verify.max_attempts.label',
  'schema.verify.run_detected.label',
  'schema.verify.timeout_ms.label',
  'schema.verify.checks.label',
  'schema.verify.checks.description',
];

describe('verify settings section', () => {
  const section = CONFIG_SCHEMA.find((s) => s.key === 'verify');

  it('is present in the schema with the contract fields and defaults', () => {
    expect(section).toBeDefined();
    expect(section?.fields.map((f) => f.key)).toEqual([
      'enabled',
      'max_attempts',
      'run_detected',
      'timeout_ms',
      'checks',
    ]);
    expect(getSectionDefaults(section!)).toEqual({
      enabled: true,
      max_attempts: 3,
      run_detected: true,
      timeout_ms: 60_000,
    });
  });

  it('validates the numeric ranges and json checks field', () => {
    expect(validateSection(section!, {})).toEqual({});
    expect(validateSection(section!, { max_attempts: 10, timeout_ms: 600_000 })).toEqual({});
    expect(validateSection(section!, { max_attempts: 0, timeout_ms: 999 })).toEqual({
      max_attempts: expect.any(String),
      timeout_ms: expect.any(String),
    });
    expect(validateSection(section!, { max_attempts: 11, timeout_ms: 600_001 })).toEqual({
      max_attempts: expect.any(String),
      timeout_ms: expect.any(String),
    });
    expect(validateSection(section!, { checks: 'not-json' })).toHaveProperty('checks');
  });

  it('resolves every verify label and description in every shipped locale', () => {
    const en = CATALOGS.en.settings;
    for (const key of VERIFY_KEYS) {
      expect(en[key], `en:${key}`).toBeTruthy();
    }
    const fieldKeys = section!.fields.flatMap((f) => [f.label, f.description].filter(Boolean));
    for (const key of fieldKeys) {
      expect(en[key!.replace(/^settings:/, '')], `en:${key}`).toBeTruthy();
    }
    for (const [locale, catalog] of Object.entries(CATALOGS)) {
      for (const key of VERIFY_KEYS) {
        expect(catalog.settings[key], `${locale}:${key}`).toBeTruthy();
      }
    }
  });
});
