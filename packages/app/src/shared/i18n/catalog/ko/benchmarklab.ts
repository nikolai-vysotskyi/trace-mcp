export const benchmarklab = {
  title: 'Benchmark Lab',
  refresh: '새로고침',
  sectionSetup: '설정',
  projectLabel: '프로젝트',
  noProjects: '프로젝트가 없습니다 — Workspace에서 먼저 추가하세요.',
  wrongProject:
    '이 배터리는 trace-mcp 자체 코드(IndexingPipeline, gatherContext…)에 대해 묻습니다. trace-mcp 프로젝트를 선택하세요. 다른 프로젝트에서는 모든 코드 질문을 놓칩니다.',
  armsLabel: '암',
  batteryNote: '픽스처 {{count}}개 × {{arms}}개 암',
  run: '벤치마크 실행',
  running: '실행 중…',
  runningNote: '배터리는 로컬 인덱스에서 실행됩니다 — 보통 몇 초 걸립니다.',
  runFailed: '실행 실패',
  sectionResults: '결과',
  sectionHistory: '이전 실행',
  noRunsTitle: '아직 실행이 없습니다',
  noRunsSubtitle: '암을 선택하고 벤치마크를 실행하세요 — 실행마다 저장됩니다.',
  tableFixture: '픽스처',
  tableArm: '암',
  tableTokens: '토큰',
  tableCalls: '호출',
  tableSuccess: '성공',
  tableSavings: '파일 읽기 대비',
  tableCost: '비용 (USD)',
  controlNote: '대조군',
  exportMarkdown: 'Markdown 내보내기',
  copyMarkdown: '복사',
  copied: '복사됨',
  provenance: '측정 {{date}} · 빌드 {{build}} · 배터리 {{sha}} · {{project}}',
  verdictPaired:
    '{{arm}}은(는) {{fixtures}}개 중 {{success}}개 질문에 답했습니다(파일 읽기: {{control}}개). 양쪽 모두 답한 {{comparable}}개 질문에서는 {{arm}}이(가) 파일 읽기의 토큰 중 {{pct}}를 사용했습니다.',
  verdictNone:
    '{{arm}}은(는) {{fixtures}}개 중 {{success}}개 질문에 답했습니다(파일 읽기: {{control}}개). 양쪽 모두 답한 질문이 없으므로 토큰 비용을 비교할 수 없습니다.',
  verdictNoControl:
    '{{arm}}은(는) {{fixtures}}개 중 {{success}}개 질문에 답했습니다. 파일 읽기 대조군은 실행되지 않았으므로 토큰 비용을 비교할 수 없습니다.',
  allCodeMissed:
    '코드 질문({{count}}개)은(는) 모든 구성에서 놓쳐졌습니다. 이 배터리는 trace-mcp 자체 코드를 묻습니다. trace-mcp 프로젝트에서 실행하세요.',
  fixtureLegend:
    '반환된 토큰 · ✓ 기대한 답을 찾음 · ✗ 놓침 — 이유는 숫자 아래에 표시됩니다.',
  sectionMethod: '방법',
  methodBody:
    '모든 수치는 실측입니다. 고정 배터리 위의 정확한 토큰 수(o200k_base). 파일 읽기는 인덱스 없는 대조군이며, v1은 외부 서버를 측정하지 않습니다.',
};
