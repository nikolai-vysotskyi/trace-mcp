export const update = {
  staleRoots: 'Les clients MCP utilisent toujours la v{{version}}',
  staleRootsTitle:
    'Vos éditeurs lancent trace-mcp depuis {{pkgDir}}, qui est en v{{version}}. Cette copie a été installée par un autre npm : mettre à jour cette app ne l’a pas touchée — tant qu’elle n’est pas mise à jour, tous les clients MCP continuent d’utiliser l’ancien serveur.\n\nMettez-la à jour depuis un terminal :\n{{command}}',
  copyStaleRootCommand: 'Copier la commande de mise à jour',

  duplicateApps: 'Installé plusieurs fois',
  duplicateApp: '{{path}} · v{{version}}',
  duplicateAppRunning: '{{path}} · v{{version}} — en cours d’exécution',
  duplicateAppsTitle:
    'Ce Mac contient plusieurs copies de trace-mcp :\n\n{{list}}\n\nSeule la copie que vous ouvrez est mise à jour : celle que vous lancerez ensuite décidera de votre version. Gardez celle que vous utilisez et placez l’autre dans la corbeille, ou ouvrez l’autre une fois et laissez-la se mettre à jour.',
  revealDuplicateApp: 'Afficher l’autre copie dans le Finder',

  headerVersion: 'Version {{version}}',
  headerChecking: 'Vérification…',
  headerAvailable: 'Version {{version}} disponible',
  headerUpToDate: 'À jour · vérifié {{when}}',
  headerDaemonAvailable: 'Mise à jour du daemon disponible · v{{version}}',
  headerBothAvailable: 'Mises à jour de l’app et du daemon disponibles',

  cardReadyTitle: 'v{{version}} prête',
  cardReadySubtitle: 'Redémarrer pour installer · v{{current}}',
  cardRestart: 'Redémarrer l’application trace-mcp',
  cardAvailableTitle: 'v{{version}} disponible',
  cardAvailableSubtitle: 'Actuellement v{{current}} · vérifié {{when}}',
  cardUpdate: 'Mettre à jour',
  cardUpdating: 'Mise à jour…',

  settingsTitle: 'Mises à jour',
  settingsAppRow: 'App',
  settingsDaemonRow: 'Daemon',
  settingsCheck: 'Rechercher des mises à jour',
  channelNotConfigured: 'Canal de mise à jour non configuré',
  errorChannelNotConfigured: 'Canal de mise à jour non configuré — réinstallez l’application pour la mettre à jour.',
  // ── Errors built in the main process ───────────────────────────────
  updateFailed: 'Échec de la mise à jour',
  errorRateLimited: 'limite de débit atteinte ({{seconds}} s)',
  errorGitHubRateLimit: 'limite de débit GitHub atteinte',
  errorHttp: 'HTTP {{status}}',
  errorNoReleaseTag: 'aucun tag de version',
  errorOffline: 'hors ligne',
  errorUnknown: 'erreur inconnue',
  errorFullLog: 'Journal complet : {{path}}',
  errorNoNpm: 'Impossible de localiser `npm`. Installe Node/npm ou ajoute-le au PATH de ton shell de connexion.',
  errorNoNpmLooked: 'Impossible de localiser `npm`. Recherché dans : profil SHELL, /opt/homebrew, /usr/local, nvm, Herd. Installe Node/npm ou ajoute-le au PATH de ton shell de connexion.',
  errorDaemonNotNpm: 'Le démon en cours n’est pas une installation npm — cette app ne peut pas le mettre à jour automatiquement.',
  errorInstalledRestartFailed: 'Version {{version}} installée, mais le redémarrage du démon a échoué : {{error}}. Redémarrez le démon trace-mcp pour appliquer la mise à jour.',
  versionLatest: 'la plus récente',

} as const;
