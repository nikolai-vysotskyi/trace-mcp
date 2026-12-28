import { isSensitiveFile } from '../../utils/security.js';

export function isExternalPath(filePath: string): boolean {
  return filePath.startsWith('__external__/') || filePath.includes('/__external__/');
}

function isEnvPackPath(relPath: string): boolean {
  const base = relPath.slice(relPath.lastIndexOf('/') + 1).toLowerCase();
  return base === '.env' || base.startsWith('.env.') || base.endsWith('.env');
}

/** Sensitive credential paths and env files are never eligible for a pack. */
const SOURCE_EXTENSIONS = new Set(
  'ts tsx js jsx mjs cjs py go rs java kt rb php cs cpp c h swift scala vue svelte'.split(' '),
);

export function isSourcePath(relPath: string): boolean {
  const dot = relPath.lastIndexOf('.');
  return dot >= 0 && SOURCE_EXTENSIONS.has(relPath.slice(dot + 1).toLowerCase());
}

/**
 * Files verify_patch may touch without the pack listing them. Not manifests, CI,
 * hooks or agent settings (`.claude/`, `.mcp.json`, `.github/`): those can run
 * code, and editing them has to go through the host's own permission prompt.
 */
export function isUnlistedPathEditable(relPath: string): boolean {
  return isSourcePath(relPath) && !isRestrictedPackPath(relPath) && !isAutomationPath(relPath);
}

/** Dotfiles that only describe the project and cannot make a tool run anything. */
const INERT_DOTFILES = new Set([
  '.gitignore',
  '.gitattributes',
  '.gitkeep',
  '.dockerignore',
  '.npmignore',
  '.editorconfig',
  '.nvmrc',
  '.prettierignore',
]);

/**
 * Agent, editor, hook and CI configuration lives in dot-paths and can run code
 * later, so an agent has to change it through the host's own prompt. Everything
 * dotted counts, because a list of the dangerous ones is never complete.
 */
export function isAutomationPath(relPath: string): boolean {
  const parts = relPath.toLowerCase().split('/');
  const base = parts.pop() ?? '';
  return (
    parts.some((part) => part.startsWith('.')) ||
    (base.startsWith('.') && !INERT_DOTFILES.has(base))
  );
}

export function isRestrictedPackPath(relPath: string): boolean {
  return isExternalPath(relPath) || isSensitiveFile(relPath) || isEnvPackPath(relPath);
}
