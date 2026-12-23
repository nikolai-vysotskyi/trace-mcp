/**
 * Minimal, dependency-free MCP stdio client (newline-delimited JSON-RPC 2.0).
 *
 * The quality benchmark drives both the TypeScript and the Rust engine through
 * the same wire protocol so latency and payload measurements are
 * apples-to-apples: same initialize handshake, same `tools/call`, same text
 * extraction from `content[0].text`.
 */

import { spawn, type ChildProcessWithoutNullStreams } from 'node:child_process';

export interface McpToolInfo {
  name: string;
  description?: string;
  inputSchema?: unknown;
}

export interface McpCallResult {
  /** Concatenated `text` content blocks returned by the tool. */
  text: string;
  isError: boolean;
  /** Wall-clock milliseconds from write to matching JSON-RPC response. */
  latencyMs: number;
  raw: unknown;
}

interface JsonRpcResponse {
  jsonrpc?: string;
  id?: number | string | null;
  result?: unknown;
  error?: { code?: number; message?: string; data?: unknown };
}

interface PendingRequest {
  resolve: (value: unknown) => void;
  reject: (error: Error) => void;
  timer: NodeJS.Timeout;
  label: string;
}

export interface SpawnMcpOptions {
  command: string;
  args: string[];
  cwd: string;
  env?: NodeJS.ProcessEnv;
  /** Per-request timeout, default 120s. */
  requestTimeoutMs?: number;
}

export class McpStdioClient {
  private child: ChildProcessWithoutNullStreams | null = null;
  private nextId = 1;
  private pending = new Map<number, PendingRequest>();
  private stdoutBuffer = '';
  private stderrTail = '';
  private exited: { code: number | null; signal: NodeJS.Signals | null } | null = null;
  private readonly options: SpawnMcpOptions;

  constructor(options: SpawnMcpOptions) {
    this.options = options;
  }

  get stderr(): string {
    return this.stderrTail;
  }

  async connect(): Promise<void> {
    const { command, args, cwd, env, requestTimeoutMs = 120_000 } = this.options;
    this.child = spawn(command, args, {
      cwd,
      env: env ?? process.env,
      stdio: ['pipe', 'pipe', 'pipe'],
    }) as ChildProcessWithoutNullStreams;

    this.child.stdout.setEncoding('utf8');
    this.child.stderr.setEncoding('utf8');
    this.child.stdout.on('data', (chunk: string) => this.onStdout(chunk));
    this.child.stderr.on('data', (chunk: string) => {
      this.stderrTail = (this.stderrTail + chunk).slice(-8_192);
    });
    // A child that exits while a request write is in flight (or during close)
    // emits an async EPIPE on stdin. Without a listener that becomes an
    // uncaught exception and aborts the whole benchmark; instead, reject the
    // in-flight requests so the task is recorded as an engine error.
    this.child.stdin.on('error', (error: Error) => {
      this.rejectAllPending(new Error(`MCP server stdin error: ${error.message}`));
    });
    this.child.on('exit', (code, signal) => {
      this.exited = { code, signal };
      this.rejectAllPending(new Error(`MCP server exited (code=${code}, signal=${signal})`));
    });
    this.child.on('error', (error) => {
      this.rejectAllPending(error);
    });

    // initialize request
    await this.request(
      'initialize',
      {
        protocolVersion: '2024-11-05',
        capabilities: {},
        clientInfo: { name: 'trace-mcp-quality-bench', version: '0.1.0' },
      },
      requestTimeoutMs,
    );
    // notifications/initialized (no id, no response expected)
    this.write({ jsonrpc: '2.0', method: 'notifications/initialized' });
  }

  async listTools(): Promise<McpToolInfo[]> {
    const result = (await this.request('tools/list', {}, 30_000)) as {
      tools?: McpToolInfo[];
    };
    return result?.tools ?? [];
  }

