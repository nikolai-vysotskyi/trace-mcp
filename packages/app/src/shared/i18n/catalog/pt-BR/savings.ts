export const savings = {
  title: 'Economia de uso',
  refresh: 'Atualizar',
  heroLabel: 'Menos tokens de entrada',
  heroValue: '−{{pct}}%',
  heroUsd:
    'Pelo menos {{tokens}} tokens devolvidos — cerca de {{usd}}, pela tarifa de referência Opus ({{model}}, {{rate}} por milhão de tokens de entrada).',
  heroUsdDetected:
    'Pelo menos {{tokens}} tokens devolvidos — cerca de {{usd}}, precificado pelo seu modelo configurado {{model}} ({{rate}} por milhão de tokens de entrada).',
  heroUsdLegacy:
    'Pelo menos {{tokens}} tokens devolvidos — cerca de {{usd}}, ao preço de {{model}} ({{rate}} por milhão de tokens de entrada).',
  periodLabel: 'Período',
  period7d: '7D',
  period30d: '30D',
  period90d: '90D',
  periodAll: 'Tudo',
  periodRange7d: 'Últimos 7 dias',
  periodRange30d: 'Últimos 30 dias',
  periodRange90d: 'Últimos 90 dias',
  periodRangeAll: 'Todo o período',
  sectionTrend: 'Tokens economizados por dia',
  chartWeekly: 'Agrupado por semana',
  chartEmpty:
    'As estatísticas diárias são registradas a partir de agora — este gráfico vai se preencher conforme você usa o trace-mcp.',
  dailySince: 'Registro diário desde {{date}}',
  periodNotEnough: 'Ainda não há chamadas medidas suficientes neste período ({{calls}} de {{min}}).',
  periodPartial:
    'O registro diário começou em {{date}} — {{calls}} chamadas medidas registradas desde então. O uso anterior está no seu total histórico ({{allCalls}} chamadas medidas), sem detalhamento por dia.',
  periodPartialFigure:
    'Janela parcial: o registro diário começou em {{date}} — os dias anteriores não estão incluídos.',
  sectionBreakdown: 'Como foi contado',
  rowBaseline: 'Base: leitura de arquivos (estimada)',
  rowReturned: 'Tokens devolvidos (medidos)',
  rowReduction: 'Redução',
  rowCalls: 'Chamadas medidas',
  rowPricedAt: 'Precificado em',
  rowPeriod: 'Período',
  rowExcluded: 'Chamadas excluídas por não medidas',
  rowSince: 'Contando desde',
  unknown: 'Desconhecido',
  sectionMethod: 'Método',
  methodBody:
    'A metade devolvida é uma estimativa (caracteres/4) dos tokens que passaram pelo fio. A metade da base — o que as mesmas perguntas teriam custado lendo arquivos — ainda é uma estimativa, então este número é um piso, não uma manchete. Os valores em dólar usam a tarifa de entrada de referência do Opus para que as instalações sejam comparáveis; sua conta real depende do seu modelo.',
  methodLink: 'Ler o método',
  rowRedirect: 'Redirecionamento PreToolUse',
  redirectOn: 'Ativo',
  redirectOff: 'Inativo — este número é um piso',
  redirectOffBody:
    'O hook de redirecionamento não está instalado: os agentes continuam lendo arquivos diretamente e só chamadas voluntárias ao trace-mcp são contadas. Ative o redirecionamento em Clientes MCP para fechar o ciclo.',
  notEnoughTitle: 'Ainda não há chamadas medidas suficientes',
  notEnoughSubtitle: 'Use o trace-mcp pelo seu agente por um tempo e volte aqui.',
};
