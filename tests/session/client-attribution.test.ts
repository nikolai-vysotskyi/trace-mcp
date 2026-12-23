import { afterEach, describe, expect, it, vi } from 'vitest';
import {
  QUALITY_CLIENTS,
  detectClientFromEnv,
  detectClientFromProjectPath,
  normalizeClient,
  resolveClientAttribution,
} from '../../src/session/client-attribution.js';

afterEach(() => {
  vi.unstubAllEnvs();
});

describe('normalizeClient', () => {
  it('keeps every canonical client name unchanged', () => {
    for (const client of QUALITY_CLIENTS) {
      expect(normalizeClient(client)).toBe(client);
    }
  });

  it('is case-insensitive for canonical names', () => {
    for (const client of QUALITY_CLIENTS) {
      expect(normalizeClient(client.toUpperCase())).toBe(client);
    }
  });

  const aliasCases: Array<[string, string]> = [
    ['Claude Code', 'claude-code'],
    ['  Claude   Code  ', 'claude-code'],
    ['claude_code', 'claude-code'],
    ['claude-code-cli', 'claude-code'],
    ['Claude', 'claude-code'],
    ['claudecode', 'claude-code'],
    ['claw code', 'claw-code'],
    ['claw_code', 'claw-code'],
    ['clawcode', 'claw-code'],
    ['Codex CLI', 'codex'],
    ['codex', 'codex'],
    ['open-code', 'opencode'],
    ['open_code', 'opencode'],
    ['OpenCode', 'opencode'],
    ['ao', 'orchestrator'],
    ['AO', 'orchestrator'],
    ['orchestrator', 'orchestrator'],
    ['orchestrator-cli', 'orchestrator'],
    ['Orchestrator Agent', 'orchestrator'],
    ['agent-orchestrator', 'orchestrator'],
    ['trace-mcp-orchestrator', 'orchestrator'],
    ['Hermes', 'hermes'],
    ['Cursor IDE', 'cursor'],
    ['Visual Studio Code', 'vscode'],
    ['visual.studio_code', 'vscode'],
    ['copilot', 'vscode'],
    ['Antigravity', 'antigravity'],
    ['Generic', 'generic'],
  ];

  for (const [raw, expected] of aliasCases) {
    it(`maps ${JSON.stringify(raw)} -> ${expected}`, () => {
      expect(normalizeClient(raw)).toBe(expected);
    });
  }

  it('collapses unrecognized values to unknown', () => {
    expect(normalizeClient('unknown nonsense')).toBe('unknown');
    expect(normalizeClient('some-random-ide')).toBe('unknown');
    expect(normalizeClient('unknown')).toBe('unknown');
  });

  it('maps empty, whitespace, null and undefined to unknown', () => {
    expect(normalizeClient('')).toBe('unknown');
    expect(normalizeClient('   ')).toBe('unknown');
    expect(normalizeClient(null)).toBe('unknown');
    expect(normalizeClient(undefined)).toBe('unknown');
  });
});

