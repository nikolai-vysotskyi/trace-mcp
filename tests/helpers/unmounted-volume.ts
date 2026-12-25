/**
 * Fixture paths for a registered project that sits on a volume which is not
 * mounted right now.
 *
 * The shared missing-root policy protects such projects on every platform, but
 * the shape of "unmounted volume" is platform-specific:
 * - POSIX: a directory under `/Volumes` whose volume directory is absent.
 * - Windows: a drive-letter root (`Z:\`) that does not resolve because the
 *   drive is not attached.
 *
 * Returns null when every candidate volume exists (rare on a machine with many
 * mapped drives). Callers should skip in that case rather than assert a false
 * premise.
 */
import fs from 'node:fs';
import path from 'node:path';

export interface UnmountedVolumeFixture {
  /** The absent volume root: `/Volumes/<name>` or `Z:\`. */
  volumeRoot: string;
  /** A project path underneath that absent volume. */
  projectRoot: string;
}

let counter = 0;

const WINDOWS_DRIVE_LETTERS = 'ZYXWVUTSRQPONMLKJIHGFED';

export function unmountedVolumeFixture(
  label: string,
  projectLeaf = 'project',
): UnmountedVolumeFixture | null {
  if (process.platform === 'win32') {
    for (const letter of WINDOWS_DRIVE_LETTERS) {
      const volumeRoot = `${letter}:\\`;
      if (fs.existsSync(volumeRoot)) continue;
      return {
        volumeRoot,
        projectRoot: path.join(
          volumeRoot,
          `trace-mcp-unmounted-${label}-${process.pid}-${++counter}`,
          projectLeaf,
        ),
      };
    }
    return null;
  }

  const volumeRoot = path.join(
    '/Volumes',
    `trace-mcp-unmounted-${label}-${process.pid}-${Date.now()}-${++counter}`,
  );
  if (fs.existsSync(volumeRoot)) return null;
  return {
    volumeRoot,
    projectRoot: path.join(volumeRoot, projectLeaf),
  };
}
