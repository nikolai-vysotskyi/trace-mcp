export const update = {
  staleRoots: 'Los clientes MCP siguen usando la v{{version}}',
  staleRootsTitle:
    'Tus editores lanzan trace-mcp desde {{pkgDir}}, que está en la v{{version}}. Esa copia la instaló otro npm, así que actualizar esta app no la tocó: hasta que se actualice, todos los clientes MCP seguirán usando el servidor antiguo.\n\nActualízala desde un terminal:\n{{command}}',
  copyStaleRootCommand: 'Copiar el comando de actualización',

  duplicateApps: 'Instalada más de una vez',
  duplicateApp: '{{path}} · v{{version}}',
  duplicateAppRunning: '{{path}} · v{{version}} — en ejecución',
  duplicateAppsTitle:
    'Este Mac tiene más de una copia de trace-mcp:\n\n{{list}}\n\nSolo se actualiza la copia que abres, así que la que inicies la próxima vez decide tu versión. Conserva la que usas y mueve la otra a la Papelera, o ábrela una vez y deja que se actualice sola.',
  revealDuplicateApp: 'Mostrar la otra copia en el Finder',

  headerVersion: 'Versión {{version}}',
  headerChecking: 'Comprobando…',
  headerAvailable: 'Versión {{version}} disponible',
  headerUpToDate: 'Actualizado · comprobado {{when}}',
  headerDaemonAvailable: 'Actualización del daemon disponible · v{{version}}',
  headerBothAvailable: 'Hay actualizaciones de la app y del daemon',

  cardReadyTitle: 'v{{version}} lista',
  cardReadySubtitle: 'Reinicia para instalarla · v{{current}}',
  cardRestart: 'Reiniciar la aplicación trace-mcp',
  cardAvailableTitle: 'v{{version}} disponible',
  cardAvailableSubtitle: 'Ahora en la v{{current}} · comprobado {{when}}',
  cardUpdate: 'Actualizar',
  cardUpdating: 'Actualizando…',

  settingsTitle: 'Actualizaciones',
  settingsAppRow: 'App',
  settingsDaemonRow: 'Daemon',
  settingsCheck: 'Buscar actualizaciones',
  channelNotConfigured: 'Canal de actualización no configurado',
  errorChannelNotConfigured: 'Canal de actualización no configurado — vuelve a instalar la app para actualizarla.',
  // ── Errors built in the main process ───────────────────────────────
  updateFailed: 'Actualización fallida',
  errorRateLimited: 'límite de frecuencia alcanzado ({{seconds}} s)',
  errorGitHubRateLimit: 'límite de frecuencia de GitHub alcanzado',
  errorHttp: 'HTTP {{status}}',
  errorNoReleaseTag: 'sin etiqueta de versión',
  errorOffline: 'sin conexión',
  errorUnknown: 'error desconocido',
  errorFullLog: 'Registro completo: {{path}}',
  errorNoNpm: 'No se pudo localizar `npm`. Instala Node/npm o añádelo al PATH de tu shell de inicio de sesión.',
  errorNoNpmLooked: 'No se pudo localizar `npm`. Buscado en: perfil de SHELL, /opt/homebrew, /usr/local, nvm, Herd. Instala Node/npm o añádelo al PATH de tu shell de inicio de sesión.',
  errorDaemonNotNpm: 'El daemon en ejecución no es una instalación de npm: esta app no puede actualizarlo automáticamente.',
  errorInstalledRestartFailed: 'Instalada la v{{version}}, pero reiniciar el daemon falló: {{error}}. Reinicia el daemon de trace-mcp para aplicar la actualización.',
  versionLatest: 'más reciente',

} as const;
