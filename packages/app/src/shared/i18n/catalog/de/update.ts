export const update = {
  staleRoots: 'MCP-Clients laufen weiterhin auf v{{version}}',
  staleRootsTitle:
    'Deine Editoren starten trace-mcp aus {{pkgDir}}, dort liegt v{{version}}. Diese Kopie wurde von einem anderen npm installiert, das Update dieser App hat sie also nicht berührt — bis sie aktualisiert ist, nutzt jeder MCP-Client weiter den alten Server.\n\nIm Terminal aktualisieren:\n{{command}}',
  copyStaleRootCommand: 'Update-Befehl kopieren',

  duplicateApps: 'Mehrfach installiert',
  duplicateApp: '{{path}} · v{{version}}',
  duplicateAppRunning: '{{path}} · v{{version}} — läuft gerade',
  duplicateAppsTitle:
    'Auf diesem Mac liegt mehr als eine Kopie von trace-mcp:\n\n{{list}}\n\nNur die Kopie, die du öffnest, wird aktualisiert — welche du als Nächstes startest, entscheidet also über deine Version. Behalte die Kopie, die du nutzt, und verschiebe die andere in den Papierkorb — oder öffne die andere einmal und lass sie sich selbst aktualisieren.',
  revealDuplicateApp: 'Andere Kopie im Finder zeigen',

  // ── The app menu's header (AppMenu.tsx) ─────────────────────────────────
  headerVersion: 'Version {{version}}',
  headerChecking: 'Wird geprüft…',
  headerAvailable: 'Version {{version}} verfügbar',
  headerUpToDate: 'Aktuell · geprüft {{when}}',
  headerDaemonAvailable: 'Daemon-Update verfügbar · v{{version}}',
  headerBothAvailable: 'App- und Daemon-Updates verfügbar',

  // ── The update card in the sidebar (App.tsx) ────────────────────────────
  cardReadyTitle: 'v{{version}} bereit',
  cardReadySubtitle: 'Zum Installieren neu starten · v{{current}}',
  cardRestart: 'Zum Installieren neu starten',
  cardAvailableTitle: 'v{{version}} verfügbar',
  cardAvailableSubtitle: 'Aktuell v{{current}} · geprüft {{when}}',
  cardUpdate: 'Aktualisieren',
  cardUpdating: 'Wird aktualisiert…',

  // ── Settings → Updates (Settings.tsx, TRA-686) ──────────────────────────
  settingsTitle: 'Updates',
  settingsAppRow: 'App',
  settingsDaemonRow: 'Daemon',
  settingsCheck: 'Nach Updates suchen',
  channelNotConfigured: 'Update-Kanal nicht konfiguriert',
  errorChannelNotConfigured: 'Update-Kanal nicht konfiguriert — installiere die App neu, um zu aktualisieren.',
  // ── Errors built in the main process ───────────────────────────────
  updateFailed: 'Aktualisierung fehlgeschlagen',
  errorRateLimited: 'Ratenlimit erreicht (noch {{seconds}} s)',
  errorGitHubRateLimit: 'GitHub-Ratenlimit erreicht',
  errorHttp: 'HTTP {{status}}',
  errorNoReleaseTag: 'kein Release-Tag',
  errorOffline: 'offline',
  errorUnknown: 'unbekannter Fehler',
  errorFullLog: 'Vollständiges Log: {{path}}',
  errorNoNpm: '„npm“ konnte nicht gefunden werden. Installiere Node/npm oder füge es zum PATH deiner Login-Shell hinzu.',
  errorNoNpmLooked: '„npm“ konnte nicht gefunden werden. Gesucht in: SHELL-Profil, /opt/homebrew, /usr/local, nvm, Herd. Installiere Node/npm oder füge es zum PATH deiner Login-Shell hinzu.',
  errorDaemonNotNpm: 'Der laufende Daemon ist keine npm-Installation — diese App kann ihn nicht automatisch aktualisieren.',
  errorInstalledRestartFailed: 'v{{version}} installiert, aber der Neustart des Daemons ist fehlgeschlagen: {{error}}. Die neue Version wird beim nächsten Neustart übernommen.',
  versionLatest: 'aktuellsten',

} as const;
