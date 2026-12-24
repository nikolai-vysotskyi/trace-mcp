/* The graph canvas is a continuously repainting WebGL surface. Any
   backdrop-filter over it (overlay cards, legend, popovers, FPS badge) forces
   the GPU process to re-blur its region every frame, so the graph's floating
   overlays use an opaque surface instead. */

import { readFileSync } from 'node:fs';
import { fileURLToPath } from 'node:url';
import { describe, expect, it } from 'vitest';

const gpu = readFileSync(
  fileURLToPath(new URL('../GraphExplorerGPU.tsx', import.meta.url)),
  'utf8',
);
const tokens = readFileSync(
  fileURLToPath(new URL('../../styles/tokens.css', import.meta.url)),
  'utf8',
);

describe('graph canvas overlays', () => {
  it('never apply a backdrop filter over the canvas', () => {
    const css = [...gpu.matchAll(/(?:-webkit-)?backdrop-filter:\s*([^;]+);/g)].map((m) =>
      m[1].trim(),
    );
    expect(css.every((v) => v === 'none')).toBe(true);
    expect(gpu).not.toMatch(/backdropFilter\s*:/);
    expect(gpu).not.toMatch(/WebkitBackdropFilter\s*:/);
  });

  it('uses an opaque overlay material', () => {
    const rule = tokens.match(/\.viz-glass\s*\{([^{}]*)\}/)?.[1] ?? '';
    expect(rule).toMatch(/background:\s*var\(--viz-glass\)/);
    expect(rule).not.toMatch(/backdrop-filter/);
    expect(tokens).not.toMatch(/--viz-glass:\s*color-mix/);
  });
});
