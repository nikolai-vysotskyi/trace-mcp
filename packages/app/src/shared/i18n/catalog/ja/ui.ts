export const ui = {
  search: '検索',
  clearSearch: '検索をクリア',
  gradeBadge: '技術的負債の評価 {{grade}}',
  loading: '読み込み中',
  retry: '再試行',
  sectionError: '{{what}}を読み込めませんでした。',
  sectionsError: '{{what}}を読み込めませんでした。',

  filterMatch: '一致',
  filterExclude: '除外',
  filterPattern: '部分文字列または /regex/i',
  filterDepth: '深さ',
  regex: '正規表現',
  regexMode: '正規表現モード',
  regexInvalid: '正規表現が不正です（部分文字列で検索）',
  decreaseDepth: '深さを減らす',
  decreaseDepthTitle: '深さを減らす（または無制限にする）',
  increaseDepth: '深さを増やす',
  unlimitedDepth: '深さ無制限',
  depthLimit: '深さの上限: {{n}}',
  resetToUnlimited: '無制限に戻す',
  // ── Confirm popover defaults ──────────────────────────────────────
  confirm: '確認',
  cancel: 'キャンセル',

} as const;
