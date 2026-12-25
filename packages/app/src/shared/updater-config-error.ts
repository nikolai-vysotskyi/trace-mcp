/**
 * The electron-updater config file (`app-update.yml` in a packaged app,
 * `dev-app-update.yml` in development) is written by electron-builder for a
 * publishable build. A locally packed or prerelease bundle can arrive without
 * it, and electron-updater then rejects every check with the raw filesystem
 * error (`ENOENT: no such file or directory, open '.../app-update.yml'`).
 *
 * Both processes share this matcher: the main process treats it as "the
 * electron-updater channel is unavailable" and falls back to the npm/GitHub
 * check, while the renderer uses it as a last line of defence so that raw
 * filesystem error can never reach the UI even from an older main process.
 */
export function isUpdaterConfigErrorMessage(message: string | undefined | null): boolean {
  if (!message) return false;
  if (!/(?:dev-)?app-update\.yml/i.test(message)) return false;
  return /(?:ENOENT|EACCES|EISDIR|no such file|not found|missing|unable to read|cannot read|invalid|empty|yaml)/i.test(
    message,
  );
}
