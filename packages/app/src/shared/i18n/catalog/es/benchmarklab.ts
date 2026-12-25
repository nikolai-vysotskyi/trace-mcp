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

  /* ── Clearer, visual result presentation ── */
  noSelectionTitle: 'Ningún run seleccionado',
  noSelectionSubtitle: 'Elige un run anterior abajo o ejecuta el benchmark.',
  howMeasured: 'Cómo se mide',
  methodExact:
    'Los recuentos de tokens son exactos: el texto que devuelve cada modo se cuenta con un tokenizador GPT estándar, no se estima por caracteres.',
  methodBaseline:
    'La línea base lee archivos sin procesar del disco sin índice. Los presets usan las herramientas incluidas de trace-mcp. No participan servidores de terceros.',
  methodSavings:
    'El ahorro de tokens solo compara preguntas que ambos modos respondieron; una pregunta fallada nunca cuenta como ahorro.',
  methodCost:
    'El coste se calcula a partir de los tokens devueltos por un modo al precio de entrada del modelo.',
  tokensUnit: 'tokens',
  notComparable: 'no comparable',
  statusAnswered: 'respondidas',
  statusMissed: 'fallada',
  fileReads: 'Lecturas de archivos',
  missedDefault: 'no se encontró la respuesta esperada',
  missedQuestions: 'Falladas: {{questions}}',
  questionPromptSymbol: 'Encuentra el símbolo de código «{{query}}»',
  questionPromptFile: 'Encuentra el archivo de «{{query}}» e inclúyelo en el contexto',
  questionPromptDecision: 'Recupera la decisión que coincide con «{{query}}»',
  questionsToggle: 'Ver las {{count}} preguntas probadas',
  headlineTool:
    '{{arm}} devolvió {{tokens}} tokens ({{ratio}}× menos que leer archivos en preguntas compartidas) — respondió {{success}}/{{fixtures}} preguntas.',
  headlineToolNoBaseline:
    '{{arm}} devolvió {{tokens}} tokens — respondió {{success}}/{{fixtures}} preguntas.',
  headlineBaselineOnly: 'Leer archivos devolvió {{tokens}} tokens en {{fixtures}} preguntas.',
  headlineNone: 'No se midió ningún modo en este run.',
  headlinePairedDetail:
    'En las {{count}} preguntas que ambos modos respondieron: {{armTokens}} frente a {{controlTokens}} tokens.',
  costRowLabel: 'Coste a ${{price}}/M tokens',
  openFailed: 'No se pudo abrir ese run',
  exportFailed: 'No se pudo exportar el run',
};