describe('detectClientFromEnv', () => {
  const orchestratorMarkers = [
    'AO_SESSION_ID',
    'ORCHESTRATOR_SESSION_ID',
    'AO_OWNER',
    'AO_PROJECT_ID',
  ];

  for (const marker of orchestratorMarkers) {
    it(`detects orchestrator from ${marker}, even alongside OpenCode/Claude markers`, () => {
      expect(detectClientFromEnv({ [marker]: 'value' })).toBe('orchestrator');
      expect(
        detectClientFromEnv({
          [marker]: 'value',
          OPENCODE_SESSION_ID: 'oc-session',
          OPENCODE: '1',
          CLAUDECODE: '1',
          CODEX_HOME: '/tmp/codex',
        }),
      ).toBe('orchestrator');
    });
  }

  it('ignores empty/falsy Orchestrator markers', () => {
    expect(
      detectClientFromEnv({
        AO_SESSION_ID: '',
        ORCHESTRATOR_SESSION_ID: '',
        AO_OWNER: '',
        AO_PROJECT_ID: '',
        CLAUDECODE: '1',
      }),
    ).toBe('claude-code');
  });

  const claudeMarkers = ['CLAUDECODE', 'CLAUDE_CODE_ENTRYPOINT', 'CLAUDE_CODE_SSE_PORT'];
  for (const marker of claudeMarkers) {
    it(`detects claude-code from ${marker} over codex/opencode markers`, () => {
      expect(detectClientFromEnv({ [marker]: 'value' })).toBe('claude-code');
      expect(
        detectClientFromEnv({
          [marker]: 'value',
          CODEX_HOME: '/tmp/codex',
          OPENCODE: '1',
        }),
      ).toBe('claude-code');
    });
  }

  const codexMarkers = ['CODEX_HOME', 'CODEX_SANDBOX', 'OPENAI_CODEX'];
  for (const marker of codexMarkers) {
    it(`detects codex from ${marker}`, () => {
      expect(detectClientFromEnv({ [marker]: 'value' })).toBe('codex');
      expect(detectClientFromEnv({ [marker]: 'value', OPENCODE: '1' })).toBe('codex');
    });
  }

  const opencodeMarkers = ['OPENCODE', 'OPENCODE_SESSION_ID', 'OPENCODE_CLIENT'];
  for (const marker of opencodeMarkers) {
    it(`detects opencode from ${marker}`, () => {
      expect(detectClientFromEnv({ [marker]: 'value' })).toBe('opencode');
    });
  }

  it('returns unknown for an empty environment', () => {
    expect(detectClientFromEnv({})).toBe('unknown');
  });

  it('returns unknown when all markers are empty strings', () => {
    expect(
      detectClientFromEnv({
        AO_SESSION_ID: '',
        ORCHESTRATOR_SESSION_ID: '',
        AO_OWNER: '',
        AO_PROJECT_ID: '',
        CLAUDECODE: '',
        CLAUDE_CODE_ENTRYPOINT: '',
        CODEX_HOME: '',
        CODEX_SANDBOX: '',
        OPENCODE: '',
        OPENCODE_SESSION_ID: '',
      }),
    ).toBe('unknown');
  });

  it('reads the passed plain object rather than process.env, and works with a frozen object', () => {
    vi.stubEnv('CLAUDECODE', '1');
    expect(detectClientFromEnv({})).toBe('unknown');
    expect(detectClientFromEnv({ CLAUDECODE: '1' })).toBe('claude-code');
    expect(detectClientFromEnv(Object.freeze({ CODEX_HOME: '/tmp/x' }))).toBe('codex');
    expect(detectClientFromEnv(Object.freeze({}))).toBe('unknown');
  });
});

describe('detectClientFromProjectPath', () => {
  it('matches Orchestrator worktree paths on POSIX and Windows, case-insensitively', () => {
    expect(detectClientFromProjectPath('/Users/x/.ao/data/worktrees/p/s')).toBe('orchestrator');
    expect(detectClientFromProjectPath('/Users/x/.AO/data/worktrees/p/s')).toBe('orchestrator');
    expect(detectClientFromProjectPath('C:\\Users\\x\\.ao\\data\\worktrees\\p\\s')).toBe(
      'orchestrator',
    );
    expect(detectClientFromProjectPath('C:/Users/x/.ao/data/worktrees/p/s')).toBe('orchestrator');
  });

  it('returns unknown for regular paths and incomplete markers', () => {
    expect(detectClientFromProjectPath('/Users/x/projects/foo')).toBe('unknown');
    expect(detectClientFromProjectPath('/Users/x/.ao/data/sessions/s')).toBe('unknown');
    expect(detectClientFromProjectPath('/Users/x/.ao/data/worktrees')).toBe('unknown');
    expect(detectClientFromProjectPath(null)).toBe('unknown');
    expect(detectClientFromProjectPath(undefined)).toBe('unknown');
    expect(detectClientFromProjectPath('')).toBe('unknown');
  });
});

