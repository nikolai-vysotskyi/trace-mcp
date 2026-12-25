/**
 * Lightweight horizontal bar chart for per-tool savings.
 *
 * CSS bars, not a chart library: one series, token amounts printed next to
 * every bar, and colour taken from the theme tokens (`--accent` fill on a
 * `--fill-quaternary` track) so light and dark appearances both pass contrast
 * without a separate palette. Every bar carries a native tooltip with the
 * exact token count, call count and share.
 */
import { compactNumber, formatNumber } from '../i18n/format';
import { InfoNote } from './InfoNote';

export interface ToolValueDatum {
  tool: string;
  calls: number;
  tokens_saved: number;
  share_pct: number;
}

export interface PerToolChartProps {
  rows: ToolValueDatum[];
  /** Accessible name of the plot. */
  ariaLabel: string;
  /** Caption under the bars explaining what they measure. */
  caption: string;
  /** What to show when no per-tool savings exist yet. */
  empty: string;
  unit: string;
  callsLabel: string;
}

export function PerToolChart({
  rows,
  ariaLabel,
  caption,
  empty,
  unit,
  callsLabel,
}: PerToolChartProps) {
  if (rows.length === 0) {
    return (
      <p
        className="px-4 py-4 text-[13px] leading-[18px]"
        style={{ color: 'var(--label-secondary)', margin: 0 }}
      >
        {empty}
      </p>
    );
  }

  const max = Math.max(1, ...rows.map((r) => r.tokens_saved));
  return (
    <div className="flex flex-col gap-2 px-3 pt-3 pb-2">
      <div className="flex flex-col gap-1.5" role="img" aria-label={ariaLabel}>
        {rows.map((row) => {
          const widthPct = Math.max(2, (row.tokens_saved / max) * 100);
          const tooltip = `${row.tool}: ${formatNumber(row.tokens_saved)} ${unit} · ${formatNumber(row.calls)} ${callsLabel} · ${formatNumber(row.share_pct)}%`;
          return (
            <div key={row.tool} className="flex items-center gap-2" title={tooltip}>
              <span
                className="shrink-0 text-[11px] leading-4 w-28 truncate"
                style={{
                  color: 'var(--label)',
                  fontFamily: 'SF Mono, Menlo, monospace',
                }}
              >
                {row.tool}
              </span>
              <div
                className="flex-1 h-2 rounded-sm overflow-hidden"
                style={{ background: 'var(--fill-quaternary)' }}
              >
                <div
                  className="h-full rounded-sm"
                  style={{ width: `${widthPct}%`, background: 'var(--accent)' }}
                />
              </div>
              <span
                className="shrink-0 w-16 text-right text-[11px] leading-4 tabular-nums"
                style={{ color: 'var(--label-secondary)' }}
              >
                {compactNumber(row.tokens_saved)}
              </span>
            </div>
          );
        })}
      </div>
      <InfoNote>{caption}</InfoNote>
    </div>
  );
}
