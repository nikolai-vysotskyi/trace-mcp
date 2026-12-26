import { isSensitiveFile } from '../../utils/security.js';

export function isExternalPath(filePath: string): boolean {
  return filePath.startsWith('__external__/') || filePath.includes('/__external__/');
}

function isEnvPackPath(relPath: string): boolean {
  const base = relPath.slice(relPath.lastIndexOf('/') + 1).toLowerCase();
  return base === '.env' || base.startsWith('.env.') || base.endsWith('.env');
}

/** Sensitive credential paths and env files are never eligible for a pack. */
export function isRestrictedPackPath(relPath: string): boolean {
  return isExternalPath(relPath) || isSensitiveFile(relPath) || isEnvPackPath(relPath);
}
