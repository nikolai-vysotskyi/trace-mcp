/**
 * A first-time contextual help note: one plain-language sentence of
 * explanation next to the figure or control it explains.
 *
 * Always visible rather than hover-only, so keyboard and touch readers get the
 * same help as a pointer user. `InfoTip` is the compact value tile's tooltip
 * companion.
 */
import type { ReactNode } from 'react';
import { Icon } from '../lattice/icons';

export function InfoNote({ children }: { children: ReactNode }) {
  return (
    <p
      role="note"
      className="flex items-start gap-1.5 px-1 text-[11px] leading-[15px]"
      style={{ color: 'var(--label-secondary)', margin: 0 }}
    >
      <span aria-hidden="true" className="shrink-0 mt-[1px]">
        <Icon name="help" size={12} />
      </span>
      <span className="min-w-0">{children}</span>
    </p>
  );
}
