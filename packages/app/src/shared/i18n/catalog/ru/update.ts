/* Единственное число без plural-форм: главный процесс присылает максимум один
   устаревший каталог — тот, из которого MCP-клиенты действительно запускаются
   (TRA-377). */

export const update = {
  staleRoots: 'MCP-клиенты работают на v{{version}}',
  staleRootsTitle:
    'Ваши редакторы запускают trace-mcp из {{pkgDir}} — там версия v{{version}}. Эту копию установил другой npm, поэтому обновление приложения её не затронуло: пока она не обновлена, все MCP-клиенты работают со старым сервером.\n\nОбновите её из терминала:\n{{command}}',
  copyStaleRootCommand: 'Скопировать команду обновления',

  duplicateApps: 'Установлено больше одного раза',
  duplicateApp: '{{path}} · v{{version}}',
  duplicateAppRunning: '{{path}} · v{{version}} — работает сейчас',
  duplicateAppsTitle:
    'На этом Mac больше одной копии trace-mcp:\n\n{{list}}\n\nОбновляется только та копия, которую вы открываете, поэтому версию определяет та, что запустится следующей. Оставьте ту, которой пользуетесь, а другую переместите в корзину — или откройте другую один раз и дайте ей обновиться самой.',
  revealDuplicateApp: 'Показать другую копию в Finder',

  headerVersion: 'Версия {{version}}',
  headerChecking: 'Проверяем…',
  headerAvailable: 'Доступна версия {{version}}',
  headerUpToDate: 'Актуальная версия · проверено {{when}}',
  headerDaemonAvailable: 'Доступно обновление демона · v{{version}}',
  headerBothAvailable: 'Доступны обновления приложения и демона',

  cardReadyTitle: 'v{{version}} готова',
  cardReadySubtitle: 'Перезапустите, чтобы установить · v{{current}}',
  cardRestart: 'Перезапустите приложение trace-mcp',
  cardAvailableTitle: 'Доступна v{{version}}',
  cardAvailableSubtitle: 'Сейчас v{{current}} · проверено {{when}}',
  cardUpdate: 'Обновить',
  cardUpdating: 'Обновляем…',

  settingsTitle: 'Обновления',
  settingsAppRow: 'Приложение',
  settingsDaemonRow: 'Демон',
  settingsCheck: 'Проверить обновления',
  channelNotConfigured: 'Канал обновлений не настроен',
  errorChannelNotConfigured: 'Канал обновлений не настроен — переустановите приложение, чтобы обновить его.',
  // ── Errors built in the main process ───────────────────────────────
  updateFailed: 'Не удалось обновить',
  errorRateLimited: 'превышен лимит запросов ({{seconds}} с)',
  errorGitHubRateLimit: 'превышен лимит запросов GitHub',
  errorHttp: 'HTTP {{status}}',
  errorNoReleaseTag: 'нет тега релиза',
  errorOffline: 'нет сети',
  errorUnknown: 'неизвестная ошибка',
  errorFullLog: 'Полный журнал: {{path}}',
  errorNoNpm: 'Не удалось найти `npm`. Установите Node/npm или добавьте его в PATH своей оболочки входа.',
  errorNoNpmLooked: 'Не удалось найти `npm`. Поиск выполнялся в: профиль SHELL, /opt/homebrew, /usr/local, nvm, Herd. Установите Node/npm или добавьте его в PATH своей оболочки входа.',
  errorDaemonNotNpm: 'Запущенный демон — не установка из npm: это приложение не может обновить его автоматически.',
  errorInstalledRestartFailed: 'Установлена v{{version}}, но перезапуск демона не удался: {{error}}. Перезапустите демон trace-mcp, чтобы применить обновление.',
  versionLatest: 'последняя',

} as const;
