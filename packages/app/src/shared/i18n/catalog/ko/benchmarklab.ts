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
};
