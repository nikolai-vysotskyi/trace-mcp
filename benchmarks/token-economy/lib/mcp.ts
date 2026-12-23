/**
 * Minimal newline-delimited JSON-RPC MCP client over stdio.
 *
 * Deliberately does not use the MCP SDK client: the point of the benchmark is
 * to measure what a real host receives on the wire, and a small explicit client
 * keeps initialization, `tools/list`, `tools/call`, and error/timeout handling
 * visible (and testable) in one place.
 */
import { spawn, type ChildProcessWithoutNullStreams } from 'node:child_process';
import { StringDecoder } from 'node:string_decoder';
import type { Arm } from './fixture.js';
import { LOCAL_ONLY_BLOCKER, REPO_ROOT, RUST_BINARY, TS_CLI } from './fixture.js';
import type { Engine } from './types.js';

export interface InitializeResult {
  protocolVersion?: string;
  instructions?: string;
  serverInfo?: { name?: string; version?: string };
  capabilities?: Record<string, unknown>;
}

export interface ToolDescriptor {
  name: string;
  description?: string;
  inputSchema?: Record<string, unknown>;
}

export interface ToolCallResult {
  text: string;
  isError: boolean;
  raw: unknown;
}

export interface SessionOptions {
  engine: Engine;
  arm: Arm;
  preset: string;
  /** Sent as `clientInfo.name`; drives host-profile detection. */
  clientName?: string;
  /** TS local backend starts empty; call `reindex` once after initialize. */
  warmup?: boolean;
  timeoutMs?: number;
}

export const GENERIC_CLIENT_NAME = 'token-economy-bench';

export class McpSession {
  private readonly child: ChildProcessWithoutNullStreams;
  private readonly timeoutMs: number;
  private readonly pending = new Map<
    number,
    { resolve: (value: unknown) => void; reject: (error: Error) => void; method: string }
  >();
  private buffer = '';
  private nextId = 0;
  private stderr = '';
  private closed = false;

  private constructor(child: ChildProcessWithoutNullStreams, timeoutMs: number) {
    this.child = child;
    this.timeoutMs = timeoutMs;
    // Persistent decoders keep multibyte UTF-8 characters split across pipe
    // chunks intact; `chunk.toString()` per chunk would emit U+FFFD.
    const stdoutDecoder = new StringDecoder('utf8');
    const stderrDecoder = new StringDecoder('utf8');
    child.stderr.on('data', (chunk: Buffer) => {
      this.stderr = `${this.stderr}${stderrDecoder.write(chunk)}`.slice(-4000);
    });
    child.stdout.on('data', (chunk: Buffer) => {
      this.onData(stdoutDecoder.write(chunk));
    });
    child.on('error', (err) => this.failAll(err));
    child.on('exit', (code, signal) => {
      if (!this.closed) {
        this.failAll(
          new Error(`server exited (code=${code}, signal=${signal}): ${this.stderr.slice(-500)}`),
        );
      }
    });
  }

  static start(options: SessionOptions): McpSession {
    const { arm, engine, preset } = options;
    let command: string;
    let args: string[];
    if (engine === 'ts') {
      command = 'node';
      args = ['--import', LOCAL_ONLY_BLOCKER, TS_CLI, 'serve', '--preset', preset];
    } else {
      if (!arm.rustDb) throw new Error('Rust arm has no database path');
      command = RUST_BINARY;
      args = ['serve', '--stdio', '--root', arm.root, '--db', arm.rustDb, '--preset', preset];
    }
    const child = spawn(command, args, {
      cwd: arm.root,
      env: arm.env,
      stdio: ['pipe', 'pipe', 'pipe'],
    });
    return new McpSession(child, options.timeoutMs ?? 60_000);
  }

  private onData(chunk: string): void {
    this.buffer += chunk;
    let newline: number;
    while ((newline = this.buffer.indexOf('\n')) >= 0) {
      const line = this.buffer.slice(0, newline);
      this.buffer = this.buffer.slice(newline + 1);
      if (!line.trim()) continue;
      let message: { id?: number; result?: unknown; error?: { code?: number; message?: string } };
      try {
        message = JSON.parse(line);
      } catch {
        continue; // non-JSON stdout noise is not a protocol response
      }
      if (typeof message.id === 'number' && this.pending.has(message.id)) {
        const entry = this.pending.get(message.id)!;
        this.pending.delete(message.id);
        if (message.error) {
          entry.reject(
            new Error(
              `JSON-RPC error for ${entry.method}: ${JSON.stringify(message.error).slice(0, 400)}`,
            ),
          );
        } else {
          entry.resolve(message.result);
        }
      }
    }
  }

