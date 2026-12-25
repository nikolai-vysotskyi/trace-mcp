export const overview = {
  // ── Toolbar and status ──
  statusChecking: 'Wird geprüft…',
  statusDaemonUnreachable: 'Daemon nicht erreichbar',
  statusNotTracked: 'Nicht erfasst',
  statusIndexing: 'Wird indexiert',
  statusReady: 'Bereit',
  statusError: 'Fehler',
  statusNotIndexed: 'Nicht indexiert',
  actionIndexing: 'Wird indexiert…',
  actionReindex: 'Neu indexieren',
  actionReAdd: 'Projekt erneut hinzufügen',
  actionIndex: 'Projekt indexieren',
  moreActions: 'Weitere Aktionen',
  indexingProgress: 'Indexierungsfortschritt',

  // ── Overflow and row menus ──
  menuViewStats: 'Statistik anzeigen',
  menuAddService: 'Dienst hinzufügen…',
  menuOpenInEditor: 'Im Editor öffnen',
  menuOpenInGraph: 'Im Graph öffnen',
  menuSetGroup: 'Gruppe festlegen…',
  menuRemoveService: 'Dienst entfernen…',

  // ── Index ──
  sectionIndex: 'Index',
  staleNumbers: 'Dies sind die zuletzt indexierten Zahlen.',
  truncatedWarning:
    'Unvollständiger Index — {{found}} Dateien gefunden, nur {{limit}} indexiert. Erhöhen Sie security.max_files und indexieren Sie neu.',
  rowStatus: 'Status',
  rowFiles: 'Indexierte Dateien',
  rowSymbols: 'Symbole',
  rowEdges: 'Kanten',
  rowLastIndexed: 'Zuletzt indexiert',
  never: 'Nie',
  unknown: 'Unbekannt',
  emptyIndexTitle: 'Noch nicht indexiert',
  emptyIndexBody: 'Indexiere dieses Projekt, um seine Symbole, Kanten und Historie zu erkunden.',
  notRegisteredTitle: 'Nicht beim Daemon registriert',
  notRegisteredBody: '„{{name}}“ steht noch nicht auf der Projektliste des Daemons. Füge es hinzu, um es zu indexieren und zu erkunden.',

  errorIndexSummary: 'die Index-Übersicht',
  errorCoverage: 'die Abdeckung der Abhängigkeiten',
  errorQuality: 'der Qualitätsscan',
  errorSecurity: 'der Sicherheitsscan',
  errorServices: 'die Dienstliste',

  // ── Coverage ──
  sectionCoverage: 'Abdeckung',
  coverageMeter: 'Abdeckung der Abhängigkeiten',
  coverageCovered: '{{covered}} von {{total}} Abhängigkeiten abgedeckt',
  emptyCoverageTitle: 'Keine Abhängigkeiten erkannt',
  emptyCoverageBody:
    'Die Abdeckung erscheint, sobald dieses Projekt ein Abhängigkeitsmanifest im Index hat.',
  emptyCoverageFoundTitle: 'Keine Abhängigkeiten gefunden',
  emptyCoverageFoundBody:
    'Die Abdeckung erscheint, sobald das Abhängigkeitsmanifest des Projekts indexiert ist.',
  coverageRequest: 'Anfragen',
  coverageRequestTitle: 'Plugin-Anfrage für {{name}} eröffnen',
  priorityHigh: 'hoch',
  priorityMedium: 'mittel',
  priorityLow: 'niedrig',
  needsLikely: 'wahrscheinlich',
  needsMaybe: 'vielleicht',
  needsNo: 'nein',

  // ── Quality ──
  sectionQuality: 'Qualität',
  findings_one: '{{n}} Fund',
  findings_other: '{{n}} Funde',
  smellCategoryLabel: 'Fundkategorie',
  smellDebug: 'Debug',
  smellTodo: 'TODOs',
  smellHardcoded: 'Hartkodiert',
  smellStubs: 'Stubs',
  nounDebug: 'Debug-Artefakte',
  nounTodo: 'TODO-Kommentare',
  nounHardcoded: 'hartkodierte Werte',
  nounStubs: 'leere Funktionen',
  emptySmellTitle: 'Keine {{noun}}',
  emptySmellBody: 'In dieser Kategorie gibt es in {{n}} gescannten Dateien nichts aufzuräumen.',
  openInEditorTitle: '{{file}}:{{line}} im Editor öffnen',
  moreNotShown: '{{n}} weitere nicht angezeigt',

  // ── Security ──
  sectionSecurity: 'Sicherheit',
  securitySeverityLabel: 'Schweregrad',
  severityAll: 'Alle',
  severityCritical: 'kritisch',
  emptySecurityTitle: 'Keine Sicherheitsfunde',
  emptySecurityBody: 'Nichts markiert in {{n}} gescannten Dateien.',

  // ── Services ──
  sectionServices: 'Dienste',
  servicesAdd: 'Hinzufügen',
  emptyServicesTitle: 'Keine Dienste erkannt',
  emptyServicesBody:
    'Dienste werden beim Indexieren des Projekts gefunden, oder du verweist selbst auf ein Repository.',
  noGroup: 'Keine Gruppe',
  groupPlaceholder: 'Gruppenname',
  groupFor: 'Gruppe für {{name}}',
  actionsFor: 'Aktionen für {{name}}',
  endpoints_one: '{{n}} Endpunkt',
  endpoints_other: '{{n}} Endpunkte',
  removeTitle: '{{name}} entfernen?',
  removeBody: 'Der Dienst wird hier nicht mehr erfasst. Auf der Festplatte ändert sich nichts.',
  removeConfirm: 'Dienst entfernen',

  /* ── First-run clarity (UX audit) ── */
  summaryLine: '{{status}} · Dateien {{files}} · Symbole {{symbols}} · Befunde {{problems}}',
  summaryLineNoFindings: '{{status}} · Dateien {{files}} · Symbole {{symbols}}',
  summaryNotIndexed: 'Noch nicht indiziert — indiziere dieses Projekt, um Codegraphen zu durchsuchen, Qualität zu prüfen und Ersparnisse zu verfolgen.',
} as const;
