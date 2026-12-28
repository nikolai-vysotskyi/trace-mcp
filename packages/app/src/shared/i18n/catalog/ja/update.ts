export const update = {
  staleRoots: 'MCP クライアントは v{{version}} を使用中です',
  staleRootsTitle:
    'エディタは {{pkgDir}} から trace-mcp を起動しており、そこは v{{version}} です。このコピーは別の npm でインストールされたため、アプリを更新しても変わりません。更新するまで、すべての MCP クライアントは古いサーバーを使い続けます。\n\nターミナルから更新してください:\n{{command}}',
  copyStaleRootCommand: '更新コマンドをコピー',

  duplicateApps: '複数インストールされています',
  duplicateApp: '{{path}} · v{{version}}',
  duplicateAppRunning: '{{path}} · v{{version}} — 実行中',
  duplicateAppsTitle:
    'この Mac には trace-mcp のコピーが複数あります:\n\n{{list}}\n\n更新されるのは開いたコピーだけです。次に起動したコピーがバージョンを決めます。使うコピーを残して、もう一方はゴミ箱に移動してください。あるいは、もう一方を一度開いて自身で更新させてください。',
  revealDuplicateApp: 'もう一方のコピーを Finder に表示',

  headerVersion: 'バージョン {{version}}',
  headerChecking: '確認中…',
  headerAvailable: 'バージョン {{version}} が利用できます',
  headerUpToDate: '最新です · {{when}}に確認',
  headerDaemonAvailable: 'デーモンのアップデートが利用できます · v{{version}}',
  headerBothAvailable: 'アプリとデーモンの両方にアップデートがあります',

  cardReadyTitle: 'v{{version}} の準備ができました',
  cardReadySubtitle: '再起動でインストール · v{{current}}',
  cardRestart: 'trace-mcp アプリを再起動',
  cardAvailableTitle: 'v{{version}} が利用できます',
  cardAvailableSubtitle: '現在は v{{current}} · {{when}}に確認',
  cardUpdate: 'アップデート',
  cardUpdating: 'アップデート中…',

  settingsTitle: 'アップデート',
  settingsAppRow: 'アプリ',
  settingsDaemonRow: 'デーモン',
  settingsCheck: 'アップデートを確認',
  channelNotConfigured: 'アップデートチャンネルが設定されていません',
  errorChannelNotConfigured: 'アップデートチャンネルが設定されていません — 更新するにはアプリを再インストールしてください。',
  // ── Errors built in the main process ───────────────────────────────
  updateFailed: 'アップデートに失敗しました',
  errorRateLimited: 'レート制限中 ({{seconds}} 秒)',
  errorGitHubRateLimit: 'GitHub のレート制限に達しました',
  errorHttp: 'HTTP {{status}}',
  errorNoReleaseTag: 'リリースタグがありません',
  errorOffline: 'オフライン',
  errorUnknown: '不明なエラー',
  errorFullLog: '完全なログ: {{path}}',
  errorNoNpm: '`npm` が見つかりませんでした。Node/npm をインストールするか、ログインシェルの PATH に追加してください。',
  errorNoNpmLooked: '`npm` が見つかりませんでした。検索先: SHELL プロファイル、/opt/homebrew、/usr/local、nvm、Herd。Node/npm をインストールするか、ログインシェルの PATH に追加してください。',
  errorDaemonNotNpm: '実行中のデーモンは npm インストールではありません — このアプリは自動的に更新できません。',
  errorInstalledRestartFailed: 'v{{version}} をインストールしましたが、デーモンの再起動に失敗しました: {{error}}。更新を適用するには trace-mcp デーモンを再起動してください。',
  versionLatest: '最新版',

} as const;
