import fs from 'node:fs';
import path from 'node:path';
import { describe, expect, it } from 'vitest';

// cmd.exe seeds %RANDOM% per second, so a name built from it alone collides
// between parallel hooks and one reads the other's stdin.
describe('cmd hook temp files', () => {
  it.each(fs.readdirSync('hooks').filter((f) => f.endsWith('.cmd')))(
    '%s does not name a shared temp file from %%RANDOM%%',
    (file) => {
      const source = fs.readFileSync(path.join('hooks', file), 'utf8');
      expect(source).not.toMatch(/%TEMP%[^"\r\n]*%RANDOM%[^"\r\n]*\.json/i);
    },
  );
});
