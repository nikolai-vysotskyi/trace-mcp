/**
 * Deterministic JSON writer for benchmark result files.
 *
 * Matches the repository's Biome formatting for these files (100-column
 * width, two-space indent, objects multi-line): arrays collapse onto one line
 * when the planted line fits, objects keep one field per line. Using this in
 * `--update`/`--out` keeps re-baselined results `biome check`-clean without a
 * second formatter step.
 */
const LINE_WIDTH = 100;

function inlineJson(value: unknown): string {
  if (Array.isArray(value)) return `[${value.map(inlineJson).join(', ')}]`;
  if (value && typeof value === 'object') {
    const entries = Object.entries(value as Record<string, unknown>).filter(
      ([, child]) => child !== undefined,
    );
    if (entries.length === 0) return '{}';
    return `{ ${entries.map(([key, child]) => `${JSON.stringify(key)}: ${inlineJson(child)}`).join(', ')} }`;
  }
  return JSON.stringify(value) ?? 'null';
}

function printValue(value: unknown, indent: number, prefixLength: number): string {
  if (Array.isArray(value)) {
    // Biome keeps arrays of (multiline) objects expanded; primitive arrays
    // collapse when the planted line fits.
    const hasObjectItem = value.some(
      (item) => item !== null && typeof item === 'object' && !Array.isArray(item),
    );
    const inline = hasObjectItem ? null : inlineJson(value);
    if (inline !== null && indent + prefixLength + inline.length <= LINE_WIDTH) return inline;
    const pad = ' '.repeat(indent + 2);
    return `[\n${value.map((item) => pad + printValue(item, indent + 2, 0)).join(',\n')}\n${' '.repeat(indent)}]`;
  }
  if (value && typeof value === 'object') {
    const entries = Object.entries(value as Record<string, unknown>).filter(
      ([, child]) => child !== undefined,
    );
    if (entries.length === 0) return '{}';
    const pad = ' '.repeat(indent + 2);
    const body = entries
      .map(([key, child]) => {
        const prefix = `${JSON.stringify(key)}: `;
        return `${pad}${prefix}${printValue(child, indent + 2, prefix.length)}`;
      })
      .join(',\n');
    return `{\n${body}\n${' '.repeat(indent)}}`;
  }
  return JSON.stringify(value) ?? 'null';
}

export function stringifyBenchmarkJson(value: unknown): string {
  return `${printValue(value, 0, 0)}\n`;
}
