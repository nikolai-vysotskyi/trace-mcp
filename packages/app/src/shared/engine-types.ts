/**
 * Engine selection types shared by the Electron main process, the preload
 * bridge and the renderer. Mirrors `Engine` / `resolve_engine` in
 * `rust/crates/trace-cli/src/launcher.rs` and the postinstall control plane.
 */

/** The two engines a user can choose in Settings. */
export type EngineChoice = 'rust' | 'ts';

/** A configured value: `auto` is accepted as a compatibility alias for rust. */
export type EngineValue = EngineChoice | 'auto';

export type EngineSource = 'TRACE_MCP_NO_RUST' | 'env' | 'launcher.env' | 'default';

export type RustBinarySource =
  | 'TRACE_MCP_RUST_BIN'
  | 'launcher.env'
  | 'payload'
  | 'optional-package';

/** An environment variable that currently overrides the persisted choice. */
export interface EngineEnvOverride {
  variable: 'TRACE_MCP_ENGINE' | 'TRACE_ENGINE' | 'TRACE_MCP_NO_RUST';
  value: string;
}

export interface EngineStatus {
  /** Engine requested by env → launcher.env → default precedence. */
  configured: EngineValue;
  /** Engine a server invocation would actually run (ts when Rust is unusable). */
  effective: EngineChoice;
  /** Where `configured` came from. */
  source: EngineSource;
  /** True when rust/auto was requested but no usable Rust binary was found. */
  fallback: boolean;
  /** Set when the environment overrides the persisted choice (and the UI). */
  envOverride: EngineEnvOverride | null;
  /** Persisted `TRACE_MCP_ENGINE` / `TRACE_ENGINE` value in launcher.env. */
  persisted: EngineValue | null;
  defaultEngine: 'rust';
  rustBinary: {
    path: string | null;
    exists: boolean;
    usable: boolean;
    source: RustBinarySource | null;
  };
  launcherEnvPath: string;
  launcherEnvExists: boolean;
}

export interface EngineSetResult {
  ok: boolean;
  changed?: boolean;
  error?: string;
  status?: EngineStatus;
}
