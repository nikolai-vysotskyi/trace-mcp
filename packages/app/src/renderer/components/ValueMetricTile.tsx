/**
 * One value metric tile: a label, a compact number with its unit, and an
 * optional hover/focus explanation (the `title` attribute — assistive tech gets
 * the same sentence through `aria-label`).
 *
 * `empty` is a state, not a zero: "None yet" plus the muted label tells a new
 * install what will appear here, where a bare 0 reads as a broken counter.
 */
export interface ValueMetricTileProps {
  label: string;
  value: string;
  unit?: string;
  /** Plain-language explanation, also used as the native tooltip. */
  help?: string;
  /** True when nothing has been recorded yet. */
  empty?: boolean;
}

export function ValueMetricTile({ label, value, unit, help, empty = false }: ValueMetricTileProps) {
  const ariaLabel = help ? `${label}: ${value}. ${help}` : `${label}: ${value}`;
  return (
    <div
      role="group"
      aria-label={ariaLabel}
      title={help}
      className="flex flex-col gap-0.5 px-3 py-2.5 min-w-0"
      style={{
        background: 'var(--surface)',
        borderRadius: 12,
        border: '0.5px solid var(--separator)',
      }}
    >
      <span
        className="text-[11px] leading-[13px] truncate"
        style={{ color: 'var(--label-secondary)' }}
      >
        {label}
      </span>
      <span className="flex items-baseline gap-1 min-w-0">
        <span
          className="text-[20px] leading-6 font-semibold tabular-nums truncate"
          style={{
            color: empty ? 'var(--label-secondary)' : 'var(--label)',
            letterSpacing: '-0.01em',
          }}
        >
          {value}
        </span>
        {unit && !empty && (
          <span
            className="text-[11px] leading-[13px] shrink-0"
            style={{ color: 'var(--label-secondary)' }}
          >
            {unit}
          </span>
        )}
      </span>
    </div>
  );
}
