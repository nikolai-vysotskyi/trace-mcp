export const update = {
  staleRoots: 'MCP 클라이언트가 아직 v{{version}}을 사용합니다',
  staleRootsTitle:
    '편집기는 {{pkgDir}}에서 trace-mcp를 실행하며, 그 위치는 v{{version}}입니다. 다른 npm으로 설치한 사본이라 이 앱을 업데이트해도 바뀌지 않았습니다. 업데이트하기 전까지 모든 MCP 클라이언트는 예전 서버를 계속 사용합니다.\n\n터미널에서 업데이트하세요:\n{{command}}',
  copyStaleRootCommand: '업데이트 명령 복사',

  duplicateApps: '두 곳 이상에 설치됨',
  duplicateApp: '{{path}} · v{{version}}',
  duplicateAppRunning: '{{path}} · v{{version}} — 실행 중',
  duplicateAppsTitle:
    '이 Mac에 trace-mcp 사본이 두 개 이상 있습니다:\n\n{{list}}\n\n업데이트는 실행한 사본에만 적용되므로 다음에 여는 사본이 버전을 결정합니다. 사용하는 사본을 남기고 다른 하나는 휴지통으로 옮기거나, 다른 사본을 한 번 열어 스스로 업데이트하게 하세요.',
  revealDuplicateApp: '다른 사본을 Finder에서 보기',

  headerVersion: '버전 {{version}}',
  headerChecking: '확인하는 중…',
  headerAvailable: '버전 {{version}} 사용 가능',
  headerUpToDate: '최신 상태 · {{when}} 확인',
  headerDaemonAvailable: '데몬 업데이트 사용 가능 · v{{version}}',
  headerBothAvailable: '앱과 데몬 업데이트가 모두 있습니다',

  cardReadyTitle: 'v{{version}} 준비됨',
  cardReadySubtitle: '다시 시작하면 설치 · 현재 v{{current}}',
  cardRestart: 'trace-mcp 앱 다시 시작',
  cardAvailableTitle: 'v{{version}} 사용 가능',
  cardAvailableSubtitle: '현재 v{{current}} · {{when}} 확인',
  cardUpdate: '업데이트',
  cardUpdating: '업데이트 중…',

  settingsTitle: '업데이트',
  settingsAppRow: '앱',
  settingsDaemonRow: '데몬',
  settingsCheck: '업데이트 확인',
  channelNotConfigured: '업데이트 채널이 구성되지 않았습니다',
  errorChannelNotConfigured: '업데이트 채널이 구성되지 않았습니다 — 업데이트하려면 앱을 다시 설치하세요.',
  // ── Errors built in the main process ───────────────────────────────
  updateFailed: '업데이트 실패',
  errorRateLimited: '요율 제한 ({{seconds}}초)',
  errorGitHubRateLimit: 'GitHub 요율 제한에 걸림',
  errorHttp: 'HTTP {{status}}',
  errorNoReleaseTag: '릴리스 태그 없음',
  errorOffline: '오프라인',
  errorUnknown: '알 수 없는 오류',
  errorFullLog: '전체 로그: {{path}}',
  errorNoNpm: '`npm`을 찾을 수 없습니다. Node/npm을 설치하거나 로그인 셸 PATH에 추가하세요.',
  errorNoNpmLooked: '`npm`을 찾을 수 없습니다. 검색 위치: SHELL 프로필, /opt/homebrew, /usr/local, nvm, Herd. Node/npm을 설치하거나 로그인 셸 PATH에 추가하세요.',
  errorDaemonNotNpm: '실행 중인 데몬은 npm 설치가 아닙니다 — 이 앱은 자동으로 업데이트할 수 없습니다.',
  errorInstalledRestartFailed: 'v{{version}}이 설치되었지만 데몬 재시작에 실패했습니다: {{error}}. 업데이트를 적용하려면 trace-mcp 데몬을 다시 시작하세요.',
  versionLatest: '최신 버전',

} as const;
