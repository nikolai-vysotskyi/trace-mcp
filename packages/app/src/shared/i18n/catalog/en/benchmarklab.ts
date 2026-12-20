/* The Benchmark Lab screen: pick modes, run the pinned battery, read the
   measured table (TRA-1951).

   The picker descriptions arrive from the daemon untranslated. Mode names in
   the results tables are mapped from the known arm ids to the labels below,
   so a bare id (file-reading, minimal, standard) never reaches the reader.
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
  armsLabel: 'Modes',
  batteryNote: '{{count}} questions × {{arms}} modes',
  run: 'Run benchmark',
  running: 'Running…',
  runningNote: 'The battery runs against the local index — usually a few seconds.',
  runFailed: 'Run failed',
  sectionResults: 'Results',
  sectionHistory: 'Past runs',
  noRunsTitle: 'No runs yet',
  noRunsSubtitle: 'Pick the modes and run the benchmark — every run is saved.',
  tableFixture: 'Question',
  tableArm: 'Mode',
  tableTokens: 'Tokens returned',
  tableCalls: 'Tool calls',
  tableSuccess: 'Questions answered',
  tableSavings: 'Token savings vs baseline',
  tableCost: 'Cost (USD)',
  controlNote: 'baseline',
  armFileReading: 'File reading — no trace-mcp (baseline)',
  armMinimal: 'minimal preset',
  armStandard: 'standard preset',
  tableNote:
    'Tool calls: trace-mcp calls (file reads for the baseline). Answered: expected answer found.',
  savingsSaved: '{{pct}} saved',
  savingsMore: '{{pct}} more',
  exportMarkdown: 'Export markdown',
  copyMarkdown: 'Copy',
  copied: 'Copied',
  provenance: 'Measured {{date}} · build {{build}}',
  verdictPaired:
    '{{arm}} — {{success}}/{{fixtures}} answered · {{savings}} vs baseline (shared questions: {{comparable}})',
  verdictNone:
    '{{arm}} — {{success}}/{{fixtures}} answered · no shared questions with the baseline, so token costs are not comparable.',
  verdictNoControl:
    '{{arm}} — {{success}}/{{fixtures}} answered · no baseline (file reading, no trace-mcp) was run, so token costs are not comparable.',
  allCodeMissed:
    'No mode answered any of the {{count}} code questions — this battery is about the trace-mcp codebase itself. Run it against the trace-mcp project.',
  fixtureLegend:
    'Each cell: tokens returned, then ✓ if the expected answer was found, ✗ if not. A reason, when there is one, is shown under the cell.',
  fixtureKinds:
    'Kind: symbol = a code symbol to find · file = a file to include · decision = a recorded decision to retrieve.',
  kindSymbol: 'code symbol',
  kindFile: 'file',
  kindDecision: 'recorded decision',
  sectionMethod: 'Method',
  methodBody:
    'Every figure is measured: exact tokens (o200k_base) on the same pinned battery. Baseline = file reading with no trace-mcp and no index; the presets measure the shipped trace-mcp tools. v1 measures no third-party servers.',
};
