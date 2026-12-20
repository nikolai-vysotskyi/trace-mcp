export const benchmarklab = {
  title: 'Benchmark Lab',
  refresh: 'Aktualisieren',
  sectionSetup: 'Einrichtung',
  projectLabel: 'Projekt',
  noProjects: 'Noch keine Projekte — zuerst in Workspace hinzufügen.',
  wrongProject:
    'Diese Batterie fragt nach dem trace-mcp-Code selbst (IndexingPipeline, gatherContext…). Wählen Sie das trace-mcp-Projekt — andere Projekte verpassen jede Codefrage.',
  armsLabel: 'Arme',
  batteryNote: '{{count}} Fixtures × {{arms}} Arme',
  run: 'Benchmark starten',
  running: 'Läuft …',
  runningNote: 'Die Batterie läuft gegen den lokalen Index — meist wenige Sekunden.',
  runFailed: 'Lauf fehlgeschlagen',
  sectionResults: 'Ergebnisse',
  sectionHistory: 'Frühere Läufe',
  noRunsTitle: 'Noch keine Läufe',
  noRunsSubtitle: 'Arme wählen und Benchmark starten — jeder Lauf wird gespeichert.',
  tableFixture: 'Fixture',
  tableArm: 'Arm',
  tableTokens: 'Tokens',
  tableCalls: 'Aufrufe',
  tableSuccess: 'Erfolg',
  tableSavings: 'ggü. Dateilesen',
  tableCost: 'Kosten (USD)',
  controlNote: 'Kontrolle',
  exportMarkdown: 'Markdown exportieren',
  copyMarkdown: 'Kopieren',
  copied: 'Kopiert',
  provenance: 'Gemessen {{date}} · Build {{build}} · Batterie {{sha}} · {{project}}',
  verdictPaired:
    '{{arm}} beantwortete {{success}} von {{fixtures}} Fragen (Dateilesen: {{control}}). Bei den {{comparable}} gemeinsam beantworteten Fragen verbrauchte {{arm}} {{pct}} der Dateilesen-Tokens.',
  verdictNone:
    '{{arm}} beantwortete {{success}} von {{fixtures}} Fragen (Dateilesen: {{control}}). Keine Frage wurde von beiden beantwortet, daher sind die Tokenkosten nicht vergleichbar.',
  verdictNoControl:
    '{{arm}} beantwortete {{success}} von {{fixtures}} Fragen. Es wurde keine Datei-Lesen-Kontrolle ausgeführt, daher sind die Tokenkosten nicht vergleichbar.',
  allCodeMissed:
    'Jede Codefrage ({{count}}) wurde von jeder Konfiguration verpasst — diese Batterie fragt nach dem trace-mcp-Code selbst. Führen Sie sie im trace-mcp-Projekt aus.',
  fixtureLegend:
    'Zurückgegebene Tokens · ✓ erwartete Antwort gefunden · ✗ verpasst — der Grund steht unter der Zahl.',
  sectionMethod: 'Methode',
  methodBody:
    'Jede Zahl ist gemessen: exakte Tokens (o200k_base) über dieselbe fixierte Batterie. Datei-Lesen ist die Kontrolle ohne Index; v1 misst keine fremden Server.',
};
