export const benchmarklab = {
  title: 'Benchmarks',
  refresh: 'Actualiser',
  sectionSetup: 'Configuration',
  projectLabel: 'Projet',
  noProjects: 'Aucun projet — ajoutez-en un dans le Tableau de bord.',
  wrongProject:
    'Cette batterie interroge le code de trace-mcp lui-même (IndexingPipeline, gatherContext…). Choisissez le projet trace-mcp — les autres projets manquent toutes les questions de code.',
  armsLabel: 'Modes',
  batteryNote: '{{count}} questions × {{arms}} modes',
  run: 'Lancer le benchmark',
  running: 'En cours…',
  runningNote: 'La batterie tourne contre l’index local — quelques secondes en général.',
  runFailed: 'Échec de l’exécution',
  sectionResults: 'Résultats',
  sectionHistory: 'Exécutions passées',
  noRunsTitle: 'Aucune exécution',
  noRunsSubtitle: 'Choisissez les modes et lancez le benchmark — chaque exécution est enregistrée.',
  tableFixture: 'Question',
  tableArm: 'Mode',
  tableTokens: 'Tokens renvoyés',
  tableCalls: 'Appels d’outils',
  tableSuccess: 'Questions répondues',
  tableSavings: 'Économie de tokens vs référence',
  tableCost: 'Coût (USD)',
  controlNote: 'référence',
  armFileReading: 'Lecture de fichiers — sans trace‑mcp (référence)',
  armMinimal: 'preset minimal',
  armStandard: 'preset standard',
  armFileReadingDesc: 'Lectures de fichiers brutes depuis le disque, sans index — ce que coûtent les mêmes questions sans trace-mcp.',
  armMinimalDesc: 'Preset livré : recherche, plans, lecture d’un seul symbole.',
  armStandardDesc: 'Preset livré : enveloppes de contexte packées plus le code du symbole principal.',
  fixturesCount: '{{count}} cas',
  tableNote:
    'Appels d’outils : appels trace-mcp (lectures de fichiers pour la référence). Répondues : réponse attendue trouvée.',
  savingsSaved: '{{pct}} économisé',
  savingsMore: '{{pct}} de plus',
  exportMarkdown: 'Exporter en markdown',
  copyMarkdown: 'Copier',
  copied: 'Copié',
  provenance: 'Mesuré le {{date}} · build {{build}}',
  verdictPaired:
    '{{arm}} — {{success}}/{{fixtures}} répondues · {{savings}} vs référence (questions partagées : {{comparable}})',
  verdictNone:
    '{{arm}} — {{success}}/{{fixtures}} répondues · aucune question partagée avec la référence, les coûts en tokens ne sont donc pas comparables.',
  verdictNoControl:
    '{{arm}} — {{success}}/{{fixtures}} répondues · aucune référence (lecture de fichiers, sans trace-mcp) n’a été lancée : les coûts en tokens ne sont donc pas comparables.',
  allCodeMissed:
    'Aucun mode n’a répondu aux {{count}} questions de code — cette batterie interroge le code de trace-mcp lui-même. Lancez-la sur le projet trace-mcp.',
  fixtureLegend:
    'Chaque cellule : tokens renvoyés, puis ✓ si la réponse attendue a été trouvée, ✗ sinon. Un motif, quand il existe, s’affiche sous la cellule.',
  fixtureKinds:
    'Type : symbol = un symbole de code à trouver · file = un fichier à inclure · decision = une décision enregistrée à récupérer.',
  kindSymbol: 'symbole de code',
  kindFile: 'fichier',
  kindDecision: 'décision enregistrée',
  sectionMethod: 'Méthode',
  methodBody:
    'Chaque chiffre est mesuré : tokens exacts (o200k_base) sur la même batterie figée. Référence = lecture de fichiers sans trace-mcp ni index ; les presets mesurent les outils trace-mcp livrés. La v1 ne mesure aucun serveur tiers.',

  /* ── First-run clarity (UX audit) ── */
  scopeNote: 'Cette batterie mesure trace-mcp sur son propre code — les questions portent sur les fichiers et symboles de trace-mcp, pas sur votre projet.',
  publishedResults: 'Voir les résultats publiés',

  /* ── Clearer, visual result presentation ── */
  noSelectionTitle: 'Aucun run sélectionné',
  noSelectionSubtitle: 'Choisissez un run précédent ci-dessous ou lancez le benchmark.',
  howMeasured: 'Comment c’est mesuré',
  methodExact:
    'Les décomptes de tokens sont exacts — le texte renvoyé par chaque mode est compté avec un tokenizer GPT standard, pas estimé à partir des caractères.',
  methodBaseline:
    'La référence lit les fichiers bruts sur le disque sans index. Les presets utilisent les outils trace-mcp livrés. Aucun serveur tiers n’intervient.',
  methodSavings:
    'L’économie de tokens ne compare que les questions auxquelles les deux modes ont répondu — une question manquée ne compte jamais comme économie.',
  methodCost:
    'Le coût est calculé à partir des tokens renvoyés par un mode au prix d’entrée du modèle.',
  tokensUnit: 'tokens',
  notComparable: 'non comparable',
  statusAnswered: 'répondues',
  statusMissed: 'manquée',
  fileReads: 'Lectures de fichiers',
  missedDefault: 'réponse attendue introuvable',
  missedQuestions: 'Manquées : {{questions}}',
  questionPromptSymbol: 'Trouver le symbole de code « {{query}} »',
  questionPromptFile: 'Trouver le fichier pour « {{query}} » et l’inclure dans le contexte',
  questionPromptDecision: 'Retrouver la décision correspondant à « {{query}} »',
  questionsToggle: 'Voir les {{count}} questions testées',
  headlineTool:
    '{{arm}} a renvoyé {{tokens}} tokens ({{ratio}}× moins que la lecture de fichiers sur les questions communes) — {{success}}/{{fixtures}} questions répondues.',
  headlineToolNoBaseline:
    '{{arm}} a renvoyé {{tokens}} tokens — {{success}}/{{fixtures}} questions répondues.',
  headlineBaselineOnly:
    'La lecture de fichiers a renvoyé {{tokens}} tokens pour {{fixtures}} questions.',
  headlineNone: 'Aucun mode n’a été mesuré dans ce run.',
  headlinePairedDetail:
    'Sur les {{count}} questions auxquelles les deux modes ont répondu : {{armTokens}} contre {{controlTokens}} tokens.',
  costRowLabel: 'Coût à ${{price}}/M tokens',
  openFailed: 'Impossible d’ouvrir ce run',
  exportFailed: 'Impossible d’exporter le run',
};
