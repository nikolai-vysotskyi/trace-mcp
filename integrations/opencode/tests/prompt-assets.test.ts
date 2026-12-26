import assert from 'node:assert/strict';
import fs from 'node:fs';
import { describe, it } from 'node:test';
import {
  RELATIONSHIP_HINT,
  RELATIONSHIP_HINT_V1,
  ROUTING_HINT,
  ROUTING_HINT_V1,
  buildFirstPromptHint,
} from '../plugin/lib/context.ts';

/**
 * Fixed prompt assets are injected into every session/request. Keep them on a
 * budget so routing edits cannot silently restore the old overhead.
 */
const BUDGETS = {
  /** Slim instructions file (195 B after the lean-prompt pass; was 1,199 B). */
  instructionsBytes: 300,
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
  it('keeps instructions slim and states the one-shot routing contract', () => {
    const { bytes, text } = readAsset('../instructions/trace-mcp.md');
    assert.ok(
      bytes <= BUDGETS.instructionsBytes,
      `instructions/trace-mcp.md is ${bytes} bytes (budget ${BUDGETS.instructionsBytes})`,
    );
    assert.match(text, /tools\.trace\./);
    assert.match(text, /execute/);
    assert.match(text, /pack first/);
    assert.match(text, /verify_patch/);
    assert.match(text, /ok:true→STOP/);
    assert.match(text, /Native read\/edit\/grep\/glob\/shell on source are disabled/);
    assert.match(text, /get_env_vars/);
    assert.doesNotMatch(text, /register_edit/);
    assert.doesNotMatch(text, /index\.html/);
  });

  it('keeps the routing hints compact and adapter aware', () => {
    for (const hint of [ROUTING_HINT, ROUTING_HINT_V1]) {
      assert.ok(
        hint.length <= BUDGETS.routingHintChars,
        `routing hint is ${hint.length} chars (budget ${BUDGETS.routingHintChars})`,
      );
    }
    for (const hint of [RELATIONSHIP_HINT, RELATIONSHIP_HINT_V1]) {
      assert.ok(
        hint.length <= BUDGETS.relationshipHintChars,
        `relationship hint is ${hint.length} chars (budget ${BUDGETS.relationshipHintChars})`,
      );
    }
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
    assert.match(ROUTING_HINT, /tools\.trace\./);
    assert.match(ROUTING_HINT, /execute/);
    assert.match(ROUTING_HINT, /pack first/);
    assert.match(ROUTING_HINT, /verify_patch/);
    assert.match(ROUTING_HINT, /ok:true→STOP/);
    assert.match(ROUTING_HINT_V1, /FIRST trace_get_task_context/);
    assert.match(ROUTING_HINT_V1, /trace_verify_patch/);
    assert.match(ROUTING_HINT_V1, /mode:"pack"/);
    assert.match(ROUTING_HINT_V1, /trace_get_env_vars/);
    assert.match(RELATIONSHIP_HINT, /get_call_graph/);
    assert.match(RELATIONSHIP_HINT, /get_task_context\(pack\)/);
    assert.match(first, /FIRST in execute: tools\.trace\.get_task_context/);
    assert.match(first, /mode:"pack"/);
    assert.match(first, /verify_patch/);
    assert.match(first, /apply_on_pass:true/);
    assert.match(first, /question → answer from the pack/);
    assert.match(first, /no other calls/);
    assert.match(relationship, /relationship question/i);

    const firstV1 = buildFirstPromptHint('add a helper', 'v1') ?? '';
    const relationshipV1 = buildFirstPromptHint('who calls parseConfig?', 'v1') ?? '';
    assert.match(firstV1, /FIRST trace_get_task_context/);
    assert.match(firstV1, /trace_verify_patch/);
    assert.match(firstV1, /for edits or answer from the pack/);
    assert.ok(firstV1.length <= BUDGETS.firstPromptHintChars);
    assert.ok(relationshipV1.length <= BUDGETS.relationshipFirstPromptHintChars);
    for (const hint of [ROUTING_HINT_V1, RELATIONSHIP_HINT_V1, firstV1, relationshipV1]) {
      assert.match(hint, /trace_/);
      assert.doesNotMatch(hint, /tools\["trace"\]|tools\.trace\.|\bexecute\b|In Code Mode/);
    }
  });

  it('keeps the trace-mcp skill trimmed and documents one-shot + fallback flows', () => {
    const { bytes, text } = readAsset('../skills/trace-mcp/SKILL.md');
    assert.ok(
      bytes <= BUDGETS.skillBytes,
      `skills/trace-mcp/SKILL.md is ${bytes} bytes (budget ${BUDGETS.skillBytes})`,
    );
    assert.match(text, /name: trace-mcp/);
    assert.match(text, /FIRST `get_task_context/);
    assert.match(text, /"mode": "pack"/);
    assert.match(text, /verify_patch/);
    assert.match(text, /apply_on_pass": true|apply_on_pass: true/);
    assert.match(text, /ALL new files from `pack\.files`/);
    assert.match(text, /pack\.maxAttempts/);
    assert.match(text, /truncated:true/);
    assert.match(text, /register_edit/);
    assert.match(text, /index\.html/);
    assert.match(text, /style\.css/);
    assert.match(text, /app\.js/);
    assert.match(text, /Fallback \(no `verify_patch`\)/);
    assert.match(text, /get_project_map/);
    assert.match(text, /auto-reindexes/);
    assert.match(text, /tools\.trace\./);
    assert.match(text, /Promise\.allSettled/);
    assert.match(text, /trace_verify_patch/);
    assert.match(text, /get_env_vars/);
  });

  it('teaches pack -> patch -> verify -> apply in both slash commands', () => {
    for (const file of ['../commands/trace-context.md', '../commands/trace-impact.md']) {
      const { text } = readAsset(file);
      assert.match(text, /trace_get_task_context/);
      assert.match(text, /"mode": "pack"/);
      assert.match(text, /tools\.trace\.get_task_context/);
      assert.match(text, /trace_get_env_vars/);
    }
    const context = readAsset('../commands/trace-context.md').text;
    assert.match(context, /trace_verify_patch/);
    assert.match(context, /"apply_on_pass": true/);
    assert.match(context, /register_edit/);
  });
});
