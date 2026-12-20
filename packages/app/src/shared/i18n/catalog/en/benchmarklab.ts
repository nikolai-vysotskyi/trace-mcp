/* The Benchmark Lab screen: pick arms, run the pinned battery, read the
   measured table (TRA-1951).

   Arm names and descriptions arrive from the daemon untranslated — they name
   the shipped preset, not a sentence — so this catalogue carries only chrome.
   The daemon's error strings likewise pass through untouched: they are
   technical diagnostics, not UI copy. */

export const benchmarklab = {
  title: 'Benchmark Lab',
  refresh: 'Refresh',
  sectionSetup: 'Setup',
  projectLabel: 'Project',
  noProjects: 'No projects yet — add one in Workspace first.',
  wrongProject:
    'This battery asks about the trace-mcp codebase itself (IndexingPipeline, gatherContext…). Pick the trace-mcp project — other projects miss every code question.',
  armsLabel: 'Arms',
  batteryNote: '{{count}} fixtures × {{arms}} arms',
  run: 'Run benchmark',
  running: 'Running…',
  runningNote: 'The battery runs against the local index — usually a few seconds.',
  runFailed: 'Run failed',
  sectionResults: 'Results',
  sectionHistory: 'Past runs',
  noRunsTitle: 'No runs yet',
  noRunsSubtitle: 'Pick the arms and run the benchmark — every run is saved.',
  tableFixture: 'Fixture',
  tableArm: 'Arm',
  tableTokens: 'Tokens',
  tableCalls: 'Calls',
  tableSuccess: 'Success',
  tableSavings: 'vs file-reading',
  tableCost: 'Cost (USD)',
  controlNote: 'control',
  exportMarkdown: 'Export markdown',
  copyMarkdown: 'Copy',
  copied: 'Copied',
  provenance: 'Measured {{date}} · build {{build}} · battery {{sha}} · {{project}}',
  verdictPaired:
    '{{arm}} answered {{success}} of {{fixtures}} questions (file reading: {{control}}). On the {{comparable}} both answered, {{arm}} spent {{pct}} of file reading tokens.',
  verdictNone:
    '{{arm}} answered {{success}} of {{fixtures}} questions (file reading: {{control}}). No question was answered by both, so token costs are not comparable.',
  verdictNoControl:
    '{{arm}} answered {{success}} of {{fixtures}} questions. No file-reading control was run, so token costs are not comparable.',
  allCodeMissed:
    'Every code question ({{count}}) was missed by every arm — this battery asks about the trace-mcp codebase itself. Run it against the trace-mcp project.',
  fixtureLegend:
    'Tokens returned · ✓ found the expected answer · ✗ missed it — the reason is under the number.',
  sectionMethod: 'Method',
  methodBody:
    'Every figure is measured: exact tokens (o200k_base) over the same pinned battery. File reading is the index-free control; v1 measures no third-party servers.',
};
