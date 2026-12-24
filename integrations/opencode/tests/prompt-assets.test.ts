import assert from 'node:assert/strict';
import fs from 'node:fs';
import { describe, it } from 'node:test';
import {
  RELATIONSHIP_HINT,
  ROUTING_HINT,
  buildFirstPromptHint,
} from '../plugin/lib/context.ts';

/**
 * Fixed prompt assets are injected into every session/request. Keep them on a
 * budget so a routing-table edit cannot silently restore the old overhead.
 */
const BUDGETS = {
  /** 1.2 KB cap for `instructions/trace-mcp.md` (1,200 bytes). */
  instructionsBytes: 1200,
  /** Trimmed skill (was 5,391 bytes before Code Mode compaction). */
  skillBytes: 3600,
  /** Per-request system hint (was 502 chars before compaction). */
  routingHintChars: 320,
  relationshipHintChars: 140,
  firstPromptHintChars: 360,
  relationshipFirstPromptHintChars: 480,
};

const readAsset = (relative: string): { bytes: number; text: string } => {
  const raw = fs.readFileSync(new URL(relative, import.meta.url));
  return { bytes: raw.byteLength, text: raw.toString('utf-8') };
};

describe('prompt-asset budgets', () => {
  it('keeps instructions within 1.2KB and documents Code Mode routing', () => {
    const { bytes, text } = readAsset('../instructions/trace-mcp.md');
    assert.ok(
      bytes <= BUDGETS.instructionsBytes,
      `instructions/trace-mcp.md is ${bytes} bytes (budget ${BUDGETS.instructionsBytes})`,
    );
    assert.match(text, /tools\["trace"\]/);
    assert.match(text, /execute/);
    assert.match(text, /get_outline/);
    assert.match(text, /get_env_vars/);
  });

  it('keeps the routing hints compact and Code Mode aware', () => {
    assert.ok(
      ROUTING_HINT.length <= BUDGETS.routingHintChars,
      `ROUTING_HINT is ${ROUTING_HINT.length} chars (budget ${BUDGETS.routingHintChars})`,
    );
    assert.ok(
      RELATIONSHIP_HINT.length <= BUDGETS.relationshipHintChars,
      `RELATIONSHIP_HINT is ${RELATIONSHIP_HINT.length} chars (budget ${BUDGETS.relationshipHintChars})`,
    );
    const first = buildFirstPromptHint('add a helper') ?? '';
    assert.ok(
      first.length <= BUDGETS.firstPromptHintChars,
      `first prompt hint is ${first.length} chars (budget ${BUDGETS.firstPromptHintChars})`,
    );
    const relationship = buildFirstPromptHint('who calls parseConfig?') ?? '';
    assert.ok(
      relationship.length <= BUDGETS.relationshipFirstPromptHintChars,
      `relationship first prompt hint is ${relationship.length} chars (budget ${BUDGETS.relationshipFirstPromptHintChars})`,
    );
    assert.match(ROUTING_HINT, /tools\["trace"\]/);
    assert.match(ROUTING_HINT, /execute/);
    assert.match(ROUTING_HINT, /get_env_vars/);
    assert.match(ROUTING_HINT, /trace-mcp is connected/);
    assert.match(RELATIONSHIP_HINT, /get_call_graph/);
    assert.match(first, /Route code exploration through trace-mcp/);
    assert.match(relationship, /relationship question/i);
  });

  it('keeps the trace-mcp skill trimmed and Code Mode aware', () => {
    const { bytes, text } = readAsset('../skills/trace-mcp/SKILL.md');
    assert.ok(
      bytes <= BUDGETS.skillBytes,
      `skills/trace-mcp/SKILL.md is ${bytes} bytes (budget ${BUDGETS.skillBytes})`,
    );
    assert.match(text, /name: trace-mcp/);
    assert.match(text, /tools\["trace"\]/);
    assert.match(text, /get_env_vars/);
  });
});
