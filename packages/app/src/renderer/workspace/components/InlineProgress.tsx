import { useTranslation } from 'react-i18next';
import type { ProgressSnapshot } from '../../hooks/useDaemon';
import { pipelinePhaseLabel } from '../types';

export interface InlineProgressProps {
  progress: ProgressSnapshot | undefined;
  /** Optional finer-grained label (e.g. raw daemon status "embedding"). */
  hint?: string;
}

/**
 * Single-line micro progress bar: `phase NN%` text + a thin accent bar.
 *
 * Shared by `WorkspaceTableView` and `WorkspaceCompactView` to keep the
 * indexing UI consistent across views. Returns `null` when no progress.
 */
export function InlineProgress({ progress, hint }: InlineProgressProps) {
  /* Subscribes to language changes; the phase words resolve through the
     module-level `t` in pipelinePhaseLabel. */
  useTranslation('workspace');
  // Guard the fields, not just the object: a drifted daemon payload must
  // render nothing rather than "undefined · ready NaN%" with a full bar.
  if (!progress || typeof progress.phase !== 'string' || !Number.isFinite(progress.percent))
    return null;
  const percent = Math.max(0, Math.min(100, progress.percent));
  const phase = pipelinePhaseLabel(progress.phase);
  const label =
    hint && hint !== progress.phase ? `${phase} · ${pipelinePhaseLabel(hint)}` : phase;
  return (
    <div className="mt-0.5">
      <div
        className="flex items-baseline gap-1 text-[10px]"
        style={{ color: 'var(--label-secondary)' }}
      >
        <span className="truncate">{label}</span>
        <span className="tabular-nums">{percent}%</span>
      </div>
      <div
        className="mt-0.5 h-[3px] w-full overflow-hidden rounded-full"
        style={{ background: 'var(--fill-quaternary)' }}
      >
        <div
          style={{
            width: `${percent}%`,
            height: '100%',
            background: 'var(--accent)',
            transition: 'width 200ms linear',
          }}
        />
      </div>
    </div>
  );
}