  async callTool(name: string, args: Record<string, unknown>): Promise<McpCallResult> {
    const started = performance.now();
    const result = (await this.request('tools/call', { name, arguments: args }, undefined)) as {
      content?: Array<{ type?: string; text?: string }>;
      isError?: boolean;
    };
    const latencyMs = performance.now() - started;
    const text = (result?.content ?? [])
      .filter((block) => block?.type === 'text' && typeof block.text === 'string')
      .map((block) => block.text as string)
      .join('\n');
    return {
      text,
      isError: result?.isError === true,
      latencyMs,
      raw: result,
    };
  }

  async close(): Promise<void> {
    if (!this.child) return;
    const child = this.child;
    this.child = null;
    this.rejectAllPending(new Error('MCP client closed while waiting for a request'));
    if (this.exited) return;
    await new Promise<void>((resolve) => {
      const done = () => resolve();
      child.once('exit', done);
      try {
        child.stdin.end();
      } catch {
        // ignore
      }
      const timer = setTimeout(() => {
        try {
          child.kill('SIGTERM');
        } catch {
          // ignore
        }
        setTimeout(() => {
          try {
            child.kill('SIGKILL');
          } catch {
            // ignore
          }
          resolve();
        }, 1_000).unref();
      }, 2_000);
      timer.unref();
      // If the process has already exited between the check and here, the
      // 'exit' event may not fire again.
      if (child.exitCode !== null || child.signalCode !== null) {
        clearTimeout(timer);
        resolve();
      }
    });
  }

  private rejectAllPending(error: Error): void {
    for (const [id, pending] of this.pending) {
      this.pending.delete(id);
      clearTimeout(pending.timer);
      pending.reject(error);
    }
  }

  private request(method: string, params: unknown, timeoutMs?: number): Promise<unknown> {
    if (!this.child || this.exited) {
      return Promise.reject(new Error(`MCP server is not running (request ${method})`));
    }
    const id = this.nextId++;
    const timeout = timeoutMs ?? this.options.requestTimeoutMs ?? 120_000;
    return new Promise<unknown>((resolve, reject) => {
      const timer = setTimeout(() => {
        this.pending.delete(id);
        reject(new Error(`MCP request ${method} timed out after ${timeout}ms`));
      }, timeout);
      this.pending.set(id, { resolve, reject, timer, label: method });
      this.write({ jsonrpc: '2.0', id, method, params });
    });
  }

  private write(payload: unknown): void {
    if (!this.child || this.child.killed || this.child.stdin.destroyed) {
      throw new Error('MCP server stdin is not writable');
    }
    this.child.stdin.write(`${JSON.stringify(payload)}\n`);
  }

  private onStdout(chunk: string): void {
    this.stdoutBuffer += chunk;
    let newline = this.stdoutBuffer.indexOf('\n');
    while (newline !== -1) {
      const line = this.stdoutBuffer.slice(0, newline).trim();
      this.stdoutBuffer = this.stdoutBuffer.slice(newline + 1);
      if (line.length > 0) this.handleLine(line);
      newline = this.stdoutBuffer.indexOf('\n');
    }
  }

  private handleLine(line: string): void {
    let message: JsonRpcResponse;
    try {
      message = JSON.parse(line) as JsonRpcResponse;
    } catch {
      // Not JSON-RPC (stray log line on stdout) — keep it for diagnostics.
      this.stderrTail = (this.stderrTail + `\n[stdout] ${line}`).slice(-8_192);
      return;
    }
    if (message.id === undefined || message.id === null) {
      // Notification (e.g. notifications/tools/list_changed) — ignore.
      return;
    }
    const pending = this.pending.get(Number(message.id));
    if (!pending) return;
    this.pending.delete(Number(message.id));
    clearTimeout(pending.timer);
    if (message.error) {
      const detail = message.error.message ?? JSON.stringify(message.error);
      pending.reject(new Error(`MCP error in ${pending.label}: ${detail}`));
    } else {
      pending.resolve(message.result);
    }
  }
}
