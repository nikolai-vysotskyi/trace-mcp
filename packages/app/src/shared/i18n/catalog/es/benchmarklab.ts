export const benchmarklab = {
  title: 'Benchmarks',
  refresh: 'Actualizar',
  sectionSetup: 'Configuración',
  projectLabel: 'Proyecto',
  noProjects: 'Aún no hay proyectos — añade uno en el Panel.',
  wrongProject:
    'Esta batería pregunta por el propio código de trace-mcp (IndexingPipeline, gatherContext…). Elige el proyecto trace-mcp: en otros proyectos fallan todas las preguntas de código.',
  armsLabel: 'Modos',
  batteryNote: '{{count}} preguntas × {{arms}} modos',
  run: 'Ejecutar benchmark',
  running: 'Ejecutando…',
  runningNote: 'La batería se ejecuta contra el índice local — normalmente unos segundos.',
  runFailed: 'La ejecución falló',
  sectionResults: 'Resultados',
  sectionHistory: 'Ejecuciones anteriores',
  noRunsTitle: 'Sin ejecuciones todavía',
  noRunsSubtitle: 'Elige los modos y ejecuta el benchmark — cada ejecución se guarda.',
  tableFixture: 'Pregunta',
  tableArm: 'Modo',
  tableTokens: 'Tokens devueltos',
  tableCalls: 'Llamadas a herramientas',
  tableSuccess: 'Preguntas respondidas',
  tableSavings: 'Ahorro de tokens vs. baseline',
  tableCost: 'Coste (USD)',
  controlNote: 'baseline',
  armFileReading: 'Lectura de archivos — sin trace‑mcp (baseline)',
  armMinimal: 'preset minimal',
  armStandard: 'preset standard',
  armFileReadingDesc: 'Lecturas de archivos sin procesar desde el disco, sin índice: lo que cuestan las mismas preguntas sin trace-mcp.',
  armMinimalDesc: 'Preset distribuido: búsqueda, esquemas, lectura de un solo símbolo.',
  armStandardDesc: 'Preset distribuido: sobres de contexto empaquetados más el código del símbolo principal.',
  fixturesCount: '{{count}} casos',
  tableNote:
    'Llamadas a herramientas: llamadas de trace-mcp (lecturas de archivos en la baseline). Respondidas: se encontró la respuesta esperada.',
  savingsSaved: '{{pct}} ahorrado',
  savingsMore: '{{pct}} más',
  exportMarkdown: 'Exportar markdown',
  copyMarkdown: 'Copiar',
  copied: 'Copiado',
  provenance: 'Medido el {{date}} · build {{build}}',
  verdictPaired:
    '{{arm}}: {{success}}/{{fixtures}} respondidas · {{savings}} vs. baseline (preguntas compartidas: {{comparable}})',
  verdictNone:
    '{{arm}}: {{success}}/{{fixtures}} respondidas · sin preguntas compartidas con la baseline, los costes en tokens no son comparables.',
  verdictNoControl:
    '{{arm}}: {{success}}/{{fixtures}} respondidas · no se ejecutó la baseline (lectura de archivos, sin trace-mcp), así que los costes en tokens no son comparables.',
  allCodeMissed:
    'Ningún modo respondió ninguna de las {{count}} preguntas de código: esta batería pregunta por el propio código de trace-mcp. Ejecútala en el proyecto trace-mcp.',
  fixtureLegend:
    'Cada celda: tokens devueltos y luego ✓ si se encontró la respuesta esperada, ✗ si no. El motivo, cuando lo hay, aparece bajo la celda.',
  fixtureKinds:
    'Tipo: symbol = un símbolo de código por encontrar · file = un archivo por incluir · decision = una decisión registrada por recuperar.',
  kindSymbol: 'símbolo de código',
  kindFile: 'archivo',
  kindDecision: 'decisión registrada',
  sectionMethod: 'Método',
  methodBody:
    'Todo número es medido: tokens exactos (o200k_base) sobre la misma batería fijada. Baseline = lectura de archivos sin trace-mcp y sin índice; los presets miden las herramientas trace-mcp distribuidas. La v1 no mide servidores ajenos.',

  /* ── First-run clarity (UX audit) ── */
  scopeNote: 'Esta batería mide trace-mcp sobre su propio código: las preguntas se refieren a archivos y símbolos de trace-mcp, no a tu proyecto.',
  publishedResults: 'Ver los resultados publicados',
};
