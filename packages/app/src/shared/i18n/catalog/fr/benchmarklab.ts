export const benchmarklab = {
  title: 'Benchmark Lab',
  refresh: 'Actualiser',
  sectionSetup: 'Configuration',
  projectLabel: 'Projet',
  noProjects: 'Aucun projet — ajoutez-en un dans Workspace.',
  wrongProject:
    'Cette batterie interroge le code de trace-mcp lui-même (IndexingPipeline, gatherContext…). Choisissez le projet trace-mcp — les autres projets manquent toutes les questions de code.',
  armsLabel: 'Bras',
  batteryNote: '{{count}} cas × {{arms}} bras',
  run: 'Lancer le benchmark',
  running: 'En cours…',
  runningNote: 'La batterie tourne contre l’index local — quelques secondes en général.',
  runFailed: 'Échec de l’exécution',
  sectionResults: 'Résultats',
  sectionHistory: 'Exécutions passées',
  noRunsTitle: 'Aucune exécution',
  noRunsSubtitle: 'Choisissez les bras et lancez le benchmark — chaque exécution est enregistrée.',
  tableFixture: 'Cas',
  tableArm: 'Bras',
  tableTokens: 'Tokens',
  tableCalls: 'Appels',
  tableSuccess: 'Réussite',
  tableSavings: 'vs lecture',
  tableCost: 'Coût (USD)',
  controlNote: 'témoin',
  exportMarkdown: 'Exporter en markdown',
  copyMarkdown: 'Copier',
  copied: 'Copié',
  provenance: 'Mesuré le {{date}} · build {{build}} · batterie {{sha}} · {{project}}',
  verdictPaired:
    '{{arm}} a répondu à {{success}} questions sur {{fixtures}} (lecture de fichiers : {{control}}). Sur les {{comparable}} questions répondues par les deux, {{arm}} a dépensé {{pct}} des jetons de la lecture de fichiers.',
  verdictNone:
    '{{arm}} a répondu à {{success}} questions sur {{fixtures}} (lecture de fichiers : {{control}}). Aucune question n’a été répondue par les deux : les coûts en jetons ne sont pas comparables.',
  verdictNoControl:
    '{{arm}} a répondu à {{success}} questions sur {{fixtures}}. Aucun contrôle par lecture de fichiers n’a été lancé : les coûts en jetons ne sont pas comparables.',
  allCodeMissed:
    'Toutes les questions de code ({{count}}) ont été manquées par toutes les configurations — cette batterie interroge le code de trace-mcp lui-même. Lancez-la sur le projet trace-mcp.',
  fixtureLegend:
    'Jetons renvoyés · ✓ réponse attendue trouvée · ✗ manquée — le motif est sous le nombre.',
  sectionMethod: 'Méthode',
  methodBody:
    'Chaque chiffre est mesuré : tokens exacts (o200k_base) sur la même batterie figée. La lecture de fichiers est le témoin sans index ; la v1 ne mesure aucun serveur tiers.',
};
