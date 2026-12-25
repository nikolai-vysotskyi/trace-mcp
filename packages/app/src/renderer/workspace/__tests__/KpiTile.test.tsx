/**
 * @vitest-environment jsdom
 */
import { render } from '@testing-library/react';
import { describe, expect, it } from 'vitest';
import { KpiTile } from '../components/KpiTile';

describe('KpiTile (TRA-492)', () => {
  it('clamps the label to 1 line (13px) with truncation to preserve TILE_H', () => {
    const { container } = render(
      <KpiTile
        label="Benötigt Aufmerksamkeit"
        value={42}
        tone="warn"
        footnote="36% of 116 projects"
      />,
    );

    const labelContainer = container.querySelector('span.inline-flex');
    expect(labelContainer).not.toBeNull();
    expect(labelContainer?.getAttribute('style')).toContain('height: 13px');
    expect(labelContainer?.getAttribute('style')).toContain('min-height: 13px');
    expect(labelContainer?.getAttribute('style')).toContain('max-height: 13px');
    expect(labelContainer?.className).toContain('max-w-full');

    const labelText = labelContainer?.querySelector('.truncate');
    expect(labelText).not.toBeNull();
    expect(labelText?.textContent).toBe('Benötigt Aufmerksamkeit');
  });

  it('clamps the comparison slot to 2 lines (26px) with -webkit-line-clamp to preserve TILE_H', () => {
    const { container } = render(
      <KpiTile
        label="Files"
        value={105600}
        delta={105600}
        deltaCaption="vs 9 minutes ago"
      />,
    );

    const comparison = container.querySelector('span.line-clamp-2');
    expect(comparison).not.toBeNull();
    const style = comparison?.getAttribute('style') ?? '';
    expect(style).toContain('height: 26px');
    expect(style).toContain('min-height: 26px');
    expect(style).toContain('max-height: 26px');
    expect(style).toContain('overflow: hidden');
    expect(comparison?.className).toContain('line-clamp-2');
  });

  it('keeps the delta value on one line and lets the caption break (TRA-803)', () => {
    const { container } = render(
      <KpiTile label="Symbols" value={166_100} delta={22_300} deltaCaption="2 시간 전 대비" />,
    );

    // The number is one token: a break-word caption beside it split "+22.3k"
    // into "+22.3" and "k", which reads as a different number.
    const value = container.querySelector('.whitespace-nowrap');
    expect(value?.textContent).toBe('+22.3k');

    // The caption's wrapping is a class, not an inline style, so
    // `:lang(ko) .wrap-label { word-break: keep-all }` can win over it.
    const comparison = container.querySelector('span.line-clamp-2');
    expect(comparison?.className).toContain('wrap-label');
    expect(comparison?.getAttribute('style') ?? '').not.toContain('word-break');
  });

  it('reserves 26px even when footnote or delta is absent', () => {
    const { container } = render(
      <KpiTile
        label="Projects"
        value={10}
      />,
    );

    const comparison = container.querySelector('span.line-clamp-2');
    expect(comparison).not.toBeNull();
    const style = comparison?.getAttribute('style') ?? '';
    expect(style).toContain('height: 26px');
  });

  it('compacts the tile geometry (10px/14px padding, 26/28px value) without dropping the comparison', () => {
    const { container } = render(<KpiTile label="Projects" value={10} footnote="36% of 116 projects" />);
    const tile = container.firstElementChild as HTMLElement;
    expect(tile.style.padding).toBe('10px 14px');
    expect(tile.className).toContain('gap-0.5');
    const value = container.querySelector('[data-kpi-value]') as HTMLElement;
    expect(value.style.fontSize).toBe('26px');
    expect(value.style.lineHeight).toBe('28px');
    // 10 + 13 + 2 + 28 + 2 + 26 + 10 + hairline = the 92px TILE_H.
    expect(container.querySelector('span.line-clamp-2')).not.toBeNull();
  });

  it('sizes the pending value skeleton to the compact value line', () => {
    const { container } = render(<KpiTile label="Files" value={0} pending />);
    const skeleton = container.querySelector('.ws-skel') as HTMLElement;
    expect(skeleton.style.height).toBe('24px');
    expect(skeleton.style.margin).toBe('2px 0px');
  });

  it('omits comparison slot in dense mode', () => {
    const { container } = render(
      <KpiTile
        label="Projects"
        value={10}
        dense
        footnote="footnote text"
      />,
    );

    const comparison = container.querySelector('span.line-clamp-2');
    expect(comparison).toBeNull();
  });
});
