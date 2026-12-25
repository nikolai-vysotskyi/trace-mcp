export const shell = {
  // ── Sections ────────────────────────────────────────────────────────────
  navWorkspace: 'Dashboard',
  navSavings: 'Nutzungseinsparungen',
  navClients: 'MCP-Clients',
  navBenchmarkLab: 'Benchmarks',
  navOverview: 'Übersicht',
  navAsk: 'Fragen',
  navGraph: 'Graph',
  navActivity: 'Aktivität',
  navMemory: 'Wissen',
  navNotebook: 'Notebook',
  navInsights: 'Insights',
  navQuality: 'Qualität',

  // ── Sidebar chrome ──────────────────────────────────────────────────────
  sidebar: 'Seitenleiste',
  sections: 'Bereiche',
  showSidebar: 'Seitenleiste einblenden',
  hideSidebar: 'Seitenleiste ausblenden',
  showSidebarTitle: 'Seitenleiste einblenden (⌘⌥S)',
  hideSidebarTitle: 'Seitenleiste ausblenden (⌘⌥S)',
  resizeSidebar: 'Breite der Seitenleiste ändern',
  appMenu: 'App-Menü',
  theme: 'Erscheinungsbild',
  language: 'Sprache',
  themeAuto: 'Automatisch',
  themeLight: 'Hell',
  themeDark: 'Dunkel',
  app: 'App',

  // ── Recent projects ─────────────────────────────────────────────────────
  recent: 'Zuletzt benutzt',
  noProjectsOpened: 'Noch keine Projekte geöffnet.',
  openAProject: 'Projekt öffnen…',
  openProject: 'Projekt öffnen',
  copyPath: 'Pfad kopieren',
  removeFromRecent: 'Aus „Zuletzt benutzt“ entfernen',
  removeFromRecentTitle: 'Aus „Zuletzt benutzt“ entfernen (⌫)',

  // ── File explorer ───────────────────────────────────────────────────────
  files: 'Dateien',
  projectFiles: 'Projektdateien',
  sortFilesBy: 'Dateien sortieren nach',
  sortMostSymbols: 'Meiste Symbole',
  sortMostConnected: 'Stärkste Vernetzung',
  sortDeadCode: 'Toter Code',
  sortRecentlyChanged: 'Zuletzt geändert',
  loadingFiles: 'Dateien werden geladen',
  noFilesMatchScope: 'Keine indexierten Dateien in diesem Bereich.',
  fileTitle: '{{path}} — Symbole: {{symbols}}, Kanten: {{edges}}',
  revealInGraph: 'Im Graph anzeigen',
  openInEditor: 'Im Editor öffnen',

  // ── Quick open ──────────────────────────────────────────────────────────
  quickOpen: 'Schnell öffnen',
  quickOpenPlaceholder: 'Zu Bereich, Projekt oder Datei springen',
  quickOpenResults: 'Ergebnisse',
  quickOpenNoMatches: 'Keine Treffer',
  quickOpenGroupGoTo: 'Gehe zu',
  quickOpenGroupRecent: 'Zuletzt benutzte Projekte',
  quickOpenGroupFiles: 'Dateien',

  // ── Window tab strip (Windows / Linux) ──────────────────────────────────
  menuWindow: 'Menü',
  closeTab: '{{title}} schließen',

  // ── Error boundary ──────────────────────────────────────────────────────
  tabLabel: 'Tab „{{tab}}“',
  crashed: '{{label}} ist abgestürzt',
  somethingWentWrong: 'Etwas ist schiefgelaufen',
  tryAgain: 'Erneut versuchen',

  /* ── First-run clarity (UX audit) ── */
  navWorkspaceDesc: 'Deine Projekte auf einen Blick — Zustand, Indexstatus und was Aufmerksamkeit braucht.',
  navSavingsDesc: 'Tokens und Aufrufe, die trace-mcp für deine Agenten gespart hat, gezählt aus echten MCP-Tool-Aufrufen.',
  navClientsDesc: 'Verbinde trace-mcp mit deinen Coding-Assistenten und prüfe deren Hook-Status.',
  navBenchmarkLabDesc: 'Führe den festgelegten Recall-Benchmark gegen den trace-mcp-Code aus.',
  navOverviewDesc: 'Indexstatus, Guard, Abhängigkeitsabdeckung, Qualität und Dienste dieses Projekts.',
  navAskDesc: 'Stelle Fragen zu diesem Code mit deinem eigenen KI-Anbieter.',
  navGraphDesc: 'Vollständiger Abhängigkeitsgraph auf der GPU — schwenken, zoomen, Aufrufer und Aufgerufene verfolgen.',
  navActivityDesc: 'Live-Feed von Tool-Aufrufen und KI-Aktivität in diesem Projekt.',
  navMemoryDesc: 'Entscheidungen, Abwägungen und Sitzungswissen für dieses Projekt.',
  navNotebookDesc: 'Führe trace-mcp-Tools spontan aus und lies ihre Ausgabe.',
  navInsightsDesc: 'Architektur- und Verbesserungssignale — Drift, Hotspots und Zentralität.',
  navQualityDesc: 'Kontextqualität: Läufe, Routing, Belege und Aktualität für dieses Projekt.',
} as const;