describe('resolveClientAttribution', () => {
  const ORCHESTRATOR_PATH = '/Users/x/.ao/data/worktrees/p/s';
  const WINDOWS_ORCHESTRATOR_PATH = 'C:\\Users\\x\\.ao\\data\\worktrees\\p\\s';

  it('gives explicit clientName priority over providerId, env and project path', () => {
    expect(
      resolveClientAttribution({
        clientName: 'Codex CLI',
        providerId: 'claude-code',
        projectPath: ORCHESTRATOR_PATH,
        env: { CLAUDECODE: '1', AO_SESSION_ID: 'sess' },
      }),
    ).toBe('codex');
    expect(
      resolveClientAttribution({
        clientName: 'Visual Studio Code',
        providerId: 'cursor',
        env: { OPENCODE: '1' },
      }),
    ).toBe('vscode');
    expect(
      resolveClientAttribution({
        clientName: 'orchestrator',
        providerId: 'codex',
        env: { OPENCODE: '1' },
      }),
    ).toBe('orchestrator');
  });

  it('falls through an unknown clientName to providerId, which wins over env and path', () => {
    expect(
      resolveClientAttribution({
        clientName: 'unknown nonsense',
        providerId: 'hermes',
        projectPath: ORCHESTRATOR_PATH,
        env: { CLAUDECODE: '1', AO_SESSION_ID: 'sess' },
      }),
    ).toBe('hermes');
    expect(
      resolveClientAttribution({
        clientName: 'unknown',
        providerId: 'cursor',
        env: { AO_SESSION_ID: 'sess' },
      }),
    ).toBe('cursor');
    expect(
      resolveClientAttribution({
        providerId: 'open-code',
        projectPath: ORCHESTRATOR_PATH,
        env: { AO_SESSION_ID: 'sess' },
      }),
    ).toBe('opencode');
  });

  it('falls through unknown providerId to env markers', () => {
    expect(
      resolveClientAttribution({
        clientName: null,
        providerId: 'not-a-client',
        env: { CODEX_HOME: '/tmp/codex' },
      }),
    ).toBe('codex');
    expect(
      resolveClientAttribution({
        providerId: 'unknown',
        env: { AO_PROJECT_ID: 'proj' },
      }),
    ).toBe('orchestrator');
  });

  it('gives env markers priority over the Orchestrator project path heuristic', () => {
    expect(
      resolveClientAttribution({
        projectPath: ORCHESTRATOR_PATH,
        env: { CLAUDECODE: '1' },
      }),
    ).toBe('claude-code');
    expect(
      resolveClientAttribution({
        projectPath: WINDOWS_ORCHESTRATOR_PATH,
        env: { OPENCODE_SESSION_ID: 'oc-session' },
      }),
    ).toBe('opencode');
    expect(
      resolveClientAttribution({
        projectPath: '/tmp/regular-project',
        env: { AO_SESSION_ID: 'sess' },
      }),
    ).toBe('orchestrator');
  });

  it('falls back to the Orchestrator worktree path when env has no markers', () => {
    expect(resolveClientAttribution({ projectPath: ORCHESTRATOR_PATH, env: {} })).toBe(
      'orchestrator',
    );
    expect(resolveClientAttribution({ projectPath: WINDOWS_ORCHESTRATOR_PATH, env: {} })).toBe(
      'orchestrator',
    );
  });

  it('env:{} disables process.env lookup entirely', () => {
    vi.stubEnv('CLAUDECODE', '1');
    vi.stubEnv('AO_SESSION_ID', 'sess-env');
    expect(resolveClientAttribution({ env: {} })).toBe('unknown');
    expect(resolveClientAttribution({ env: {}, projectPath: ORCHESTRATOR_PATH })).toBe(
      'orchestrator',
    );
    expect(resolveClientAttribution({ env: {}, projectPath: '/tmp/regular-project' })).toBe(
      'unknown',
    );
    expect(resolveClientAttribution({ providerId: 'cursor', env: {} })).toBe('cursor');
  });

  it('uses process.env when env is omitted', () => {
    vi.stubEnv('AO_SESSION_ID', 'sess-env');
    expect(resolveClientAttribution()).toBe('orchestrator');
    expect(resolveClientAttribution({ clientName: 'claude-code' })).toBe('claude-code');
    expect(resolveClientAttribution({ providerId: 'codex' })).toBe('codex');
  });

  it('returns unknown when no signal is available', () => {
    expect(resolveClientAttribution({ env: {} })).toBe('unknown');
    expect(
      resolveClientAttribution({
        clientName: null,
        providerId: null,
        projectPath: null,
        env: {},
      }),
    ).toBe('unknown');
    expect(
      resolveClientAttribution({
        clientName: 'unknown',
        providerId: 'unknown',
        projectPath: '/tmp/regular-project',
        env: {},
      }),
    ).toBe('unknown');
  });
});