  private failAll(error: Error): void {
    for (const [, entry] of this.pending) entry.reject(error);
    this.pending.clear();
  }

  private request<T>(method: string, params: Record<string, unknown> = {}): Promise<T> {
    if (this.closed) return Promise.reject(new Error('session is closed'));
    const id = ++this.nextId;
    return new Promise<T>((resolve, reject) => {
      const timer = setTimeout(() => {
        this.pending.delete(id);
        reject(
          new Error(
            `timeout after ${this.timeoutMs}ms waiting for ${method}: ${this.stderr.slice(-300)}`,
          ),
        );
      }, this.timeoutMs);
      this.pending.set(id, {
        method,
        resolve: (value) => {
          clearTimeout(timer);
          resolve(value as T);
        },
        reject: (error) => {
          clearTimeout(timer);
          reject(error);
        },
      });
      this.child.stdin.write(`${JSON.stringify({ jsonrpc: '2.0', id, method, params })}\n`);
    });
  }

  private notify(method: string, params: Record<string, unknown> = {}): void {
    if (this.closed) return;
    this.child.stdin.write(`${JSON.stringify({ jsonrpc: '2.0', method, params })}\n`);
  }

  async initialize(clientName = GENERIC_CLIENT_NAME): Promise<InitializeResult> {
    const result = await this.request<InitializeResult>('initialize', {
      protocolVersion: '2024-11-05',
      capabilities: {},
      clientInfo: { name: clientName, version: '1' },
    });
    this.notify('notifications/initialized');
    return result;
  }

  async listTools(): Promise<ToolDescriptor[]> {
    const result = await this.request<{ tools?: ToolDescriptor[] }>('tools/list');
    if (!Array.isArray(result?.tools)) {
      throw new Error(
        `tools/list returned no tools array: ${JSON.stringify(result).slice(0, 200)}`,
      );
    }
    return result.tools;
  }

  async callTool(name: string, args: Record<string, unknown> = {}): Promise<ToolCallResult> {
    const result = await this.request<{
      content?: Array<{ type?: string; text?: string }>;
      isError?: boolean;
    }>('tools/call', { name, arguments: args });
    const text = (result?.content ?? [])
      .map((item) => (typeof item?.text === 'string' ? item.text : ''))
      .join('');
    return { text, isError: result?.isError === true, raw: result };
  }

  /** Close stdin and stop the child; safe to call more than once. */
  async close(): Promise<void> {
    if (this.closed) return;
    this.closed = true;
    try {
      this.child.stdin.end();
    } catch {
      // already closed
    }
    await new Promise<void>((resolve) => {
      if (this.child.exitCode !== null || this.child.signalCode !== null) {
        resolve();
        return;
      }
      const timer = setTimeout(() => {
        try {
          this.child.kill('SIGKILL');
        } catch {
          // exited
        }
        resolve();
      }, 1500);
      this.child.once('exit', () => {
        clearTimeout(timer);
        resolve();
      });
      try {
        this.child.kill('SIGTERM');
      } catch {
        clearTimeout(timer);
        resolve();
      }
    });
  }
}

export interface StartedSession {
  session: McpSession;
  init: InitializeResult;
  tools: ToolDescriptor[];
}

/**
 * Spawn a session, initialize it (optionally warming the TS local index via
 * `reindex`), and return the handshake result plus the advertised tools.
 */
export async function startSession(options: SessionOptions): Promise<StartedSession> {
  const session = McpSession.start(options);
  try {
    const init = await session.initialize(options.clientName);
    if (options.warmup && options.engine === 'ts') {
      const warmup = await session.callTool('reindex', {});
      if (warmup.isError) {
        throw new Error(`reindex warmup failed: ${warmup.text.slice(0, 300)}`);
      }
    }
    const tools = await session.listTools();
    return { session, init, tools };
  } catch (error) {
    await session.close();
    throw error;
  }
}

export const RUST_BINARY_PATH = RUST_BINARY;
export const REPO_ROOT_PATH = REPO_ROOT;
