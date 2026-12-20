export const benchmarklab = {
  title: 'Benchmark Lab',
  refresh: 'Atualizar',
  sectionSetup: 'Configuração',
  projectLabel: 'Projeto',
  noProjects: 'Sem projetos ainda — adicione um no Workspace.',
  wrongProject:
    'Esta bateria pergunta sobre o próprio código do trace-mcp (IndexingPipeline, gatherContext…). Escolha o projeto trace-mcp — em outros projetos, todas as perguntas de código falham.',
  armsLabel: 'Modos',
  batteryNote: '{{count}} perguntas × {{arms}} modos',
  run: 'Executar benchmark',
  running: 'Executando…',
  runningNote: 'A bateria roda contra o índice local — geralmente alguns segundos.',
  runFailed: 'Execução falhou',
  sectionResults: 'Resultados',
  sectionHistory: 'Execuções anteriores',
  noRunsTitle: 'Nenhuma execução ainda',
  noRunsSubtitle: 'Escolha os modos e execute o benchmark — cada execução é salva.',
  tableFixture: 'Pergunta',
  tableArm: 'Modo',
  tableTokens: 'Tokens retornados',
  tableCalls: 'Chamadas de ferramenta',
  tableSuccess: 'Perguntas respondidas',
  tableSavings: 'Economia de tokens vs. baseline',
  tableCost: 'Custo (USD)',
  controlNote: 'baseline',
  armFileReading: 'Leitura de arquivos — sem trace-mcp (baseline)',
  armMinimal: 'preset minimal',
  armStandard: 'preset standard',
  tableNote:
    'Chamadas de ferramenta: chamadas do trace-mcp (leituras de arquivo na baseline). Respondidas: resposta esperada encontrada.',
  savingsSaved: '{{pct}} economizados',
  savingsMore: '{{pct}} a mais',
  exportMarkdown: 'Exportar markdown',
  copyMarkdown: 'Copiar',
  copied: 'Copiado',
  provenance: 'Medido em {{date}} · build {{build}}',
  verdictPaired:
    '{{arm}} — {{success}}/{{fixtures}} respondidas · {{savings}} vs. baseline (perguntas compartilhadas: {{comparable}})',
  verdictNone:
    '{{arm}} — {{success}}/{{fixtures}} respondidas · nenhuma pergunta compartilhada com a baseline, portanto os custos em tokens não são comparáveis.',
  verdictNoControl:
    '{{arm}} — {{success}}/{{fixtures}} respondidas · nenhuma baseline (leitura de arquivos, sem trace-mcp) foi executada, portanto os custos em tokens não são comparáveis.',
  allCodeMissed:
    'Nenhum modo respondeu a qualquer uma das {{count}} perguntas de código — esta bateria pergunta sobre o próprio código do trace-mcp. Execute-a no projeto trace-mcp.',
  fixtureLegend:
    'Cada célula: tokens retornados, depois ✓ se a resposta esperada foi encontrada, ✗ se não. Um motivo, quando existe, aparece abaixo da célula.',
  fixtureKinds:
    'Tipo: symbol = um símbolo de código a encontrar · file = um arquivo a incluir · decision = uma decisão registrada a recuperar.',
  kindSymbol: 'símbolo de código',
  kindFile: 'arquivo',
  kindDecision: 'decisão registrada',
  sectionMethod: 'Método',
  methodBody:
    'Todo número é medido: tokens exatos (o200k_base) sobre a mesma bateria fixada. Baseline = leitura de arquivos sem trace-mcp e sem índice; os presets medem as ferramentas trace-mcp distribuídas. A v1 não mede servidores de terceiros.',
};
