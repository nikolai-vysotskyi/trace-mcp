export const benchmarklab = {
  title: 'Benchmark Lab',
  refresh: '更新',
  sectionSetup: '設定',
  projectLabel: 'プロジェクト',
  noProjects: 'プロジェクトがありません — 先にWorkspaceで追加してください。',
  wrongProject:
    'このバッテリーは trace-mcp 自体のコード（IndexingPipeline、gatherContext…）について質問します。trace-mcp プロジェクトを選んでください。他のプロジェクトではコードに関する質問はすべて外れます。',
  armsLabel: 'アーム',
  batteryNote: '{{count}}件 × {{arms}}アーム',
  run: 'ベンチマークを実行',
  running: '実行中…',
  runningNote: 'バッテリーはローカルインデックスで実行します — 通常は数秒です。',
  runFailed: '実行に失敗しました',
  sectionResults: '結果',
  sectionHistory: '過去の実行',
  noRunsTitle: '実行はまだありません',
  noRunsSubtitle: 'アームを選んでベンチマークを実行 — 実行ごとに保存されます。',
  tableFixture: 'フィクスチャ',
  tableArm: 'アーム',
  tableTokens: 'トークン',
  tableCalls: '呼び出し',
  tableSuccess: '成功',
  tableSavings: 'ファイル読み比',
  tableCost: 'コスト (USD)',
  controlNote: '対照',
  exportMarkdown: 'Markdownを書き出す',
  copyMarkdown: 'コピー',
  copied: 'コピーしました',
  provenance: '測定日 {{date}} · ビルド {{build}} · バッテリー {{sha}} · {{project}}',
  verdictPaired:
    '{{arm}} は {{fixtures}} 件中 {{success}} 件に回答しました（ファイル読み取り：{{control}} 件）。両方が回答した {{comparable}} 件では、{{arm}} のトークンはファイル読み取りの {{pct}} でした。',
  verdictNone:
    '{{arm}} は {{fixtures}} 件中 {{success}} 件に回答しました（ファイル読み取り：{{control}} 件）。両方が回答した質問はないため、トークンコストは比較できません。',
  verdictNoControl:
    '{{arm}} は {{fixtures}} 件中 {{success}} 件に回答しました。ファイル読み取りの対照は実行されていないため、トークンコストは比較できません。',
  allCodeMissed:
    'コードに関する質問（{{count}} 件）はすべて、すべての構成で外れました。このバッテリーは trace-mcp 自体のコードについて質問します。trace-mcp プロジェクトで実行してください。',
  fixtureLegend:
    '返されたトークン数 · ✓ 期待する回答を見つけた · ✗ 見逃した — 理由は数字の下に表示されます。',
  sectionMethod: '手法',
  methodBody:
    '数値はすべて実測です。固定バッテリー上の正確なトークン数（o200k_base）。ファイル読みはインデックスなしの対照条件で、v1は外部サーバーを測定しません。',
};
