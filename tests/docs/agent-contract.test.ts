import { existsSync, readdirSync, readFileSync } from 'node:fs';
import { join } from 'node:path';
import { describe, expect, it } from 'vitest';

/**
 * Agent-facing contract guard.
 *
 * FOR-AGENT.md and the `<details><summary>Agent: ...</summary>` blocks in
 * README.md are instructions an AI agent may follow without a human reading
 * every line first. They must name only real commands and paths, must ask for
 * consent before `--yes`/tweakcc/outbound calls, and must not smuggle numeric
 * product claims past `readme-claims.test.ts`.
 */

const REPO_ROOT = join(import.meta.dirname, '..', '..');
const README = readFileSync(join(REPO_ROOT, 'README.md'), 'utf-8');
const FOR_AGENT = readFileSync(join(REPO_ROOT, 'FOR-AGENT.md'), 'utf-8');

interface AgentBlock {
  summary: string;
  body: string;
  raw: string;
}

function agentBlocks(markdown: string): AgentBlock[] {
  return [
    ...markdown.matchAll(/<details>\s*<summary>Agent: ([^<]+)<\/summary>([\s\S]*?)<\/details>/gi),
  ].map((match) => ({ summary: match[1].trim(), body: match[2], raw: match[0] }));
}

function codeChunks(text: string): string[] {
  const chunks: string[] = [];
  for (const match of text.matchAll(/```[a-zA-Z0-9-]*\n([\s\S]*?)```/g)) {
    for (const line of match[1].split('\n')) chunks.push(line);
  }
  for (const match of text.matchAll(/`([^`\n]+)`/g)) chunks.push(match[1]);
  return chunks;
}

function documentedCommands(text: string): string[] {
  const commands = new Set<string>();
  for (const chunk of codeChunks(text)) {
    const line = chunk.replace(/#.*$/, '').trim();
    if (!line) continue;
    const tokens = line.split(/\s+/);
    let i = 0;
    if (tokens[i] === 'npx') {
      i++;
      while (tokens[i]?.startsWith('-')) i++;
    }
    if (tokens[i] !== 'trace-mcp' && tokens[i] !== 'trace') continue;
    const command = tokens[i + 1];
    if (command && /^[a-z][a-z0-9-]*$/.test(command)) commands.add(command);
  }
  return [...commands];
}

function registeredCommands(): Set<string> {
  const names = new Set<string>();
  const lazy = readFileSync(join(REPO_ROOT, 'src/cli/lazy-commands.ts'), 'utf-8');
  for (const match of lazy.matchAll(/names:\s*\[([^\]]+)\]/g)) {
    for (const quoted of match[1].matchAll(/'([^']+)'/g)) names.add(quoted[1]);
  }
  const cli = readFileSync(join(REPO_ROOT, 'src/cli.ts'), 'utf-8');
  for (const match of cli.matchAll(/\.command\(\s*'([^']+)'/g)) names.add(match[1]);
  for (const file of readdirSync(join(REPO_ROOT, 'src/cli'))) {
    if (!file.endsWith('.ts')) continue;
    const source = readFileSync(join(REPO_ROOT, 'src/cli', file), 'utf-8');
    for (const match of source.matchAll(/export const \w+Command = new Command\(\s*'([^']+)'/g)) {
      names.add(match[1]);
    }
  }
  return names;
}

function documentedRepoPaths(text: string): string[] {
  const paths = new Set<string>();
  for (const match of text.matchAll(/`([^`\n]+)`/g)) {
    const token = match[1].replace(/[),.;:]+$/, '');
    if (/^(src|docs|tests|scripts|hooks|skills|packages|\.github)\//.test(token)) {
      paths.add(token);
    } else if (/^[A-Z][A-Z0-9-]+\.md$/.test(token)) {
      paths.add(token);
    }
  }
  return [...paths];
}

const blocks = agentBlocks(README);
const contractSources: Array<[string, string]> = [
  ['FOR-AGENT.md', FOR_AGENT],
  ...blocks.map((block, index) => [`README Agent block ${index + 1}: ${block.summary}`, block.raw]),
];

describe('FOR-AGENT.md and README Agent blocks', () => {
  it('ships the contract and enough Agent blocks to cover the main actions', () => {
    expect(existsSync(join(REPO_ROOT, 'FOR-AGENT.md'))).toBe(true);
    expect(blocks.length).toBeGreaterThanOrEqual(4);
    for (const block of blocks) {
      expect(block.summary.length, 'empty Agent summary').toBeGreaterThan(0);
      expect(block.body.trim().length, `empty Agent block: ${block.summary}`).toBeGreaterThan(20);
    }
    expect(README).toContain('FOR-AGENT.md');
    expect(readFileSync(join(REPO_ROOT, 'docs/llms.txt'), 'utf-8')).toContain('FOR-AGENT.md');
  });

  it('documents the offline demo fields and key contract boundaries', () => {
    for (const needle of [
      'trace-mcp demo',
      'model_calls',
      'restored',
      'rejected',
      'accepted',
      'trace init --dry-run',
      'trace init --yes',
      'docs/what-trace-init-installs.md',
      'synthetic estimate',
    ]) {
      expect(FOR_AGENT, `FOR-AGENT.md is missing "${needle}"`).toContain(needle);
    }
    expect(FOR_AGENT).toMatch(/evidence/i);
    expect(FOR_AGENT).toMatch(/ask the user for consent|ask for consent|without explicit consent/i);
  });

  it('only names registered trace-mcp/trace commands', () => {
    const known = registeredCommands();
    for (const [label, text] of contractSources) {
      for (const command of documentedCommands(text)) {
        expect(known.has(command), `${label} names unknown command: ${command}`).toBe(true);
      }
    }
  });

  it('only links repository paths that exist', () => {
    for (const [label, text] of contractSources) {
      for (const rel of documentedRepoPaths(text)) {
        expect(existsSync(join(REPO_ROOT, rel)), `${label} points at missing path: ${rel}`).toBe(
          true,
        );
      }
    }
  });

  it('never offers --yes or tweakcc without asking for consent', () => {
    for (const [label, text] of contractSources) {
      if (/--yes|tweakcc/i.test(text)) {
        expect(text, `${label} mentions --yes/tweakcc without asking for consent`).toMatch(
          /consent|ask|agree|permission/i,
        );
      }
    }
  });

  it('does not put unsourced numeric product claims in Agent blocks', () => {
    for (const block of blocks) {
      expect(block.body, `${block.summary} has a numeric product claim`).not.toMatch(
        /\b\d+\+?\s+(?:(?:MCP|supported|framework|language|tool)\s+){0,2}(?:tools?|languages?|frameworks?|resources?)\b/i,
      );
      expect(block.body, `${block.summary} quotes a bare percentage`).not.toMatch(
        /\b\d+(?:\.\d+)?%/,
      );
    }
  });

  it('does not promise a benchmark with no setup', () => {
    expect(README).not.toContain('no setup, no signup');
    expect(README).not.toMatch(/benchmark[^\n]{0,200}no setup/i);
  });
});
