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

  /* ── Clearer, visual result presentation ── */
  noSelectionTitle: '実行が選択されていません',
  noSelectionSubtitle: '下の過去の実行を選ぶか、ベンチマークを実行してください。',
  howMeasured: '測定方法',
  methodExact:
    'トークン数は正確です — 各モードが返したテキストを標準の GPT トークナイザーで数えており、文字数からの推定ではありません。',
  methodBaseline:
    'ベースラインはインデックスなしでディスクの生ファイルを読みます。プリセットは同梱の trace-mcp ツールを使います。サードパーティのサーバーは関与しません。',
  methodSavings:
    'トークン削減は両方のモードが回答した質問だけを比較します — 見逃した質問は削減として数えません。',
  methodCost: 'コストはモードが返したトークン数にモデルの入力単価を掛けて計算します。',
  tokensUnit: 'トークン',
  notComparable: '比較不可',
  statusAnswered: '回答済み',
  statusMissed: '見逃し',
  fileReads: 'ファイル読み取り',
  missedDefault: '期待する回答が見つかりません',
  missedQuestions: '見逃し: {{questions}}',
  questionPromptSymbol: 'コードシンボル「{{query}}」を探す',
  questionPromptFile: '「{{query}}」のファイルを探してコンテキストに含める',
  questionPromptDecision: '「{{query}}」に一致する決定を思い出す',
  questionsToggle: 'テストした {{count}} 問を見る',
  headlineTool:
    '{{arm}} は {{tokens}} トークンを返し（共通の質問ではファイル読み取りより {{ratio}} 倍少ない）、{{success}}/{{fixtures}} 問に回答しました。',
  headlineToolNoBaseline:
    '{{arm}} は {{tokens}} トークンを返し、{{success}}/{{fixtures}} 問に回答しました。',
  headlineBaselineOnly: 'ファイル読み取りでは {{fixtures}} 問に {{tokens}} トークンを返しました。',
  headlineNone: 'この実行ではどのモードも測定されませんでした。',
  headlinePairedDetail:
    '両方のモードが回答した {{count}} 問では {{armTokens}} 対 {{controlTokens}} トークンでした。',
  costRowLabel: '${{price}}/M トークンでのコスト',
  openFailed: 'その実行を開けませんでした',
  exportFailed: '実行をエクスポートできませんでした',
};
