export const benchmarklab = {
  title: '基准测试',
  refresh: '刷新',
  sectionSetup: '设置',
  projectLabel: '项目',
  noProjects: '暂无项目 — 请先在仪表板中添加。',
  wrongProject:
    '此测试集询问的是 trace-mcp 本身的代码（IndexingPipeline、gatherContext…）。请选择 trace-mcp 项目——其他项目会错过所有代码问题。',
  armsLabel: '模式',
  batteryNote: '{{count}} 个问题 × {{arms}} 种模式',
  run: '运行基准测试',
  running: '运行中…',
  runningNote: '测试集在本地索引上运行 — 通常只需几秒。',
  runFailed: '运行失败',
  sectionResults: '结果',
  sectionHistory: '历史运行',
  noRunsTitle: '暂无运行记录',
  noRunsSubtitle: '选择模式并运行 — 每次运行都会保存。',
  tableFixture: '问题',
  tableArm: '模式',
  tableTokens: '返回的 Token',
  tableCalls: '工具调用',
  tableSuccess: '已回答问题',
  tableSavings: '相对基线的 Token 节省',
  tableCost: '成本 (USD)',
  controlNote: '基线',
  armFileReading: '文件读取 — 无 trace‑mcp（基线）',
  armMinimal: 'minimal 预设',
  armStandard: 'standard 预设',
  armFileReadingDesc: '直接从磁盘读取原始文件，无索引——这些问题在没有 trace-mcp 时的成本。',
  armMinimalDesc: '随附预设：搜索、轮廓、单个符号读取。',
  armStandardDesc: '随附预设：打包上下文加上首个命中符号的源码。',
  fixturesCount: '{{count}} 个用例',
  tableNote: '工具调用：trace-mcp 调用（基线为文件读取）。已回答：已找到预期答案。',
  savingsSaved: '节省 {{pct}}',
  savingsMore: '多用 {{pct}}',
  exportMarkdown: '导出 Markdown',
  copyMarkdown: '复制',
  copied: '已复制',
  provenance: '测量于 {{date}} · 构建 {{build}}',
  verdictPaired:
    '{{arm}} — 已回答 {{success}}/{{fixtures}} · 相对基线{{savings}}（共同问题：{{comparable}}）',
  verdictNone:
    '{{arm}} — 已回答 {{success}}/{{fixtures}} · 与基线没有共同答对的问题，因此 Token 成本不可比较。',
  verdictNoControl:
    '{{arm}} — 已回答 {{success}}/{{fixtures}} · 未运行基线（文件读取，无 trace-mcp），因此 Token 成本不可比较。',
  allCodeMissed:
    '没有任何模式答对 {{count}} 个代码问题中的任何一个——此测试集询问的是 trace-mcp 本身的代码。请在 trace-mcp 项目上运行。',
  fixtureLegend:
    '每格：返回的 Token 数，然后 ✓ 表示找到预期答案，✗ 表示未找到。如有原因，会显示在该格下方。',
  fixtureKinds:
    '类型：symbol = 要查找的代码符号 · file = 要包含的文件 · decision = 要检索的已记录决策。',
  kindSymbol: '代码符号',
  kindFile: '文件',
  kindDecision: '已记录的决策',
  sectionMethod: '方法',
  methodBody:
    '所有数字均为实测：在同一固定测试集上的精确 token 数（o200k_base）。基线 = 无 trace-mcp、无索引的文件读取；预设测量随附的 trace-mcp 工具。v1 不测量第三方服务。',

  /* ── First-run clarity (UX audit) ── */
  scopeNote: '这套测试衡量的是 trace-mcp 在自身代码库上的表现——问题针对 trace-mcp 自己的文件和符号，而不是你的项目。',
  publishedResults: '查看已发布的结果',
};
