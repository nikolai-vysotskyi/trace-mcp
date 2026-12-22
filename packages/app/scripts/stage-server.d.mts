/* Types for the build script, so `src/main/__tests__/stage-server.test.ts` can
   import it under `tsc --noEmit` without the script itself becoming TypeScript
   — electron-builder's `beforePack` loads it directly, uncompiled. */

export declare const PAYLOAD_ROOTS: string[];

export declare const CLI_FALLBACK_ROOTS: string[];

export declare const PAYLOAD_GRAMMARS: string[];

export declare function rustBridgeSource(): string;

export declare function collectClosure(
  roots: string[],
  from: string,
  opts?: {
    resolve?: (name: string, base: string) => string | null;
    targetOs?: string;
    targetCpu?: string;
  },
): { found: Map<string, string>; missing: string[] };

export declare function assertStagedArch(
  payloadDir: string,
  targetCpu: string,
  inspect?: (file: string) => string | null,
): void;

export declare function rustTargetFor(
  targetOs: string,
  targetCpu: string,
  libc?: string,
): {
  label: string;
  triple: string;
  pkg: string;
  os: string;
  cpu: string;
  libc: string | null;
  arch: string;
  binaryFormat: string;
  archiveExt: string;
  exe: boolean;
};

export declare function findRustBinary(opts?: {
  targetOs?: string;
  targetCpu?: string;
  targetArch?: string;
  libc?: string;
  repoRoot?: string;
  rustBin?: string;
  rustBinariesDir?: string;
}): {
  path: string | null;
  target: { label: string; triple: string; exe: boolean };
};

export declare function stageRustBinary(
  payloadDir: string,
  opts?: {
    targetArch?: string;
    targetOs?: string;
    libc?: string;
    version?: string;
    requireRust?: boolean;
    repoRoot?: string;
    rustBin?: string;
    rustBinariesDir?: string;
  },
):
  | { staged: false; label: string; reason: string }
  | {
      staged: true;
      label: string;
      binName: string;
      version: string;
      directPath: string;
      packagePath: string;
      packageLayout: 'symlink' | 'hardlink' | 'copy';
      launcher: boolean;
      source: string;
    };

export declare function stageServer(opts?: {
  targetArch?: string;
  targetOs?: string;
  libc?: string;
  rustBin?: string;
  rustBinariesDir?: string;
  requireRust?: boolean;
  fullTsPayload?: boolean;
  slimRustPayload?: boolean;
  repoRoot?: string;
  payloadDir?: string;
}): {
  version: string;
  packages: number;
  mode: 'rust' | 'ts';
  rust:
    | { staged: false; label: string; reason: string }
    | {
        staged: true;
        label: string;
        binName: string;
        version: string;
        directPath: string;
        packagePath: string;
        packageLayout: 'symlink' | 'hardlink' | 'copy';
        launcher: boolean;
        source: string;
      };
};

declare function beforePack(context?: { arch?: number; electronPlatformName?: string }): void;
export default beforePack;
