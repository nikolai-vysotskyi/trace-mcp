export const benchmarklab = {
  title: 'Бенчмарки',
  refresh: 'Обновить',
  sectionSetup: 'Настройка',
  projectLabel: 'Проект',
  noProjects: 'Проектов пока нет — сначала добавьте в Дашборд.',
  wrongProject:
    'Эта батарея спрашивает о самом коде trace-mcp (IndexingPipeline, gatherContext…). Выберите проект trace-mcp — у других проектов все кодовые вопросы будут пропущены.',
  armsLabel: 'Режимы',
  batteryNote: '{{count}} вопросов × {{arms}} режимов',
  run: 'Запустить бенчмарк',
  running: 'Выполняется…',
  runningNote: 'Батарея гоняется по локальному индексу — обычно несколько секунд.',
  runFailed: 'Прогон не удался',
  sectionResults: 'Результаты',
  sectionHistory: 'Прошлые прогоны',
  noRunsTitle: 'Прогонов пока нет',
  noRunsSubtitle: 'Выберите режимы и запустите — каждый прогон сохраняется.',
  tableFixture: 'Вопрос',
  tableArm: 'Режим',
  tableTokens: 'Возвращено токенов',
  tableCalls: 'Вызовы инструментов',
  tableSuccess: 'Отвечено на вопросы',
  tableSavings: 'Экономия токенов относительно baseline',
  tableCost: 'Цена (USD)',
  controlNote: 'baseline',
  armFileReading: 'Чтение файлов — без trace‑mcp (baseline)',
  armMinimal: 'пресет minimal',
  armStandard: 'пресет standard',
  armFileReadingDesc: 'Чтение сырых файлов с диска без индекса — во сколько те же вопросы обходятся без trace-mcp.',
  armMinimalDesc: 'Поставляемый пресет: поиск, очертания, чтение одного символа.',
  armStandardDesc: 'Поставляемый пресет: упакованные контекстные конверты и исходник символа по первому совпадению.',
  fixturesCount: '{{count}} фикстур',
  tableNote:
    'Вызовы инструментов: вызовы trace-mcp (для baseline — чтения файлов). Отвечено: найден ожидаемый ответ.',
  savingsSaved: '{{pct}} сэкономлено',
  savingsMore: '{{pct}} больше',
  exportMarkdown: 'Экспорт в markdown',
  copyMarkdown: 'Скопировать',
  copied: 'Скопировано',
  provenance: 'Замер {{date}} · сборка {{build}}',
  verdictPaired:
    '{{arm}} — отвечено на {{success}}/{{fixtures}} · {{savings}} относительно baseline (общих вопросов: {{comparable}})',
  verdictNone:
    '{{arm}} — отвечено на {{success}}/{{fixtures}} · нет общих вопросов с baseline, поэтому расходы токенов несопоставимы.',
  verdictNoControl:
    '{{arm}} — отвечено на {{success}}/{{fixtures}} · baseline (чтение файлов без trace-mcp) не запускалась, поэтому расходы токенов несопоставимы.',
  allCodeMissed:
    'Ни один режим не ответил ни на один из {{count}} кодовых вопросов — эта батарея спрашивает о самом коде trace-mcp. Запустите её на проекте trace-mcp.',
  fixtureLegend:
    'Каждая ячейка: возвращено токенов, затем ✓, если найден ожидаемый ответ, ✗ — если нет. Причина, если она есть, показана под ячейкой.',
  fixtureKinds:
    'Тип: symbol — кодовый символ, который нужно найти · file — файл, который нужно включить · decision — записанное решение, которое нужно найти.',
  kindSymbol: 'кодовый символ',
  kindFile: 'файл',
  kindDecision: 'записанное решение',
  sectionMethod: 'Методика',
  methodBody:
    'Каждое число измерено: точные токены (o200k_base) на той же зафиксированной батарее. Baseline — чтение файлов без trace-mcp и без индекса; пресеты меряют поставляемые инструменты trace-mcp. v1 чужие серверы не меряет.',

  /* ── First-run clarity (UX audit) ── */
  scopeNote: 'Этот набор тестов измеряет trace-mcp на его собственном коде — вопросы касаются файлов и символов trace-mcp, а не вашего проекта.',
  publishedResults: 'Посмотреть опубликованные результаты',

  /* ── Clearer, visual result presentation ── */
  noSelectionTitle: 'Прогон не выбран',
  noSelectionSubtitle: 'Выберите прошлый прогон ниже или запустите бенчмарк.',
  howMeasured: 'Как это измеряется',
  methodExact:
    'Подсчёт токенов точный — текст, который вернул каждый режим, считается стандартным GPT-токенизатором, а не оценивается по символам.',
  methodBaseline:
    'Базовая линия читает исходные файлы с диска без индекса. Пресеты используют поставляемые инструменты trace-mcp. Сторонние серверы не участвуют.',
  methodSavings:
    'Экономия токенов сравнивает только вопросы, на которые ответили оба режима — пропущенный вопрос никогда не засчитывается как экономия.',
  methodCost: 'Стоимость считается по токенам, которые вернул режим, по входной цене модели.',
  tokensUnit: 'токенов',
  notComparable: 'несопоставимо',
  statusAnswered: 'отвечено',
  statusMissed: 'пропущено',
  fileReads: 'Чтения файлов',
  missedDefault: 'ожидаемый ответ не найден',
  missedQuestions: 'Пропущено: {{questions}}',
  questionPromptSymbol: 'Найти кодовый символ «{{query}}»',
  questionPromptFile: 'Найти файл для «{{query}}» и включить его в контекст',
  questionPromptDecision: 'Вспомнить решение, совпадающее с «{{query}}»',
  questionsToggle: 'Посмотреть {{count}} проверенных вопросов',
  headlineTool:
    '{{arm}} вернул {{tokens}} токенов (в {{ratio}} раз меньше, чем чтение файлов, на общих вопросах) — отвечено на {{success}}/{{fixtures}} вопросов.',
  headlineToolNoBaseline:
    '{{arm}} вернул {{tokens}} токенов — отвечено на {{success}}/{{fixtures}} вопросов.',
  headlineBaselineOnly: 'Чтение файлов вернуло {{tokens}} токенов на {{fixtures}} вопросов.',
  headlineNone: 'В этом прогоне не измерен ни один режим.',
  headlinePairedDetail:
    'На {{count}} вопросах, на которые ответили оба режима: {{armTokens}} против {{controlTokens}} токенов.',
  costRowLabel: 'Цена при ${{price}}/M токенов',
  openFailed: 'Не удалось открыть этот прогон',
  exportFailed: 'Не удалось экспортировать прогон',
};
