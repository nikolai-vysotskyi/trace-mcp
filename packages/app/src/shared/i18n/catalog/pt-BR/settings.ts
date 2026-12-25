export const settings = {
  title: 'Configurações',
  back: 'Voltar',
  moreActions: 'Mais ações',
  search: 'Buscar nas configurações',
  copyDaemon: 'Copiar os dados do daemon',
  editConfigFile: 'Editar o arquivo de configuração…',
  noMatches: 'Nenhuma configuração corresponde a “{{query}}”.',

  'group.general': 'Geral',
  'group.intelligence': 'Inteligência',
  'group.quality': 'Qualidade e segurança',
  'group.infrastructure': 'Infraestrutura',
  'group.development': 'Desenvolvimento',
  'group.monitoring': 'Monitoramento',
  'group.advanced': 'Avançado',

  'daemon.title': 'Daemon',
  'daemon.state': 'Em execução',
  'daemon.summary': 'Em execução · porta {{port}} · no ar há {{uptime}}',
  'uptime.seconds': '{{value}} s',
  'uptime.minutes': '{{value}} min',
  'uptime.hours': '{{value}} h',
  'uptime.hoursMinutes': '{{hours}} h {{minutes}} min',

  'app.title': 'App',
  'app.language': 'Idioma',
  'appearance.theme': 'Tema',

  /* ── Engine selection (Rust default, Node.js legacy fallback) ─────── */
  'engine.title': 'Motor',
  'engine.choice': 'Motor',
  'engine.rust': 'Rust',
  'engine.ts': 'Node.js',
  'engine.hint':
    'Rust é o motor padrão e recomendado. Node.js / TypeScript é o fallback legado.',
  'engine.effective': 'Motor efetivo',
  'engine.effectiveRust': 'Rust',
  'engine.effectiveTs': 'Node.js (legado)',
  'engine.source': 'Selecionado por',
  'engine.sourceEnv': 'Ambiente',
  'engine.sourceNoRust': 'Ambiente (TRACE_MCP_NO_RUST)',
  'engine.sourceLauncherEnv': 'launcher.env',
  'engine.sourceDefault': 'Padrão',
  'engine.binary': 'Binário do Rust',
  'engine.binaryAvailable': 'Disponível',
  'engine.binaryUnusable': 'Encontrado, não utilizável',
  'engine.binaryMissing': 'Não encontrado',
  'engine.envOverride':
    '{{variable}} está definida e substitui este controle. Remova-a para escolher o motor aqui.',
  'engine.fallback': 'Nenhum binário Rust utilizável — usando Node.js como fallback.',
  'engine.restarting': 'Reiniciando o daemon…',
  'engine.switched': 'Alterado para {{engine}}.',
  'engine.nextStart': 'As sessões MCP conectadas aplicam a mudança na próxima inicialização.',
  'engine.saveFailed': 'Não foi possível atualizar a configuração do motor.',
  'engine.loading': 'Verificando o motor…',

  'empty.loading': 'Carregando configurações…',
  'empty.unreadableTitle': 'Não foi possível ler as configurações',
  'empty.unreadableBody':
    'O daemon está em execução, mas não devolveu a configuração dele. Reiniciá-lo costuma resolver.',
  'empty.unreachableTitle': 'Daemon inacessível',
  'empty.unreachableBody':
    'As configurações ficam no arquivo de configuração do daemon, então só dá para lê-las com ele em execução.',
  'empty.starting': 'Iniciando…',
  'empty.restart': 'Reiniciar o daemon',
  'empty.start': 'Iniciar o daemon',

  modified: 'Modificado',
  issues_one: '{{count}} problema',
  issues_many: '{{count}} de problemas',
  issues_other: '{{count}} problemas',

  reset: 'Restaurar',
  resetSection: 'Restaurar esta seção aos padrões',
  notSet: 'Não definido',
  'field.aria': '{{label}}: {{value}}',
  'field.ariaUnset': '{{label}}: não definido',
  'field.default': 'Padrão: {{value}}',
  invalidJson: 'JSON inválido',
  'json.format': 'Formatar',

  'models.select': 'Selecionar modelo…',
  'models.filter': 'Filtrar modelos',
  'models.loading': 'Carregando modelos…',
  'models.retry': 'Tentar de novo',
  'models.none': 'Nenhum modelo encontrado',
  'models.noMatches': 'Nenhuma correspondência',
  'models.clear': 'Limpar seleção',
  'models.type': 'Ou digite o nome de um modelo…',
  'models.typeAria': 'Digite o nome de um modelo',
  'models.failed': 'Falha ao buscar os modelos',
  'models.httpError': '{{provider}}: {{status}}',
  'models.authError': '{{provider}}: {{status}} (confira a chave de API)',
  'models.storedKey': 'A chave de API está salva e oculta — digite-a novamente para carregar os modelos',

  'projects.title': 'Ajustes por projeto',
  'projects.intro':
    'Sobrescreva as configurações globais para projetos específicos. Os valores se somam por cima da configuração global.',
  'projects.done': 'Concluído',
  'projects.edit': 'Editar',
  'projects.remove': 'Remover',
  'projects.staleCount_one': '{{n}} pasta não existe mais',
  'projects.staleCount_many': '{{n}} pastas não existem mais',
  'projects.staleCount_other': '{{n}} pastas não existem mais',
  'projects.removeStale_one': 'Remover {{n}} pasta ausente',
  'projects.removeStale_many': 'Remover {{n}} pastas ausentes',
  'projects.removeStale_other': 'Remover {{n}} pastas ausentes',
  'projects.folderNotFound': 'Pasta não encontrada',
  'projects.apply': 'Aplicar',
  'projects.add': 'Adicionar',
  'projects.pathAria': 'Caminho do projeto',
  'projects.overridesAria': 'Ajustes para {{path}}',

  'diff.title': 'Alterações pendentes',
  'diff.hide': 'Ocultar',
  'bar.hasErrors': 'Corrija os problemas acima antes de salvar',
  'bar.saved': 'Salvo',
  'bar.saveFailed': 'Não foi possível salvar — o daemon recusou a alteração',
  'bar.unsaved_one': '{{count}} alteração não salva',
  'bar.unsaved_many': '{{count}} de alterações não salvas',
  'bar.unsaved_other': '{{count}} alterações não salvas',
  'bar.hideChanges': 'Ocultar alterações',
  'bar.reviewChanges': 'Revisar alterações',
  'bar.discard': 'Descartar',
  'bar.saving': 'Salvando…',
  'bar.save': 'Salvar',

  'activity.title': 'Atividade de IA',
  'activity.armed': 'A próxima janela de projeto que você abrir vai cair em Atividade → Chamadas de IA.',
  'activity.idle':
    'As requisições recentes de embedding, LLM e reordenação ficam numa janela de projeto, em Atividade.',
  'activity.ready': 'Pronto',
  'activity.open': 'Abrir lá da próxima vez',

  'validate.boolean': 'Deve ser true ou false',
  'validate.number': 'Deve ser um número',
  'validate.min': 'Mín.: {{min}}',
  'validate.max': 'Máx.: {{max}}',
  'validate.string': 'Deve ser um texto',
  'validate.tooLong': 'Longo demais (máx. {{max}} caracteres)',
  'validate.pattern': 'Deve corresponder a: {{pattern}}',
  'validate.oneOf': 'Deve ser um destes: {{options}}',
  'validate.list': 'Deve ser uma lista',
  'validate.json': 'Deve ser um JSON válido (não um texto)',

  'schema._root.label': 'Geral',
  'schema._root.description': 'Atualização automática e configurações de primeiro nível',
  'schema.ai.label': 'IA e embeddings',
  'schema.ai.description':
    'Provedor de IA para busca semântica, resumos e classificação de intenção',
  'schema.security.label': 'Segurança',
  'schema.security.description': 'Detecção de segredos e limites de arquivo',
  'schema.predictive.label': 'Análise preditiva',
  'schema.predictive.description': 'Previsão de bugs, dívida técnica e risco de mudança',
  'schema.intent.label': 'Intenção e domínios',
  'schema.intent.description': 'Classificação de domínios e marcação automática',
  'schema.runtime.label': 'Tracing em execução (OTLP)',
  'schema.runtime.description': 'Ingestão de spans OpenTelemetry e análise de traces',
  'schema.topology.label': 'Topologia entre repositórios',
  'schema.topology.description': 'Subprojetos e dependências entre serviços',
  'schema.lsp.label': 'Enriquecimento por LSP',
  'schema.lsp.description':
    'Resolução do grafo de chamadas com precisão de compilador via Language Server Protocol',
  'schema.quality_gates.label': 'Quality gates',
  'schema.quality_gates.description': 'Verificações automáticas de qualidade em commits e PRs',
  'schema.tools.label': 'Exposição de ferramentas',
  'schema.tools.description': 'Controle de quais ferramentas MCP são expostas e como',
  'schema.ignore.label': 'Regras de exclusão',
  'schema.ignore.description': 'Diretórios e padrões extras a pular durante a indexação',
  'schema.frameworks.label': 'Frameworks',
  'schema.frameworks.description': 'Configurações por framework (Laravel etc.)',
  'schema.logging.label': 'Logs',
  'schema.logging.description': 'Log em arquivo e rotação',
  'schema.watch.label': 'Monitor de arquivos',
  'schema.watch.description': 'Reindexação automática ao mudar arquivos',

  'schema.f.enabled': 'Ativado',
  'schema.f.baseUrl': 'URL base',
  'schema.f.apiKey': 'Chave de API',
  'schema.f.inferenceModel': 'Modelo de inferência',
  'schema.f.fastModel': 'Modelo rápido',
  'schema.f.embeddingModel': 'Modelo de embedding',
  'schema.f.rerankerModel': 'Modelo de reordenação',
  'schema.f.autoDetect': 'Detectar servidores automaticamente',
  'schema.f.batchSize': 'Tamanho do lote',

  'schema._root.auto_update.label': 'Atualização automática',
  'schema._root.interval.label': 'Intervalo de verificação de atualizações (horas)',
  'schema._root.logLevel.label': 'Nível de log do daemon',

  'schema.ai.provider.label': 'Provedor',
  'schema.ai.provider.description':
    'onnx = local, sem configuração (baixa um modelo de ~23 MB no primeiro uso). ollama/lmstudio = local com escolha de modelo. gemini = Google Generative Language API (consumidor, chave AIza). vertex = Google Vertex AI (GCP, token bearer OAuth + projeto/região). voyage = somente embeddings da Voyage AI. Demais = APIs na nuvem.',
  'schema.ai.embedding.label': 'Usar embeddings',
  'schema.ai.embedding.description':
    'Gerar embeddings vetoriais para busca semântica e reordenação. Desligue para desativar a busca semântica mantendo a inferência.',
  'schema.ai.inference.label': 'Usar inferência',
  'schema.ai.inference.description':
    'Chamar a LLM para resumos, classificação de intenção e o Perguntar. Desligue para pular todas as chamadas de LLM mantendo os embeddings.',
  'schema.ai.fast_inference.label': 'Usar inferência rápida',
  'schema.ai.fast_inference.description':
    'Usar o modelo rápido em tarefas de baixa latência. Desligado, quem usa o caminho rápido recebe respostas vazias — deixe ligado, exceto ao depurar.',

  'schema.ai.ollama.base_url.description':
    'Endpoint do servidor Ollama. Altere se ele roda em outro host ou porta.',
  'schema.ai.lmstudio.base_url.description': 'Endpoint do servidor local do LM Studio.',
  'schema.ai.openai.base_url.description':
    'Endpoint da API da OpenAI. Altere para Azure OpenAI ou provedores compatíveis.',
  'schema.ai.openai.api_key.description': 'Obrigatória. Ou defina a variável OPENAI_API_KEY.',
  'schema.ai.anthropic.api_key.description':
    'Chave de API da Anthropic, em console.anthropic.com. Ou defina a variável ANTHROPIC_API_KEY.',
  'schema.ai.gemini.api_key.description':
    'Chave da Google Generative Language API, em ai.google.dev (começa com AIza). Ou defina a variável GEMINI_API_KEY. Para GCP/Vertex, use o provedor "vertex".',
  'schema.ai.vertex.api_key.label': 'Token de acesso',
  'schema.ai.vertex.api_key.description':
    'Token bearer OAuth2 (curta duração, ~1 h). Gere com: gcloud auth print-access-token. Ou defina a variável GOOGLE_ACCESS_TOKEN.',
  'schema.ai.vertex.project.label': 'Projeto GCP',
  'schema.ai.vertex.project.description':
    'ID do projeto do Google Cloud que hospeda o Vertex AI. Ou defina a variável GOOGLE_CLOUD_PROJECT.',
  'schema.ai.vertex.location.label': 'Região GCP',
  'schema.ai.vertex.location.description':
    'Região do Vertex AI (ex.: us-central1, europe-west4, asia-northeast1). Ou defina a variável GOOGLE_CLOUD_LOCATION.',
  'schema.ai.voyage.base_url.description': 'Endpoint da Voyage AI. Normalmente o padrão.',
  'schema.ai.voyage.api_key.description':
    'Chave de API da Voyage, em dash.voyageai.com. Ou defina a variável VOYAGE_API_KEY. Somente embeddings — sem inferência.',
  'schema.ai.mistral.base_url.description': 'Endpoint da API da Mistral.',
  'schema.ai.mistral.api_key.description':
    'Chave de API da Mistral, em console.mistral.ai. Ou defina a variável MISTRAL_API_KEY.',
  'schema.ai.groq.base_url.description': 'Endpoint da API da Groq.',
  'schema.ai.groq.api_key.description':
    'Chave de API da Groq, em console.groq.com. Ou defina a variável GROQ_API_KEY.',
  'schema.ai.together.base_url.description': 'Endpoint da API da Together AI.',
  'schema.ai.together.api_key.description':
    'Chave de API da Together, em api.together.ai. Ou defina a variável TOGETHER_API_KEY.',
  'schema.ai.deepseek.base_url.description': 'Endpoint da API da DeepSeek.',
  'schema.ai.deepseek.api_key.description':
    'Chave de API da DeepSeek, em platform.deepseek.com. Ou defina a variável DEEPSEEK_API_KEY.',
  'schema.ai.xai.base_url.description': 'Endpoint da API da xAI (Grok).',
  'schema.ai.xai.api_key.description':
    'Chave de API da xAI, em console.x.ai. Ou defina a variável XAI_API_KEY.',

  'schema.ai.ollama.inference_model.description':
    'LLM para resumos e classificação de intenção.',
  'schema.ai.ollama.fast_model.description':
    'LLM menor/mais rápida para tarefas de baixa latência. Recorre ao modelo de inferência.',
  'schema.ai.ollama.embedding_model.description':
    'Modelo de embedding para busca semântica. Precisa bater com embedding_dimensions.',
  'schema.ai.ollama.reranker_model.description':
    'Cross-encoder para reordenar os resultados da busca.',
  'schema.ai.lmstudio.inference_model.description': 'LLM carregada no LM Studio.',
  'schema.ai.lmstudio.fast_model.description': 'LLM rápida para tarefas de baixa latência.',
  'schema.ai.lmstudio.embedding_model.description': 'Modelo de embedding carregado no LM Studio.',
  'schema.ai.openai.inference_model.description':
    'LLM para resumos e classificação de intenção.',
  'schema.ai.openai.fast_model.description':
    'LLM mais rápida/barata. Recorre ao modelo de inferência.',
  'schema.ai.openai.embedding_model.description':
    'text-embedding-3-small (barato) ou text-embedding-3-large (preciso).',
  'schema.ai.anthropic.inference_model.description':
    'Modelo Claude para resumos e raciocínio.',
  'schema.ai.anthropic.fast_model.description':
    'Modelo Claude mais rápido para tarefas de baixa latência.',
  'schema.ai.gemini.inference_model.description': 'Modelo Gemini para resumos.',
  'schema.ai.gemini.fast_model.description':
    'Modelo Gemini rápido para tarefas de baixa latência.',
  'schema.ai.gemini.embedding_model.description':
    'Modelo de embedding do Gemini. Recomenda-se o text-embedding-004 (768d).',
  'schema.ai.vertex.inference_model.description':
    'Modelo hospedado no Vertex para resumos (ex.: gemini-2.5-flash, gemini-2.5-pro).',
  'schema.ai.vertex.fast_model.description':
    'Modelo Vertex rápido para tarefas de baixa latência.',
  'schema.ai.vertex.embedding_model.description':
    'Modelo de embedding do Vertex (ex.: text-embedding-005 768d, gemini-embedding-001 3072d).',
  'schema.ai.voyage.embedding_model.description':
    'Modelo de embedding da Voyage. O voyage-code-3 (1024d) é ajustado para código-fonte.',
  'schema.ai.mistral.inference_model.description': 'LLM da Mistral para resumos.',
  'schema.ai.mistral.fast_model.description': 'Modelo Mistral rápido.',
  'schema.ai.mistral.embedding_model.description': 'Modelo de embedding da Mistral (1024d).',
  'schema.ai.groq.inference_model.description': 'LLM hospedada na Groq. Inferência ultrarrápida.',
  'schema.ai.groq.fast_model.description':
    'Modelo Groq mais rápido para tarefas de baixa latência.',
  'schema.ai.groq.embedding_model.description': 'Modelo de embedding da Groq.',
  'schema.ai.together.inference_model.description': 'LLM hospedada na Together.',
  'schema.ai.together.fast_model.description': 'Modelo Together rápido.',
  'schema.ai.together.embedding_model.description': 'Modelo de embedding da Together.',
  'schema.ai.deepseek.inference_model.description': 'DeepSeek V3 para resumos e raciocínio.',
  'schema.ai.deepseek.fast_model.description': 'Modelo rápido da DeepSeek.',
  'schema.ai.xai.inference_model.description': 'Modelo Grok para resumos.',
  'schema.ai.xai.fast_model.description': 'Modelo Grok rápido.',
  'schema.ai.onnx.embedding_model.description':
    'Modelo ONNX para embeddings locais. O padrão já funciona.',

  'schema.ai.dimensions.label': 'Dimensões do embedding',
  'schema.ai.dimensions.description':
    'Tamanho do vetor. Precisa bater com o modelo (384 para MiniLM, 768 para nomic/Gemini/Vertex text-embedding-005, 1024 para Mistral/voyage-code-3, 1536 para OpenAI, 3072 para gemini-embedding-001).',
  'schema.ai.summarize.label': 'Resumir ao indexar',
  'schema.ai.summarize.description':
    'Gerar resumos em linguagem natural durante a indexação. Exige um provedor com modelo de inferência.',
  'schema.ai.summarize_batch.label': 'Tamanho do lote de resumo',
  'schema.ai.summarize_batch.description': 'Símbolos resumidos em paralelo por lote.',
  'schema.ai.summarize_kinds.label': 'Tipos a resumir',
  'schema.ai.summarize_kinds.description': 'Para quais tipos de símbolo gerar resumos.',
  'schema.ai.concurrency.label': 'Concorrência',
  'schema.ai.concurrency.description':
    'Requisições de IA em paralelo. No Ollama, use o mesmo valor de OLLAMA_NUM_PARALLEL.',

  'schema.security.secret_patterns.label': 'Padrões de segredo',
  'schema.security.max_file_size.label': 'Tamanho máx. de arquivo (bytes)',
  'schema.security.max_files.label': 'Máx. de arquivos por projeto',
  'schema.security.max_total_bytes.label': 'Bytes totais máx. por projeto',

  'schema.predictive.cache_ttl.label': 'TTL do cache (minutos)',
  'schema.predictive.git_since.label': 'Histórico do git (dias)',
  'schema.predictive.module_depth.label': 'Profundidade de módulo',
  'schema.predictive.weights.label': 'Pesos',
  'schema.predictive.weights.description': 'Pesos das pontuações de bug/dívida/risco',

  'schema.intent.auto_classify.label': 'Classificar automaticamente ao indexar',
  'schema.intent.domain_hints.label': 'Dicas de domínio',
  'schema.intent.domain_hints.description': '{ "domain": ["path/**"] }',
  'schema.intent.custom_domains.label': 'Domínios personalizados',
  'schema.intent.custom_domains.description': '[{ name, path_patterns }]',

  'schema.runtime.port.label': 'Porta OTLP',
  'schema.runtime.host.label': 'Host OTLP',
  'schema.runtime.max_body.label': 'Máx. de bytes no corpo',
  'schema.runtime.max_span_age.label': 'Idade máx. do span (dias)',
  'schema.runtime.max_aggregate_age.label': 'Idade máx. do agregado (dias)',
  'schema.runtime.prune_interval.label': 'Intervalo de limpeza',
  'schema.runtime.fqn_attributes.label': 'Atributos de FQN',
  'schema.runtime.route_patterns.label': 'Padrões de rota',

  'schema.topology.auto_detect.label': 'Detectar repositórios automaticamente',
  'schema.topology.auto_discover.label': 'Descobrir subprojetos automaticamente',
  'schema.topology.repos.label': 'Caminhos extras de repositório',
  'schema.topology.contract_globs.label': 'Globs de contrato',

  'schema.lsp.enabled.description': 'Ativar a passagem de enriquecimento por LSP após a indexação',
  'schema.lsp.auto_detect.description':
    'Detectar automaticamente os servidores LSP disponíveis (tsserver, pyright, gopls, rust-analyzer)',
  'schema.lsp.max_servers.label': 'Máx. de servidores simultâneos',
  'schema.lsp.max_servers.description': 'Limitar os processos de servidor LSP em paralelo',
  'schema.lsp.timeout.label': 'Tempo limite do enriquecimento (ms)',
  'schema.lsp.timeout.description': 'Tempo limite total da passagem de enriquecimento por LSP',
  'schema.lsp.batch_size.description': 'Símbolos processados por lote',
  'schema.lsp.servers.label': 'Ajustes de servidor',
  'schema.lsp.servers.description':
    '{ "typescript": { "command": "npx", "args": ["typescript-language-server", "--stdio"], "timeout_ms": 30000 } }',

  'schema.quality_gates.fail_on.label': 'Falhar em',
  'schema.quality_gates.rules.label': 'Regras',
  'schema.quality_gates.rules.description': 'Limites e severidades das regras',

  'schema.verify.label': 'Verificação de patches',
  'schema.verify.description': 'Verifica patches delegados em uma cópia isolada antes de aplicá-los',
  'schema.verify.max_attempts.label': 'Máximo de tentativas',
  'schema.verify.run_detected.label': 'Executar verificações detectadas',
  'schema.verify.timeout_ms.label': 'Tempo limite da verificação (ms)',
  'schema.verify.checks.label': 'Verificações personalizadas',
  'schema.verify.checks.description': 'Comandos de shell executados na cópia isolada, como [{"name": "tests", "command": "npm test", "timeout_ms": 120000}]',

  'schema.tools.preset.label': 'Preset',
  'schema.tools.include.label': 'Incluir ferramentas',
  'schema.tools.exclude.label': 'Excluir ferramentas',
  'schema.tools.description_verbosity.label': 'Detalhamento das descrições',
  'schema.tools.instructions_verbosity.label': 'Detalhamento das instruções',
  'schema.tools.meta_fields.label': 'Campos de metadados',
  'schema.tools.compact_schemas.label': 'Esquemas compactos',
  'schema.tools.compact_schemas.description':
    'Remover os parâmetros avançados dos esquemas das ferramentas para reduzir o custo em tokens (~42%)',
  'schema.tools.descriptions.label': 'Descrições personalizadas',
  'schema.tools.descriptions.description': '{ "tool_name": "description" }',

  'schema.ignore.directories.label': 'Diretórios',
  'schema.ignore.patterns.label': 'Padrões',

  'schema.frameworks.config.label': 'Configuração',
  'schema.frameworks.config.description': 'Ajustes por framework',

  'schema.logging.file.label': 'Ativar log em arquivo',
  'schema.logging.path.label': 'Caminho do arquivo de log',
  'schema.logging.level.label': 'Nível de log',
  'schema.logging.max_size.label': 'Tamanho máx. do log (MB)',

  'schema.watch.debounce.label': 'Debounce (ms)',

  /* ── Setup wizard ── */
  'app.setupWizard': "Assistente de configuração inicial",
  'app.runSetupWizard': "Executar assistente…",
  /* ── JSON editor ─────────────────────────────────────────────────── */
  'json.lines_one': '{{count}} linha',
  'json.lines_many': '{{count}} de linhas',
  'json.lines_other': '{{count}} linhas',
  'json.errorAt': '{{message}} (linha {{line}}, coluna {{col}})',


  /* ── Value metrics + clearer settings (added) ── */
  'schema._root.auto_update.description': 'Verificar e instalar atualizações do app automaticamente.',
  'schema._root.interval.description': 'Horas entre verificações de atualização em segundo plano.',
  'schema._root.logLevel.description': 'Menor nível que o daemon grava no log.',
  'schema.verify.enabled.description': 'Permitir que o verify_patch teste patches delegados em uma cópia isolada.',
  'schema.verify.max_attempts.description': 'Quantas tentativas de verificação um patch recebe antes de ser esgotado.',
  'schema.verify.run_detected.description': 'Executar verificações de sintaxe e tipo detectadas junto às personalizadas.',
  'schema.verify.timeout_ms.description': 'Tempo máximo de uma verificação, em milissegundos.',
  'schema.tools.preset.description': 'Superfície de ferramentas para clientes: minimal é a menor; full expõe todas.',
  'schema.tools.include.description': 'Anunciar apenas estas ferramentas. Deixe vazio para usar o preset.',
  'schema.tools.exclude.description': 'Ferramentas a ocultar mesmo quando o preset as inclui.',
  'schema.tools.description_verbosity.description': 'Quanto de cada descrição de ferramenta enviar: full, minimal ou none.',
  'schema.tools.instructions_verbosity.description': 'Quanto texto de instruções do servidor enviar: full, minimal ou none.',
  'schema.tools.meta_fields.description': 'Incluir metadados de resposta como dicas e avisos de orçamento.',
  'schema.tools.client_profile.label': 'Perfil do cliente',
  'schema.tools.client_profile.description': 'Adaptar a superfície de ferramentas ao cliente conectado; auto lê do handshake.',
  'schema.tools.agent_behavior.label': 'Regras de comportamento do agente',
  'schema.tools.agent_behavior.description': 'Regras extras nas instruções do servidor: strict, minimal ou off.',
  'schema.tools.default_format.label': 'Formato de resposta padrão',
  'schema.tools.default_format.description': 'json é padrão; compact empacota linhas; auto usa compact quando economiza pelo menos 15%.',
  'schema.tools.default_detail_level.label': 'Nível de detalhe padrão',
  'schema.tools.default_detail_level.description': 'Detalhe padrão para ferramentas com detail_level; vazio mantém o de cada ferramenta.',
  'schema.ignore.gitignore.label': 'Respeitar .gitignore',
  'schema.ignore.gitignore.description': 'Ignorar arquivos excluídos pelo .gitignore da raiz do projeto.',
  'schema.ignore.directories.description': 'Nomes de pastas a ignorar na indexação, além das exclusões internas.',
  'schema.ignore.patterns.description': 'Padrões estilo gitignore a excluir da indexação.',
  'schema.watch.enabled.description': 'Reindexar projetos automaticamente quando arquivos mudam.',
  'schema.watch.debounce.description': 'Milissegundos de espera após uma mudança de arquivo antes de reindexar.',
  'schema.telemetry.label': 'Telemetria e privacidade',
  'schema.telemetry.description': 'Registro local de latência e o ping anônimo de uso',
  'schema.telemetry.enabled.label': 'Registro local de latência',
  'schema.telemetry.enabled.description': 'Salvar a latência de chamadas em um arquivo SQLite local para analyze_perf. Desligado por padrão.',
  'schema.telemetry.usage_ping.label': 'Ping anônimo de uso',
  'schema.telemetry.usage_ping.description': 'Enviar uma contagem diária de instalações ativas. Desligue para optar por sair.',
  'schema.telemetry.max_rows.label': 'Linhas de latência a manter',
  'schema.telemetry.max_rows.description': 'Linhas antigas são removidas acima deste número. Use 0 para manter todas.',

  /* ── First-run clarity (UX audit) ── */
  intro: 'Estas configurações controlam o daemon local do trace-mcp e como ele indexa e responde pelos seus projetos. As alterações valem ao salvar.',
} as const;
