/* The Benchmarks screen: pick modes, run the pinned battery, read the
   measured table (TRA-1951).

   Mode names and picker descriptions are mapped from the known arm ids to
   the labels below (unknown future arms fall back to the daemon strings),
   so a bare id (file-reading, minimal, standard) and untranslated daemon
   copy never reach the reader. The daemon's error strings likewise pass
   through untouched behind the localized "Run failed" framing: they are
   technical diagnostics, not UI copy. */

export const benchmarklab = {
  title: 'Benchmarks',
  refresh: 'Refresh',
  sectionSetup: 'Setup',
  projectLabel: 'Project',
  noProjects: 'No projects yet — add one in Dashboard first.',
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
  armFileReading: 'File reading — no trace‑mcp (baseline)',
  armMinimal: 'minimal preset',
  armStandard: 'standard preset',
  armFileReadingDesc: 'Raw file reads from disk, no index — what the same questions cost without trace-mcp.',
  armMinimalDesc: 'Shipped preset: search, outlines, single-symbol reads.',
  armStandardDesc: 'Shipped preset: packed context envelopes plus symbol source on the top hit.',
  fixturesCount: '{{count}} fixtures',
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

  /* ── First-run clarity (UX audit) ── */
  scopeNote: 'This battery measures trace-mcp on its own codebase — its questions ask about trace-mcp’s own files and symbols, not your project.',
  publishedResults: 'View published results',

  /* ── Clearer, visual result presentation ── */
  noSelectionTitle: 'No run selected',
  noSelectionSubtitle: 'Pick a past run below or run the benchmark.',
  howMeasured: 'How this is measured',
  methodExact:
    'Token counts are exact — the text each mode returned is counted with a standard GPT tokenizer, not estimated from characters.',
  methodBaseline:
    'The baseline reads raw files from disk with no index. The presets use the shipped trace-mcp tools. No third-party servers are involved.',
  methodSavings:
    'Token savings compare only questions both modes answered — a missed question never counts as a saving.',
  methodCost: "Cost is computed from the tokens a mode returned at the model's input price.",
  tokensUnit: 'tokens',
  notComparable: 'not comparable',
  statusAnswered: 'answered',
  statusMissed: 'missed',
  fileReads: 'File reads',
  missedDefault: 'expected answer not found',
  missedQuestions: 'Missed: {{questions}}',
  questionPromptSymbol: 'Find the code symbol “{{query}}”',
  questionPromptFile: 'Find the file for “{{query}}” and include it in the context',
  questionPromptDecision: 'Recall the decision matching “{{query}}”',
  questionsToggle: 'See the {{count}} questions that were tested',
  headlineTool:
    '{{arm}} returned {{tokens}} tokens ({{ratio}}× fewer than reading files on shared questions) — answered {{success}}/{{fixtures}} questions.',
  headlineToolNoBaseline:
    '{{arm}} returned {{tokens}} tokens — answered {{success}}/{{fixtures}} questions.',
  headlineBaselineOnly: 'Reading files returned {{tokens}} tokens across {{fixtures}} questions.',
  headlineNone: 'No modes were measured in this run.',
  headlinePairedDetail:
    'On the {{count}} questions both modes answered: {{armTokens}} vs {{controlTokens}} tokens.',
  costRowLabel: 'Cost at ${{price}}/M tokens',
  openFailed: 'Couldn’t open that run',
  exportFailed: 'Couldn’t export the run',
};
