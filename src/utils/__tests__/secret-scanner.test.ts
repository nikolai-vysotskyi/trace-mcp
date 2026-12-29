import { describe, expect, it } from 'vitest';
import { isSensitiveEnvName, redactSecrets, scanSecrets } from '../secret-scanner.js';

// All values below are structurally realistic fakes, never live credentials.
describe('secret-scanner', () => {
  describe('scanSecrets positives', () => {
    it('detects an Anthropic key', () => {
      const key = 'sk-ant-1234567890abcdefghijkl';
      const findings = scanSecrets(`const key = '${key}';\n`);
      expect(findings).toEqual([{ kind: 'anthropic-key', line: 1, length: key.length }]);
      // Findings never carry the matched value.
      expect(JSON.stringify(findings)).not.toContain(key);
      expect(JSON.stringify(findings)).not.toContain('1234567890abcdefghijkl');
    });

    it('detects an OpenAI-style sk- key', () => {
      const key = 'sk-1234567890abcdefghijklmnop';
      expect(scanSecrets(`OPENAI_KEY=${key}\n`)).toEqual([
        { kind: 'sk-key', line: 1, length: key.length },
      ]);
    });

    it('detects GitHub, GitLab and Slack tokens', () => {
      const github = 'ghp_abcdefghijklmnopqrstuvwxyz0123456789';
      const gitlab = 'glpat-abcdefghijklmnopqrst';
      const slack = 'xoxb-1234567890-abcdefghij';
      const findings = scanSecrets(`${github}\n${gitlab}\n${slack}\n`);
      expect(findings.map((f) => f.kind)).toEqual(['github-token', 'gitlab-token', 'slack-token']);
      expect(findings.map((f) => f.line)).toEqual([1, 2, 3]);
    });

    it('detects AWS and Google keys', () => {
      const aws = 'AKIA1234567890ABCDEF';
      const google = 'AIzaSyA1234567890abcdefghijklmnopqrstu';
      const findings = scanSecrets(`aws=${aws}\ngoogle=${google}\n`);
      expect(findings).toEqual([
        { kind: 'aws-key', line: 1, length: aws.length },
        { kind: 'google-api-key', line: 2, length: google.length },
      ]);
    });

    it('detects a Telegram bot token', () => {
      const token = '123456789:ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghi';
      expect(scanSecrets(token)).toEqual([
        { kind: 'telegram-bot-token', line: 1, length: token.length },
      ]);
    });

    it('detects a JWT', () => {
      const jwt =
        'eyJhbGciOiJIUzI1NiJ9.eyJzdWIiOiIxMjM0NTY3ODkwIn0.dozjgNryP4J3jVmNHl0w5N_XgL0n3I9PlFUP0THsR8U';
      expect(scanSecrets(`Authorization: Bearer ${jwt}\n`)).toEqual([
        { kind: 'jwt', line: 1, length: jwt.length },
      ]);
    });

    it('detects credentials embedded in a URL', () => {
      const password = 'S3cr3tPassw0rd';
      const findings = scanSecrets(`postgres://admin:${password}@db.internal:5432/app\n`);
      expect(findings).toEqual([{ kind: 'url-credentials', line: 1, length: password.length }]);
    });

    it('detects password/secret/token/api_key assignments', () => {
      const password = 'Tr0ub4dor&3hunter2';
      const apiKey = 'A1b2C3d4E5f6G7h8I9j0';
      const findings = scanSecrets(
        [
          `const password = "${password}";`,
          `"apiKey": "${apiKey}",`,
          `TOKEN: 'Q7w8E9r0T1y2U3i4'`,
        ].join('\n'),
      );
      expect(findings).toEqual([
        { kind: 'assignment-secret', line: 1, length: password.length },
        { kind: 'assignment-secret', line: 2, length: apiKey.length },
        { kind: 'assignment-secret', line: 3, length: 16 },
      ]);
    });

    it('detects prefixed quoted assignments (identifier-safe boundaries)', () => {
      const values = [
        ['DB_PASSWORD', 'S3cr3tPassw0rd!'],
        ['SECRET_KEY', 'A1b2c3d4E5f6G7h8'],
        ['GITHUB_TOKEN', 'A1b2C3d4E5f6G7h8I9j0'],
        ['MY_API_KEY', 'A1b2C3d4E5f6G7h8I9j0'],
        ['AWS_SECRET_ACCESS_KEY', 'A1b2C3d4E5f6G7h8I9j0'],
      ] as const;
      const text = values.map(([name, value]) => `${name}="${value}"`).join('\n');
      const findings = scanSecrets(text);
      expect(findings).toEqual(
        values.map(([, value], index) => ({
          kind: 'assignment-secret',
          line: index + 1,
          length: value.length,
        })),
      );
    });

    it('detects unquoted .env-style assignments', () => {
      const value = 'q9Xv7Lm2pR4sT8uV';
      const findings = scanSecrets(`# config\nJWT_SECRET=${value}\n`);
      expect(findings).toEqual([{ kind: 'assignment-secret', line: 2, length: value.length }]);
    });

    it('reports a PEM private key with its 1-based start line', () => {
      const pem = [
        '-----BEGIN RSA PRIVATE KEY-----',
        'MIIEowIBAAKCAQEA1234567890abcdefghijklmnopqrstuv',
        '-----END RSA PRIVATE KEY-----',
      ].join('\n');
      const findings = scanSecrets(`line one\n${pem}\nline five\n`);
      expect(findings).toEqual([{ kind: 'pem', line: 2, length: pem.length }]);
    });
  });

  describe('scanSecrets negatives', () => {
    it('ignores placeholder assignment values', () => {
      const text = [
        'api_key = "example-1234567890"',
        'password = "changeme"',
        'token = "${MY_TOKEN_VALUE}"',
        'secret = "<token>"',
        'password = "password"',
        'api_key = "REPLACE_ME_WITH_REAL_KEY"',
      ].join('\n');
      expect(scanSecrets(text)).toEqual([]);
    });

    it('ignores short and single-character-class assignment values', () => {
      const text = [
        'password = "Ab1!"',
        'password = "abcdefghijklmnopqrst"',
        'password = "12345678901234567890"',
      ].join('\n');
      expect(scanSecrets(text)).toEqual([]);
    });

    it('ignores documented example keys and template URL credentials', () => {
      const text = [
        'aws = AKIAIOSFODNN7EXAMPLE',
        'postgres://user:password@localhost:5432/app',
        'postgres://user:${DB_PASSWORD}@localhost:5432/app',
        'https://example.com/path',
        'https://user:pass@example.com/path',
      ].join('\n');
      expect(scanSecrets(text)).toEqual([]);
    });

    it('ignores placeholder PEM bodies', () => {
      const text = [
        '-----BEGIN PRIVATE KEY-----',
        'example-not-a-real-key',
        '-----END PRIVATE KEY-----',
      ].join('\n');
      expect(scanSecrets(text)).toEqual([]);
    });

    it('ignores code that reads a secret from the environment', () => {
      const text = [
        'const apiKey = process.env.OPENAI_API_KEY;',
        'apiKey = process.env.OPENAI_API_KEY;',
        'api_key = os.environ["OPENAI_API_KEY"]',
        'password: string',
        'API_KEY: process.env.API_KEY,',
        'SECRET: process.env.SECRET,',
        'API_KEY = process.env.API_KEY,',
      ].join('\n');
      expect(scanSecrets(text)).toEqual([]);
    });

    it('ignores a Django-style SECRET_KEY line that reads from the environment', () => {
      expect(scanSecrets('SECRET_KEY = os.environ["SECRET_KEY"]\n')).toEqual([]);
    });

    it('returns nothing for ordinary source text', () => {
      expect(scanSecrets('const answer = 42;\nconsole.log(answer);\n')).toEqual([]);
      expect(scanSecrets('')).toEqual([]);
    });
  });

  describe('redactSecrets', () => {
    it('masks key prefixes without touching surrounding code', () => {
      const key = 'sk-ant-1234567890abcdefghijkl';
      const out = redactSecrets(`const key = '${key}';\nconst ok = "hello";\n`);
      expect(out).toBe('const key = \'<redacted:anthropic-key>\';\nconst ok = "hello";\n');
      expect(out).not.toContain(key);
    });

    it('masks only the value of an assignment and keeps the key name', () => {
      const out = redactSecrets('PASSWORD = "Tr0ub4dor&3hunter2"\n');
      expect(out).toBe('PASSWORD = "<redacted:assignment-secret>"\n');
    });

    it('masks prefixed quoted and unquoted env-style assignments', () => {
      const out = redactSecrets(
        'DB_PASSWORD="S3cr3tPassw0rd!"\nSECRET_KEY = "A1b2c3d4E5f6G7h8"\nJWT_SECRET=q9Xv7Lm2pR4sT8uV\n',
      );
      expect(out).toBe(
        'DB_PASSWORD="<redacted:assignment-secret>"\nSECRET_KEY = "<redacted:assignment-secret>"\nJWT_SECRET=<redacted:assignment-secret>\n',
      );
    });

    it('masks only the password in URL credentials', () => {
      const out = redactSecrets('url = "postgres://admin:S3cr3tPassw0rd@host/db"\n');
      expect(out).toBe('url = "postgres://admin:<redacted:url-credentials>@host/db"\n');
    });

    it('masks a multiline PEM block including its body', () => {
      const body = 'MIIEowIBAAKCAQEA1234567890abcdefghijklmnopqrstuv';
      const text = `before\n-----BEGIN RSA PRIVATE KEY-----\n${body}\n-----END RSA PRIVATE KEY-----\nafter\n`;
      const out = redactSecrets(text);
      expect(out).toContain('before');
      expect(out).toContain('after');
      expect(out).toContain('<redacted:pem>');
      expect(out).not.toContain(body);
      expect(out).not.toContain('BEGIN RSA PRIVATE KEY');
    });

    it('is idempotent', () => {
      const text = 'token = "Q7w8E9r0T1y2U3i4"\nkey = "sk-ant-1234567890abcdefghijkl"\n';
      const once = redactSecrets(text);
      expect(redactSecrets(once)).toBe(once);
    });
  });

  describe('isSensitiveEnvName', () => {
    it('flags credential-looking names', () => {
      for (const name of [
        'GITHUB_TOKEN',
        'OPENAI_API_KEY',
        'AWS_SECRET_ACCESS_KEY',
        'DB_PASSWORD',
        'GOOGLE_CREDENTIALS',
        'my_api_key',
      ]) {
        expect(isSensitiveEnvName(name)).toBe(true);
      }
    });

    it('keeps PATH, platform and locale variables', () => {
      for (const name of ['PATH', 'HOME', 'NODE_ENV', 'LANG', 'TMPDIR', 'SystemRoot']) {
        expect(isSensitiveEnvName(name)).toBe(false);
      }
    });
  });
});
