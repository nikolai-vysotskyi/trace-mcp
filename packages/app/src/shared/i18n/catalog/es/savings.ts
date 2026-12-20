export const savings = {
  title: 'Ahorro por uso',
  refresh: 'Actualizar',
  heroLabel: 'Menos tokens de entrada',
  heroValue: '−{{pct}}%',
  heroUsd:
    'Al menos {{tokens}} tokens devueltos: unos {{usd}}, con la tarifa de referencia Opus ({{model}}, {{rate}} por millón de tokens de entrada).',
  heroUsdDetected:
    'Al menos {{tokens}} tokens devueltos: unos {{usd}}, valorados con tu modelo configurado {{model}} ({{rate}} por millón de tokens de entrada).',
  heroUsdLegacy:
    'Al menos {{tokens}} tokens devueltos: unos {{usd}}, valorados a {{model}} ({{rate}} por millón de tokens de entrada).',
  periodLabel: 'Periodo',
  period7d: '7D',
  period30d: '30D',
  period90d: '90D',
  periodAll: 'Todo',
  periodRange7d: 'Últimos 7 días',
  periodRange30d: 'Últimos 30 días',
  periodRange90d: 'Últimos 90 días',
  periodRangeAll: 'Todo el tiempo',
  sectionTrend: 'Tokens ahorrados por día',
  chartWeekly: 'Agrupado por semana',
  chartEmpty:
    'Las estadísticas diarias se registran a partir de ahora: este gráfico se llenará a medida que uses trace-mcp.',
  dailySince: 'Registro diario desde el {{date}}',
  periodNotEnough: 'Todavía no hay suficientes llamadas medidas en este periodo ({{calls}} de {{min}}).',
  periodPartial:
    'El registro diario empezó el {{date}}: desde entonces se han registrado {{calls}} llamadas medidas. El uso anterior está dentro de tu total histórico ({{allCalls}} llamadas medidas), sin desglose por día.',
  periodPartialFigure:
    'Ventana parcial: el registro diario empezó el {{date}}; los días anteriores no están incluidos.',
  sectionBreakdown: 'Cómo se contó',
  rowBaseline: 'Base: lectura de archivos (estimada)',
  rowReturned: 'Tokens devueltos (medidos)',
  rowReduction: 'Reducción',
  rowCalls: 'Llamadas medidas',
  rowPricedAt: 'Valorado a',
  rowPeriod: 'Periodo',
  rowExcluded: 'Llamadas excluidas por no medirse',
  rowSince: 'Contando desde',
  unknown: 'Desconocido',
  sectionMethod: 'Método',
  methodBody:
    'La mitad devuelta es una estimación (caracteres/4) de los tokens que pasaron por el cable. La mitad de base —lo que habrían costado las mismas preguntas leyendo archivos— sigue siendo una estimación, así que esta cifra es un suelo, no un titular. Los dólares usan la tarifa de entrada de referencia de Opus para que las instalaciones sean comparables; tu factura real depende de tu modelo.',
  methodLink: 'Leer el método',
  rowRedirect: 'Redirección PreToolUse',
  redirectOn: 'Activada',
  redirectOff: 'Desactivada — esta cifra es un mínimo',
  redirectOffBody:
    'El hook de redirección no está instalado: los agentes siguen leyendo archivos directamente y solo se cuentan las llamadas voluntarias a trace-mcp. Activa la redirección en Clientes MCP para cerrar el ciclo.',
  notEnoughTitle: 'Todavía no hay suficientes llamadas medidas',
  notEnoughSubtitle: 'Usa trace-mcp desde tu agente un tiempo y vuelve a mirar.',
};
