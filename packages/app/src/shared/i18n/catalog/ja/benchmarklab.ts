export const benchmarklab = {
  title: 'ベンチマーク',
  refresh: '更新',
  sectionSetup: '設定',
  projectLabel: 'プロジェクト',
  noProjects: 'プロジェクトがありません — 先にダッシュボードで追加してください。',
  wrongProject:
    'このバッテリーは trace-mcp 自体のコード（IndexingPipeline、gatherContext…）について質問します。trace-mcp プロジェクトを選んでください。他のプロジェクトではコードに関する質問はすべて外れます。',
  armsLabel: 'モード',
  batteryNote: '{{count}}件の質問 × {{arms}}モード',
  run: 'ベンチマークを実行',
  running: '実行中…',
  runningNote: 'バッテリーはローカルインデックスで実行します — 通常は数秒です。',
  runFailed: '実行に失敗しました',
  sectionResults: '結果',
  sectionHistory: '過去の実行',
  noRunsTitle: '実行はまだありません',
  noRunsSubtitle: 'モードを選んでベンチマークを実行 — 実行ごとに保存されます。',
  tableFixture: '質問',
  tableArm: 'モード',
  tableTokens: '返されたトークン',
  tableCalls: 'ツール呼び出し',
  tableSuccess: '回答した質問',
  tableSavings: 'ベースライン比トークン削減',
  tableCost: 'コスト (USD)',
  controlNote: 'ベースライン',
  armFileReading: 'ファイル読み取り — trace‑mcpなし（ベースライン）',
  armMinimal: 'minimal preset',
  armStandard: 'standard preset',
  armFileReadingDesc: 'ディスクからの生のファイル読み取り、インデックスなし — trace-mcpなしでの同じ質問のコスト。',
  armMinimalDesc: '同梱プリセット：検索、アウトライン、単一シンボルの読み取り。',
  armStandardDesc: '同梱プリセット：パック済みコンテキストと先頭ヒットのシンボルソース。',
  fixturesCount: '{{count}}件',
  tableNote:
    'ツール呼び出し：trace-mcpの呼び出し（ベースラインではファイル読み取り）。回答済み：期待する回答が見つかったもの。',
  savingsSaved: '{{pct}}削減',
  savingsMore: '{{pct}}増',
  exportMarkdown: 'Markdownを書き出す',
  copyMarkdown: 'コピー',
  copied: 'コピーしました',
  provenance: '測定日 {{date}} · ビルド {{build}}',
  verdictPaired:
    '{{arm}} — {{success}}/{{fixtures}}件に回答 · ベースライン比{{savings}}（共通の質問：{{comparable}}件）',
  verdictNone:
    '{{arm}} — {{success}}/{{fixtures}}件に回答 · ベースラインと共通の質問がないため、トークンコストは比較できません。',
  verdictNoControl:
    '{{arm}} — {{success}}/{{fixtures}}件に回答 · ベースライン（trace-mcpなしのファイル読み取り）を実行していないため、トークンコストは比較できません。',
  allCodeMissed:
    'どのモードもコードに関する質問（{{count}}件）のいずれにも回答しませんでした。このバッテリーはtrace-mcp自体のコードについて質問します。trace-mcpプロジェクトで実行してください。',
  fixtureLegend:
    '各セル：返されたトークン数、その後に期待する回答が見つかれば✓、見つからなければ✗。理由がある場合はセルの下に表示されます。',
  fixtureKinds:
    '種類：symbol＝見つけるコードシンボル · file＝含めるファイル · decision＝取得する記録済み意思決定。',
  kindSymbol: 'コードシンボル',
  kindFile: 'ファイル',
  kindDecision: '記録済み意思決定',
  sectionMethod: '手法',
  methodBody:
    '数値はすべて実測です。固定バッテリー上の正確なトークン数（o200k_base）。ベースライン＝trace-mcpもインデックスも使わないファイル読み取り、プリセットは出荷済みのtrace-mcpツールを測定します。v1は外部サーバーを測定しません。',

  /* ── First-run clarity (UX audit) ── */
  scopeNote: 'このバッテリーは trace-mcp 自身のコードベースを計測します。質問は trace-mcp のファイルとシンボルに関するもので、あなたのプロジェクトに関するものではありません。',
  publishedResults: '公開された結果を見る',
};
