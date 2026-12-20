export const benchmarklab = {
  title: 'Benchmark Lab',
  refresh: 'Обновить',
  sectionSetup: 'Настройка',
  projectLabel: 'Проект',
  noProjects: 'Проектов пока нет — добавьте в Workspace.',
  wrongProject:
    'Эта батарея спрашивает о самом коде trace-mcp (IndexingPipeline, gatherContext…). Выберите проект trace-mcp — у других проектов все кодовые вопросы будут пропущены.',
  armsLabel: 'Конфигурации',
  batteryNote: '{{count}} фикстур × {{arms}} конфигурации',
  run: 'Запустить бенчмарк',
  running: 'Выполняется…',
  runningNote: 'Батарея гоняется по локальному индексу — обычно несколько секунд.',
  runFailed: 'Прогон не удался',
  sectionResults: 'Результаты',
  sectionHistory: 'Прошлые прогоны',
  noRunsTitle: 'Прогонов пока нет',
  noRunsSubtitle: 'Выберите конфигурации и запустите — каждый прогон сохраняется.',
  tableFixture: 'Фикстура',
  tableArm: 'Конфигурация',
  tableTokens: 'Токены',
  tableCalls: 'Вызовы',
  tableSuccess: 'Успех',
  tableSavings: 'к чтению файлов',
  tableCost: 'Цена (USD)',
  controlNote: 'контроль',
  exportMarkdown: 'Экспорт в markdown',
  copyMarkdown: 'Скопировать',
  copied: 'Скопировано',
  provenance: 'Замер {{date}} · сборка {{build}} · батарея {{sha}} · {{project}}',
  verdictPaired:
    '{{arm}} ответил на {{success}} из {{fixtures}} вопросов (чтение файлов: {{control}}). В общих вопросах ({{comparable}}), где ответили оба, {{arm}} потратил {{pct}} токенов от чтения файлов.',
  verdictNone:
    '{{arm}} ответил на {{success}} из {{fixtures}} вопросов (чтение файлов: {{control}}). Ни на один вопрос оба не ответили, поэтому расходы токенов несопоставимы.',
  verdictNoControl:
    '{{arm}} ответил на {{success}} из {{fixtures}} вопросов. Контрольное чтение файлов не запускалось, поэтому расходы токенов несопоставимы.',
  allCodeMissed:
    'Все кодовые вопросы ({{count}}) пропущены всеми конфигурациями — эта батарея спрашивает о самом коде trace-mcp. Запустите её на проекте trace-mcp.',
  fixtureLegend:
    'Возвращено токенов · ✓ найден ожидаемый ответ · ✗ пропущен — причина указана под числом.',
  sectionMethod: 'Методика',
  methodBody:
    'Каждое число измерено: точные токены (o200k_base) на той же зафиксированной батарее. Чтение файлов — контроль без индекса; v1 чужие серверы не меряет.',
};
