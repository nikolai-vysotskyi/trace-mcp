/* The Usage savings screen: how much input-token spend trace-mcp gave back to
   this install — as a percent first, then tokens and dollars at the Opus
   reference rate — over a selectable period (7/30/90 days or all time), with
   the sentences that keep it honest (TRA-1091).

   Model ids and the currency amount are data, not text: they arrive formatted
   from the daemon and pass through the interpolation untouched. */

export const savings = {
  title: 'Usage savings',
  refresh: 'Refresh',
  heroLabel: 'Fewer input tokens',
  heroValue: '−{{pct}}%',
  heroUsd:
    'At least {{tokens}} tokens given back — about {{usd}}, priced at the Opus reference rate ({{model}}, {{rate}} per million input tokens).',
  heroUsdDetected:
    'At least {{tokens}} tokens given back — about {{usd}}, priced at {{model}} ({{rate}} per million input tokens) from your configured model.',
  heroUsdLegacy:
    'At least {{tokens}} tokens given back — about {{usd}}, priced at {{model}} ({{rate}} per million input tokens).',
  periodLabel: 'Period',
  period7d: '7D',
  period30d: '30D',
  period90d: '90D',
  periodAll: 'All time',
  periodRange7d: 'Last 7 days',
  periodRange30d: 'Last 30 days',
  periodRange90d: 'Last 90 days',
  periodRangeAll: 'All time',
  sectionTrend: 'Tokens saved per day',
  chartWeekly: 'Grouped by week',
  chartEmpty: 'Daily stats are recorded from now on — this chart fills in as you use trace-mcp.',
  dailySince: 'Daily tracking since {{date}}',
  periodNotEnough: 'Not enough measured calls in this period yet ({{calls}} of {{min}}).',
  periodPartial:
    'Daily tracking started {{date}} — {{calls}} measured calls recorded since then. Earlier use is inside your all-time total ({{allCalls}} measured calls), not broken down by day.',
  periodPartialFigure:
    'Partial window: daily tracking began {{date}} — days before that are not included.',
  sectionBreakdown: 'How it was counted',
  rowBaseline: 'File-reading baseline (estimated)',
  rowReturned: 'Tokens returned (measured)',
  rowReduction: 'Reduction',
  rowCalls: 'Measured tool calls',
  rowPricedAt: 'Priced at',
  rowPeriod: 'Period',
  rowExcluded: 'Calls excluded as unmeasured',
  rowSince: 'Counting since',
  unknown: 'Unknown',
  sectionMethod: 'Method',
  methodBody:
    'The returned half is an estimate (chars/4) of the tokens that went over the wire. The baseline half — what the same questions would have cost as file reads — is still an estimate, so this figure is a floor, not a headline. Dollars use the Opus reference input rate so installs compare alike; your actual bill depends on your model.',
  methodLink: 'Read the method',
  rowRedirect: 'PreToolUse redirect',
  redirectOn: 'On',
  redirectOff: 'Off — this figure is a floor',
  redirectOffBody:
    'The redirect hook is not installed, so agents still read files directly and only voluntary trace-mcp calls are counted. Enable the redirect in MCP clients to close the loop.',
  notEnoughTitle: 'Not enough measured calls yet',
  notEnoughSubtitle: 'Use trace-mcp from your agent for a while, then check back.',

  /* ── Value metrics + clearer settings (added) ── */
  sectionValue: 'Value delivered',
  valueCaption: 'All-time value this install has recorded. Measured tokens are the measured subset; estimated tokens are the all-time total, not additional.',
  metricMeasuredLabel: 'Measured tokens saved',
  metricMeasuredHelp: 'Counted from the actual response bytes of calls whose responses were measured.',
  metricEstimatedLabel: 'Estimated tokens saved',
  metricEstimatedHelp: 'All-time total across every recorded call — includes the measured calls above, not an additional amount.',
  metricCallsLabel: 'Measured calls',
  metricCallsHelp: 'Measured tool calls counted in the savings figure — includes failed calls and tools with no file-reading baseline.',
  metricPacksLabel: 'Task packs used',
  metricPacksHelp: 'Context packs built with get_task_context for a delegated task.',
  metricVerifyLabel: 'verify_patch passed',
  metricVerifyHelp: 'Delegated patches verified by verify_patch in an isolated copy.',
  metricUnitTokens: 'tokens',
  metricUnitCalls: 'calls',
  metricUnitPacks: 'packs',
  metricUnitPassed: 'passed',
  metricNone: 'None yet',
  metricPacksEmpty: 'No task packs yet — call get_task_context with mode "pack" to build one.',
  metricVerifyEmpty: 'No patch verifications yet — verify_patch records results here.',
  metricVerifySummary: '{{passed}} passed · {{failed}} failed · {{attempts}} attempts',
  sectionPerTool: 'Savings by tool',
  perToolCaption: 'Tracked tokens saved per tool; shares are of recorded savings across all tools.',
  perToolEmpty: 'Per-tool savings appear here after trace-mcp has measured tool calls.',
  chartToolAria: 'Tokens saved by tool',
  chartTrendLegend: 'Each bar is tokens saved on that day (or week).',

  /* ── First-run clarity (UX audit) ── */
  notEnoughCount: '{{calls}} of {{min}} measured calls recorded so far.',
  notEnoughHow: 'Savings come from the MCP tool calls your agent makes to trace-mcp, not from clicks in this app. The figure is a floor: the file-reading baseline is estimated and only measured calls count.',
};
