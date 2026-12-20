export const benchmarklab = {
  title: 'Benchmark Lab',
  refresh: 'Actualizar',
  sectionSetup: 'Configuración',
  projectLabel: 'Proyecto',
  noProjects: 'Aún no hay proyectos — añade uno en Workspace.',
  wrongProject:
    'Esta batería pregunta por el propio código de trace-mcp (IndexingPipeline, gatherContext…). Elige el proyecto trace-mcp: en otros proyectos fallan todas las preguntas de código.',
  armsLabel: 'Ramas',
  batteryNote: '{{count}} casos × {{arms}} ramas',
  run: 'Ejecutar benchmark',
  running: 'Ejecutando…',
  runningNote: 'La batería se ejecuta contra el índice local — normalmente unos segundos.',
  runFailed: 'La ejecución falló',
  sectionResults: 'Resultados',
  sectionHistory: 'Ejecuciones anteriores',
  noRunsTitle: 'Sin ejecuciones todavía',
  noRunsSubtitle: 'Elige las ramas y ejecuta el benchmark — cada ejecución se guarda.',
  tableFixture: 'Caso',
  tableArm: 'Rama',
  tableTokens: 'Tokens',
  tableCalls: 'Llamadas',
  tableSuccess: 'Éxito',
  tableSavings: 'vs. lectura',
  tableCost: 'Coste (USD)',
  controlNote: 'control',
  exportMarkdown: 'Exportar markdown',
  copyMarkdown: 'Copiar',
  copied: 'Copiado',
  provenance: 'Medido el {{date}} · build {{build}} · batería {{sha}} · {{project}}',
  verdictPaired:
    '{{arm}} respondió {{success}} de {{fixtures}} preguntas (lectura de archivos: {{control}}). En las {{comparable}} que ambas respondieron, {{arm}} gastó el {{pct}} de los tokens de lectura de archivos.',
  verdictNone:
    '{{arm}} respondió {{success}} de {{fixtures}} preguntas (lectura de archivos: {{control}}). Ninguna pregunta fue respondida por ambas, así que los costes en tokens no son comparables.',
  verdictNoControl:
    '{{arm}} respondió {{success}} de {{fixtures}} preguntas. No se ejecutó ningún control de lectura de archivos, así que los costes en tokens no son comparables.',
  allCodeMissed:
    'Todas las preguntas de código ({{count}}) fallaron en todas las configuraciones: esta batería pregunta por el propio código de trace-mcp. Ejecútala en el proyecto trace-mcp.',
  fixtureLegend:
    'Tokens devueltos · ✓ respuesta esperada encontrada · ✗ fallida: el motivo está bajo el número.',
  sectionMethod: 'Método',
  methodBody:
    'Todo número es medido: tokens exactos (o200k_base) sobre la misma batería fijada. La lectura de archivos es el control sin índice; la v1 no mide servidores ajenos.',
};
