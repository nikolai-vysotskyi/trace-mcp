export const benchmarklab = {
  title: 'Benchmarks',
  refresh: 'Aktualisieren',
  sectionSetup: 'Einrichtung',
  projectLabel: 'Projekt',
  noProjects: 'Noch keine Projekte — zuerst im Dashboard hinzufügen.',
  wrongProject:
    'Diese Batterie fragt nach dem trace-mcp-Code selbst (IndexingPipeline, gatherContext…). Wählen Sie das trace-mcp-Projekt — andere Projekte verpassen jede Codefrage.',
  armsLabel: 'Modi',
  batteryNote: '{{count}} Fragen × {{arms}} Modi',
  run: 'Benchmark starten',
  running: 'Läuft …',
  runningNote: 'Die Batterie läuft gegen den lokalen Index — meist wenige Sekunden.',
  runFailed: 'Lauf fehlgeschlagen',
  sectionResults: 'Ergebnisse',
  sectionHistory: 'Frühere Läufe',
  noRunsTitle: 'Noch keine Läufe',
  noRunsSubtitle: 'Modi wählen und Benchmark starten — jeder Lauf wird gespeichert.',
  tableFixture: 'Frage',
  tableArm: 'Modus',
  tableTokens: 'Zurückgegebene Tokens',
  tableCalls: 'Tool-Aufrufe',
  tableSuccess: 'Beantwortete Fragen',
  tableSavings: 'Token-Ersparnis ggü. Baseline',
  tableCost: 'Kosten (USD)',
  controlNote: 'Baseline',
  armFileReading: 'Dateilesen — kein trace‑mcp (Baseline)',
  armMinimal: 'minimal-Preset',
  armStandard: 'standard-Preset',
  armFileReadingDesc: 'Rohe Dateizugriffe von der Platte, kein Index — was dieselben Fragen ohne trace-mcp kosten.',
  armMinimalDesc: 'Ausgeliefertes Preset: Suche, Outlines, einzelne Symbol-Lektüre.',
  armStandardDesc: 'Ausgeliefertes Preset: gepackte Kontext-Hüllen plus Symbolquelle zum ersten Treffer.',
  fixturesCount: '{{count}} Fixtures',
  tableNote:
    'Tool-Aufrufe: trace-mcp-Aufrufe (Dateilesen bei der Baseline). Beantwortete Fragen: erwartete Antwort gefunden.',
  savingsSaved: '{{pct}} gespart',
  savingsMore: '{{pct}} mehr',
  exportMarkdown: 'Markdown exportieren',
  copyMarkdown: 'Kopieren',
  copied: 'Kopiert',
  provenance: 'Gemessen {{date}} · Build {{build}}',
  verdictPaired:
    '{{arm}} — {{success}}/{{fixtures}} beantwortet · {{savings}} ggü. Baseline (gemeinsame Fragen: {{comparable}})',
  verdictNone:
    '{{arm}} — {{success}}/{{fixtures}} beantwortet · keine gemeinsamen Fragen mit der Baseline, daher sind die Tokenkosten nicht vergleichbar.',
  verdictNoControl:
    '{{arm}} — {{success}}/{{fixtures}} beantwortet · keine Baseline (Dateilesen, kein trace-mcp) ausgeführt, daher sind die Tokenkosten nicht vergleichbar.',
  allCodeMissed:
    'Kein Modus beantwortete eine der {{count}} Codefragen — diese Batterie fragt nach dem trace-mcp-Code selbst. Führen Sie sie im trace-mcp-Projekt aus.',
  fixtureLegend:
    'Jede Zelle: zurückgegebene Tokens, dann ✓ wenn die erwartete Antwort gefunden wurde, ✗ wenn nicht. Ein Grund steht, wenn vorhanden, unter der Zelle.',
  fixtureKinds:
    'Art: symbol = ein zu findendes Codesymbol · file = eine einzubeziehende Datei · decision = eine abzurufende aufgezeichnete Entscheidung.',
  kindSymbol: 'Codesymbol',
  kindFile: 'Datei',
  kindDecision: 'aufgezeichnete Entscheidung',
  sectionMethod: 'Methode',
  methodBody:
    'Jede Zahl ist gemessen: exakte Tokens (o200k_base) über dieselbe fixierte Batterie. Baseline = Dateilesen ohne trace-mcp und ohne Index; die Presets messen die ausgelieferten trace-mcp-Tools. v1 misst keine fremden Server.',

  /* ── First-run clarity (UX audit) ── */
  scopeNote: 'Diese Testreihe misst trace-mcp am eigenen Code — die Fragen beziehen sich auf Dateien und Symbole von trace-mcp, nicht auf dein Projekt.',
  publishedResults: 'Veröffentlichte Ergebnisse ansehen',

  /* ── Clearer, visual result presentation ── */
  noSelectionTitle: 'Kein Lauf ausgewählt',
  noSelectionSubtitle: 'Wählen Sie unten einen früheren Lauf oder starten Sie den Benchmark.',
  howMeasured: 'So wird gemessen',
  methodExact:
    'Token-Zahlen sind exakt — der von jedem Modus zurückgegebene Text wird mit einem Standard-GPT-Tokenizer gezählt, nicht aus Zeichen geschätzt.',
  methodBaseline:
    'Die Baseline liest rohe Dateien direkt von der Platte ohne Index. Die Presets nutzen die ausgelieferten trace-mcp-Tools. Fremde Server sind nicht beteiligt.',
  methodSavings:
    'Die Token-Ersparnis vergleicht nur Fragen, die beide Modi beantwortet haben — eine verpasste Frage zählt nie als Ersparnis.',
  methodCost:
    'Die Kosten werden aus den zurückgegebenen Tokens eines Modus zum Eingabepreis des Modells berechnet.',
  tokensUnit: 'Tokens',
  notComparable: 'nicht vergleichbar',
  statusAnswered: 'beantwortet',
  statusMissed: 'verpasst',
  fileReads: 'Datei-Lesevorgänge',
  missedDefault: 'erwartete Antwort nicht gefunden',
  missedQuestions: 'Verpasst: {{questions}}',
  questionPromptSymbol: 'Codesymbol „{{query}}“ finden',
  questionPromptFile: 'Datei für „{{query}}“ finden und in den Kontext aufnehmen',
  questionPromptDecision: 'Passende Entscheidung zu „{{query}}“ abrufen',
  questionsToggle: 'Die {{count}} getesteten Fragen ansehen',
  headlineTool:
    '{{arm}} lieferte {{tokens}} Tokens ({{ratio}}× weniger als Dateilesen bei gemeinsamen Fragen) — {{success}}/{{fixtures}} Fragen beantwortet.',
  headlineToolNoBaseline:
    '{{arm}} lieferte {{tokens}} Tokens — {{success}}/{{fixtures}} Fragen beantwortet.',
  headlineBaselineOnly: 'Dateilesen lieferte {{tokens}} Tokens für {{fixtures}} Fragen.',
  headlineNone: 'In diesem Lauf wurden keine Modi gemessen.',
  headlinePairedDetail:
    'Bei den {{count}} Fragen, die beide Modi beantwortet haben: {{armTokens}} gegenüber {{controlTokens}} Tokens.',
  costRowLabel: 'Kosten bei ${{price}}/M Tokens',
  openFailed: 'Dieser Lauf konnte nicht geöffnet werden',
  exportFailed: 'Der Lauf konnte nicht exportiert werden',
};
