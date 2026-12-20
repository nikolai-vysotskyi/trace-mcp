export const benchmarklab = {
  title: 'Benchmark Lab',
  refresh: 'Atualizar',
  sectionSetup: 'Configuração',
  projectLabel: 'Projeto',
  noProjects: 'Sem projetos ainda — adicione um no Workspace.',
  wrongProject:
    'Esta bateria pergunta sobre o próprio código do trace-mcp (IndexingPipeline, gatherContext…). Escolha o projeto trace-mcp — em outros projetos, todas as perguntas de código falham.',
  armsLabel: 'Braços',
  batteryNote: '{{count}} casos × {{arms}} braços',
  run: 'Executar benchmark',
  running: 'Executando…',
  runningNote: 'A bateria roda contra o índice local — geralmente alguns segundos.',
  runFailed: 'Execução falhou',
  sectionResults: 'Resultados',
  sectionHistory: 'Execuções anteriores',
  noRunsTitle: 'Nenhuma execução ainda',
  noRunsSubtitle: 'Escolha os braços e execute — cada execução é salva.',
  tableFixture: 'Caso',
  tableArm: 'Braço',
  tableTokens: 'Tokens',
  tableCalls: 'Chamadas',
  tableSuccess: 'Êxito',
  tableSavings: 'vs. leitura',
  tableCost: 'Custo (USD)',
  controlNote: 'controle',
  exportMarkdown: 'Exportar markdown',
  copyMarkdown: 'Copiar',
  copied: 'Copiado',
  provenance: 'Medido em {{date}} · build {{build}} · bateria {{sha}} · {{project}}',
  verdictPaired:
    '{{arm}} respondeu a {{success}} de {{fixtures}} perguntas (leitura de arquivos: {{control}}). Nas {{comparable}} perguntas respondidas por ambos, {{arm}} gastou {{pct}} dos tokens da leitura de arquivos.',
  verdictNone:
    '{{arm}} respondeu a {{success}} de {{fixtures}} perguntas (leitura de arquivos: {{control}}). Nenhuma pergunta foi respondida por ambos, portanto os custos em tokens não são comparáveis.',
  verdictNoControl:
    '{{arm}} respondeu a {{success}} de {{fixtures}} perguntas. Nenhum controle de leitura de arquivos foi executado, portanto os custos em tokens não são comparáveis.',
  allCodeMissed:
    'Todas as perguntas de código ({{count}}) falharam em todas as configurações — esta bateria pergunta sobre o próprio código do trace-mcp. Execute-a no projeto trace-mcp.',
  fixtureLegend:
    'Tokens retornados · ✓ resposta esperada encontrada · ✗ perdida — o motivo está abaixo do número.',
  sectionMethod: 'Método',
  methodBody:
    'Todo número é medido: tokens exatos (o200k_base) sobre a mesma bateria fixada. A leitura de arquivos é o controle sem índice; a v1 não mede servidores de terceiros.',
};
