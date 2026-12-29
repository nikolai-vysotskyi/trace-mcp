/**
 * On-disk storage for task packs and verification logs.
 *
 * Layout under the trace data dir (`TRACE_MCP_HOME`, i.e. `~/.trace` by
 * default or `$TRACE_MCP_DATA_DIR`):
 *
 *   task_packs/<packId>.json          pack + persisted attempt counters
 *   verify_logs/<packId>/attempt-<n>.log   full captured check output
 *
 * The pack writer lives with `get_task_context(mode: "pack")`; this module is
 * the reader/updater so `verify_patch` and the pack builder agree on the
 * format from the shared contract.
 */
import fs from 'node:fs';
import path from 'node:path';
import { TRACE_MCP_HOME } from '../../global.js';
import { atomicWriteJson } from '../../utils/atomic-write.js';
import { redactSecrets } from '../../utils/secret-scanner.js';
import type { TaskPack } from './types.js';

export const TASK_PACKS_DIR = path.join(TRACE_MCP_HOME, 'task_packs');
export const VERIFY_LOGS_DIR = path.join(TRACE_MCP_HOME, 'verify_logs');

/** Pack ids are short identifiers (the contract writes 16 lowercase hex chars). */
const PACK_ID_PATTERN = /^[A-Za-z0-9_-]{1,128}$/;

export function isValidPackId(packId: unknown): packId is string {
  return typeof packId === 'string' && PACK_ID_PATTERN.test(packId);
}

export function packFilePath(packId: string): string {
  return path.join(TASK_PACKS_DIR, `${packId}.json`);
}

export function verifyLogPath(packId: string, attempt: number): string {
  return path.join(VERIFY_LOGS_DIR, packId, `attempt-${attempt}.log`);
}

/** Read a pack, or null when missing/unreadable/not a JSON object. */
export function readPack(packId: string): TaskPack | null {
  if (!isValidPackId(packId)) return null;
  try {
    const raw = fs.readFileSync(packFilePath(packId), 'utf8');
    const parsed: unknown = JSON.parse(raw);
    if (!parsed || typeof parsed !== 'object' || Array.isArray(parsed)) return null;
    return parsed as TaskPack;
  } catch {
    return null;
  }
}

/** Persist a pack, creating the directory on first use. */
export function writePack(packId: string, pack: TaskPack): void {
  fs.mkdirSync(TASK_PACKS_DIR, { recursive: true });
  atomicWriteJson(packFilePath(packId), pack);
}

/** Persist one attempt's full log output (secrets masked). Returns the absolute log path. */
export function writeVerifyLog(packId: string, attempt: number, body: string): string {
  const logPath = verifyLogPath(packId, attempt);
  fs.mkdirSync(path.dirname(logPath), { recursive: true });
  fs.writeFileSync(logPath, redactSecrets(body), 'utf8');
  return logPath;
}
