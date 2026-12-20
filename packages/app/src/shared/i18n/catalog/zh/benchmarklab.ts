export const benchmarklab = {
  title: 'Benchmark Lab',
  refresh: '刷新',
  sectionSetup: '设置',
  projectLabel: '项目',
  noProjects: '暂无项目 — 请先在 Workspace 中添加。',
  wrongProject:
    '此测试集询问的是 trace-mcp 本身的代码（IndexingPipeline、gatherContext…）。请选择 trace-mcp 项目——其他项目会错过所有代码问题。',
  armsLabel: '测试组',
  batteryNote: '{{count}} 个用例 × {{arms}} 个测试组',
  run: '运行基准测试',
  running: '运行中…',
  runningNote: '测试集在本地索引上运行 — 通常只需几秒。',
  runFailed: '运行失败',
  sectionResults: '结果',
  sectionHistory: '历史运行',
  noRunsTitle: '暂无运行记录',
  noRunsSubtitle: '选择测试组并运行 — 每次运行都会保存。',
  tableFixture: '用例',
  tableArm: '测试组',
  tableTokens: 'Token',
  tableCalls: '调用',
  tableSuccess: '成功',
  tableSavings: '相对文件读取',
  tableCost: '成本 (USD)',
  controlNote: '对照组',
  exportMarkdown: '导出 Markdown',
  copyMarkdown: '复制',
  copied: '已复制',
  provenance: '测量于 {{date}} · 构建 {{build}} · 测试集 {{sha}} · {{project}}',
  verdictPaired:
    '{{arm}} 回答了 {{fixtures}} 个问题中的 {{success}} 个（文件读取：{{control}} 个）。在双方都回答的 {{comparable}} 个问题上，{{arm}} 花费了文件读取令牌的 {{pct}}。',
  verdictNone:
    '{{arm}} 回答了 {{fixtures}} 个问题中的 {{success}} 个（文件读取：{{control}} 个）。没有问题是双方都回答的，因此令牌成本不可比较。',
  verdictNoControl:
    '{{arm}} 回答了 {{fixtures}} 个问题中的 {{success}} 个。未运行文件读取对照，因此令牌成本不可比较。',
  allCodeMissed:
    '全部代码问题（{{count}} 个）在每种配置下都未答对——此测试集询问的是 trace-mcp 本身的代码。请在 trace-mcp 项目上运行。',
  fixtureLegend:
    '返回的令牌数 · ✓ 找到预期答案 · ✗ 未找到——原因在数字下方。',
  sectionMethod: '方法',
  methodBody:
    '所有数字均为实测：在同一固定测试集上的精确 token 数（o200k_base）。文件读取是无索引的对照组；v1 不测量第三方服务。',
};
