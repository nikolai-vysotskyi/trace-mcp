/* The Quality screen: what agents ran for this project, what came back, and
   whether the index and session budgets behind it were healthy — clients and
   engines, recent context/task runs, tool routing and savings, evidence
   signals, and freshness. Every number is printed from the daemon payload;
   this catalogue only words it. Plain keys with named placeholders, never
   i18next plural forms, so every locale carries the same shapes. */

export const quality = {
  title: 'Quality',
  refresh: 'Refresh',
  intro:
    'What your agents ran, what came back, and whether the index behind it was fresh — for this project.',
  windowLabel: 'Time window',
  window1h: '1h',
  window24h: '24h',
  window7d: '7d',
  noValue: '—',
  never: 'Never',
  unknown: 'Unknown',

  // ── Alerts ────────────────────────────────────────────────────────────────
  sectionAlerts: 'Needs attention',
  sectionAlertsBody: 'Things worth a look in this window, with what to do about each one.',
  alertsEmptyTitle: 'No alerts',
  alertsEmptyBody: 'Nothing in this window needs attention.',
  severityCritical: 'Critical',
  severityWarning: 'Warning',
  severityInfo: 'Info',
  alertIndexMissingTitle: 'No usable index',
  alertIndexMissingBody:
    'This project has no usable index, so context calls have nothing to search. Reindex it from Overview.',
  alertIndexOldTitle: 'Index is old',
  alertIndexOldBody:
    'Last indexed about {{hours}} hours ago. Reindex from Overview so answers reflect the current code.',
  alertIndexGitStaleTitle: 'Working tree moved past the index',
  alertIndexGitStaleBody:
    'Commits landed after the index was built. Reindex from Overview to pick them up.',
  alertIndexTruncatedTitle: 'Index was truncated',
  alertIndexTruncatedBody:
    'Indexing stopped at {{limit}} entries with {{found}} found. Some files may be missing from search.',
  alertBudgetPressureTitle: 'Session budget pressure',
  alertBudgetPressureBody:
    'A session peaked at about {{tokens}} raw tokens. Budgets shrink as sessions grow, so starting a fresh session or consolidating calls helps.',
  alertBudgetHighTitle: 'Session budget high',
  alertBudgetHighBody:
    'A session peaked at about {{tokens}} raw tokens, past the first budget shrink. Starting a fresh session or consolidating calls leaves more room to work.',
  alertBudgetCriticalTitle: 'Session budget critical',
  alertBudgetCriticalBody:
    'A session peaked at about {{tokens}} raw tokens, where budgets shrink to the minimum. Start a fresh session or consolidate calls so context stays useful.',
  alertContextErrorsTitle: 'Context calls are failing',
  alertContextErrorsBody:
    '{{errors}} of {{runs}} context/task runs errored in this window. Check freshness and try a more specific task.',
  alertLowEvidenceTitle: 'Few runs returned sources',
  alertLowEvidenceBody:
    'Only {{pct}}% of {{runs}} context/task runs returned sources — fewer than half. Try a more specific task description, or check that the index is fresh.',
  alertNoContextRunsTitle: 'No consolidated context runs',
  alertNoContextRunsBody:
    '{{calls}} tool calls were recorded, but none were consolidated context/task runs — only individual lookups. A task-context style call returns sources in one go.',
  alertRedirectInactiveTitle: 'File-read redirect is off',
  alertRedirectInactiveBody:
    'The PreToolUse redirect hook is not active, so agents still read files directly. Savings below are a floor, not the full picture.',
  alertSavingsInsufficientTitle: 'Not enough measured calls for savings',
  alertSavingsInsufficientBody: '{{calls}} measured calls so far; savings appear after {{min}}.',
  alertNoActivityTitle: 'No activity in this window',
  alertNoActivityBody: 'No tool calls were recorded for this project in the selected window.',

  // ── Clients & engines ─────────────────────────────────────────────────────
  sectionClients: 'Active clients & engines',
  sectionClientsBody: 'Which agents are configured to use trace-mcp, and which are running now.',
  clientsUnavailableTitle: 'Client status unavailable',
  clientsUnavailableBody:
    'Client status is reported by the desktop app. Open MCP clients to manage agents.',
  activeSessions: 'Active sessions: {{sessions}}',
  activeNow: 'Active now',
  manageClients: 'Manage clients',
  clientConfigured: 'Configured',
  clientStale: 'Needs update',
  clientLegacy: 'Legacy entry',
  clientManual: 'Manual setup',
  clientMissing: 'Not connected',
  clientNotDetected: 'Not detected',
  hookActive: 'Redirect hook active',
  hookMissing: 'Redirect hook missing',
  pickupHotReload: 'Applies without a restart',
  pickupRestartApp: 'Restart the app to apply changes',
  pickupRestartSession: 'Restart the session to apply changes',
  pickupReloadWindow: 'Reload the window to apply changes',

  // ── Recent runs ───────────────────────────────────────────────────────────
  sectionRuns: 'Recent context & task runs',
  sectionRunsBody: 'The latest consolidated calls for this project, newest first.',
  runsEmptyTitle: 'No context or task runs yet',
  runsEmptyBody: 'Consolidated runs appear here once an agent asks for task context.',
  toolTaskContext: 'Task context',
  toolFeatureContext: 'Feature context',
  toolContextBundle: 'Context bundle',
  toolPackContext: 'Pack context',
  toolTurnPlan: 'Turn plan',
  badgeEvidence: 'Evidence',
  badgeNoSources: 'No sources',
  badgeError: 'Error',
  runSources: '{{sources}} sources',
  runTokens: '{{tokens}} tokens',
  runLatency: '{{ms}} ms',

  // ── Routing & savings ─────────────────────────────────────────────────────
  sectionRouting: 'Tool routing & savings',
  sectionRoutingBody:
    'How calls split between task context, context, and individual lookups — and what that saved.',
  familyContext: 'Context',
  familyRetrieval: 'Lookup & search',
  familyOther: 'Other',
  familyValue: '{{calls}} calls · {{pct}}%',
  routingEmptyTitle: 'No tool calls in this window',
  routingEmptyBody: 'Routing appears here once agents call trace-mcp tools.',
  shareBarLabel: 'Share of calls for {{name}}',
  routingMeta: '{{pct}}% · {{calls}} calls · {{ms}} ms',
  routingErrors: '{{errors}} errors',
  pctValue: '{{pct}}%',
  savingsTitle: 'Token savings',
  savingsUnavailableTitle: 'Savings unavailable',
  savingsUnavailableBody: 'Savings could not be measured for this window yet.',
  savingsBody:
    'The baseline is estimated from file reads; dollars use a reference rate, so treat the amount as an estimate.',
  savingsInstallWide: 'Savings are counted across this whole trace-mcp install, not only this project.',
  rowInputTokensSaved: 'Input tokens saved',
  rowValueSaved: 'Estimated value saved',
  rowMeasuredCalls: 'Measured calls',
  rowPriceModel: 'Price model',
  rowRedirect: 'File-read redirect',
  redirectOn: 'On',
  redirectOff: 'Off',
  priceRate: '{{model}} · ${{rate}} per million tokens',

  // ── Evidence & quality signals ────────────────────────────────────────────
  sectionEvidence: 'Evidence, relevance & quality signals',
  sectionEvidenceBody: 'Whether context calls returned sources your agent could trust.',
  rowContextSuccess: 'Context success rate',
  rowRunsWithSources: 'Runs with sources',
  runsWithSourcesValue: '{{pct}}% ({{withSources}} of {{total}})',
  rowZeroResult: 'Zero-result runs',
  rowAvgSources: 'Average sources per run',
  rowAvgTokens: 'Average returned tokens',
  rowContextRuns: 'Context & task runs',
  indexUnavailableTitle: 'Index details unavailable',
  indexUnavailableBody: 'No usable index is recorded for this project yet. Reindex from Overview.',
  rowFiles: 'Indexed files',
  rowSymbols: 'Symbols',
  rowEdges: 'Edges',
  rowEdgeConfidence: 'Average edge confidence',
  rowComplexHotspots: 'High-complexity symbols',
  truncatedNote: 'Index truncated: {{found}} entries found, limit {{limit}}.',

  // ── Freshness & budget ────────────────────────────────────────────────────
  sectionFreshness: 'Freshness & session budget',
  sectionFreshnessBody: 'How current the index is, and how close sessions came to their context budget.',
  rowLastIndexed: 'Last indexed',
  rowIndexStatus: 'Index status',
  indexFresh: 'Fresh',
  indexStale: 'Stale',
  rowGitHead: 'Git HEAD',
  gitMatches: 'Matches index',
  gitNewer: 'Newer than index',
  gitUnavailable: 'Unavailable',
  gitShaCaption: 'Index {{indexSha}} · HEAD {{currentSha}}',
  rowPeakBudget: 'Peak session size',
  budgetBelow: 'Below 50k tokens',
  budgetBody:
    'Budgets shrink as a session grows — at 50k raw tokens they drop to 75%, at 100k to 50%, and at 200k to the minimum. A fresh session or fewer, consolidated calls keeps room to work.',
} as const;
