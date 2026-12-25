export const benchmarklab = {
  title: '벤치마크',
  refresh: '새로고침',
  sectionSetup: '설정',
  projectLabel: '프로젝트',
  noProjects: '프로젝트가 없습니다 — 대시보드에서 먼저 추가하세요.',
  wrongProject:
    '이 배터리는 trace-mcp 자체 코드(IndexingPipeline, gatherContext…)에 대해 묻습니다. trace-mcp 프로젝트를 선택하세요. 다른 프로젝트에서는 모든 코드 질문을 놓칩니다.',
  armsLabel: '모드',
  batteryNote: '질문 {{count}}개 × 모드 {{arms}}개',
  run: '벤치마크 실행',
  running: '실행 중…',
  runningNote: '배터리는 로컬 인덱스에서 실행됩니다 — 보통 몇 초 걸립니다.',
  runFailed: '실행 실패',
  sectionResults: '결과',
  sectionHistory: '이전 실행',
  noRunsTitle: '아직 실행이 없습니다',
  noRunsSubtitle: '모드를 선택하고 벤치마크를 실행하세요 — 실행마다 저장됩니다.',
  tableFixture: '질문',
  tableArm: '모드',
  tableTokens: '반환된 토큰',
  tableCalls: '도구 호출',
  tableSuccess: '답변한 질문',
  tableSavings: '기준선 대비 토큰 절감',
  tableCost: '비용 (USD)',
  controlNote: '기준선',
  armFileReading: '파일 읽기 — trace‑mcp 없음 (기준선)',
  armMinimal: 'minimal preset',
  armStandard: 'standard preset',
  armFileReadingDesc: '디스크에서 원본 파일 읽기, 인덱스 없음 — trace-mcp 없이 같은 질문의 비용.',
  armMinimalDesc: '제공 프리셋: 검색, 아웃라인, 단일 심볼 읽기.',
  armStandardDesc: '제공 프리셋: 패킹된 컨텍스트 번들과 최고 히트 심볼 소스.',
  fixturesCount: '픽스처 {{count}}개',
  tableNote: '도구 호출: trace-mcp 호출(기준선은 파일 읽기). 답변함: 기대한 답을 찾음.',
  savingsSaved: '{{pct}} 절감',
  savingsMore: '{{pct}} 더 많음',
  exportMarkdown: 'Markdown 내보내기',
  copyMarkdown: '복사',
  copied: '복사됨',
  provenance: '측정 {{date}} · 빌드 {{build}}',
  verdictPaired:
    '{{arm}} — {{success}}/{{fixtures}}개 답변 · 기준선 대비 {{savings}}(공통 질문: {{comparable}}개)',
  verdictNone:
    '{{arm}} — {{success}}/{{fixtures}}개 답변 · 기준선과 공통으로 답변한 질문이 없어 토큰 비용을 비교할 수 없습니다.',
  verdictNoControl:
    '{{arm}} — {{success}}/{{fixtures}}개 답변 · 기준선(파일 읽기, trace-mcp 없음)을 실행하지 않아 토큰 비용을 비교할 수 없습니다.',
  allCodeMissed:
    '어떤 모드도 코드 질문({{count}}개) 중 하나에도 답하지 못했습니다. 이 배터리는 trace-mcp 자체 코드를 묻습니다. trace-mcp 프로젝트에서 실행하세요.',
  fixtureLegend:
    '각 셀: 반환된 토큰, 그다음 기대한 답을 찾으면 ✓, 아니면 ✗. 이유가 있으면 셀 아래에 표시됩니다.',
  fixtureKinds:
    '종류: symbol = 찾을 코드 심볼 · file = 포함할 파일 · decision = 가져올 기록된 결정.',
  kindSymbol: '코드 심볼',
  kindFile: '파일',
  kindDecision: '기록된 결정',
  sectionMethod: '방법',
  methodBody:
    '모든 수치는 실측입니다. 고정 배터리 위의 정확한 토큰 수(o200k_base). 기준선 = trace-mcp와 인덱스 없이 파일 읽기, 프리셋은 제공되는 trace-mcp 도구를 측정합니다. v1은 외부 서버를 측정하지 않습니다.',

  /* ── First-run clarity (UX audit) ── */
  scopeNote: '이 배터리는 trace-mcp 자체 코드베이스를 측정합니다. 질문은 trace-mcp의 파일과 심볼에 관한 것이며 내 프로젝트에 관한 것이 아닙니다.',
  publishedResults: '공개된 결과 보기',

  /* ── Clearer, visual result presentation ── */
  noSelectionTitle: '선택된 실행이 없습니다',
  noSelectionSubtitle: '아래에서 이전 실행을 고르거나 벤치마크를 실행하세요.',
  howMeasured: '측정 방법',
  methodExact:
    '토큰 수는 정확합니다 — 각 모드가 반환한 텍스트를 표준 GPT 토크나이저로 세며, 문자 수로 추정하지 않습니다.',
  methodBaseline:
    '기준선은 인덱스 없이 디스크의 원본 파일을 읽습니다. 프리셋은 포함된 trace-mcp 도구를 사용합니다. 제3자 서버는 관여하지 않습니다.',
  methodSavings:
    '토큰 절감은 두 모드가 모두 답한 질문만 비교합니다 — 놓친 질문은 절감으로 계산하지 않습니다.',
  methodCost: '비용은 모드가 반환한 토큰 수에 모델의 입력 단가를 곱해 계산합니다.',
  tokensUnit: '토큰',
  notComparable: '비교 불가',
  statusAnswered: '답변',
  statusMissed: '누락',
  fileReads: '파일 읽기',
  missedDefault: '기대한 답을 찾지 못함',
  missedQuestions: '누락: {{questions}}',
  questionPromptSymbol: '코드 심볼 “{{query}}” 찾기',
  questionPromptFile: '“{{query}}”의 파일을 찾아 컨텍스트에 포함하기',
  questionPromptDecision: '“{{query}}”와 일치하는 결정 떠올리기',
  questionsToggle: '테스트한 {{count}}개 질문 보기',
  headlineTool:
    '{{arm}}이(가) {{tokens}} 토큰을 반환했고(공통 질문에서 파일 읽기보다 {{ratio}}배 적음) {{success}}/{{fixtures}}개 질문에 답했습니다.',
  headlineToolNoBaseline:
    '{{arm}}이(가) {{tokens}} 토큰을 반환했고 {{success}}/{{fixtures}}개 질문에 답했습니다.',
  headlineBaselineOnly: '파일 읽기는 {{fixtures}}개 질문에서 {{tokens}} 토큰을 반환했습니다.',
  headlineNone: '이 실행에서는 어떤 모드도 측정되지 않았습니다.',
  headlinePairedDetail:
    '두 모드가 모두 답한 {{count}}개 질문에서 {{armTokens}} 대 {{controlTokens}} 토큰이었습니다.',
  costRowLabel: '${{price}}/M 토큰 기준 비용',
  openFailed: '해당 실행을 열 수 없습니다',
  exportFailed: '실행을 내보낼 수 없습니다',
};
