# trace-mcp UI Localization Glossary

Canonical terms and localization conventions across languages for the trace-mcp desktop app and tools.

## Principles

1. **macOS Tahoe (macOS 26) Standard**: Use native Apple macOS terminology for OS concepts (e.g., Japanese: `ウインドウ`, `フォルダ`, `新規ウインドウ` without elongated vowel marks; German: standard Apple menu naming).
2. **Developer & AI Terminology**: Terms like MCP, CLI, JSON, OTLP, FQN, Git, OWASP, PR, SHA remain untranslated identifiers.
3. **Punctuation & Typography**:
   - **Japanese**: Full-width punctuation（、。）in prose; no extra space between numbers and Japanese units (e.g., `10分`, `1件`, `5本` instead of `10 分`, `1 件`, `5 本`).
   - **German**: Informal tone (*du/deine/dein*, never mix with formal *Sie/Ihre*). Spelling with *x* for *indexieren / indexiert* (never *indizieren*).
   - **Hindi**: Devanagari throughout. A Latin word left inside a Devanagari sentence ("कोई सिक्योरिटी findings नहीं") is the defect, not the shortcut — either transliterate it (सिक्योरिटी, डेड एक्सपोर्ट, इंडेक्स) or use the Hindi word (निष्कर्ष). Only bare identifiers stay Latin: MCP, OWASP, JSON, A–F grades.
   - **Korean**: a word never breaks across lines. See Principle 6.
4. **Button & Action Precision**: Action buttons should name the exact action concisely (e.g., "一時停止" for temporary pause vs "停止" for complete stop).
5. **Width Budgets**: Some labels sit in a fixed slot and truncate rather than wrap. Measured on the running renderer at 1280 pt, sidebar expanded:
   - Workspace KPI tile label (`kpi*` in `workspace.ts`, 11 px, `.truncate`): **96 px**. German "Braucht Aufmerksamkeit" needed 132 px and rendered as "Braucht Aufmer…"; shortened to "Zu prüfen" (52 px).
   - When a translation overruns a budget, shorten the string first. Change the CSS only if English overruns too.
6. **Line breaking is per script, not per app**: `word-break: break-word` is what lets a German compound break inside a fixed box, and it is exactly what splits a Hangul word — "항목" rendered as "항" over "목" on the workspace KPI strip. Wrapping labels use `.wrap-label`, which carries `:lang(ko) { word-break: keep-all }`. Numbers are `whitespace-nowrap` in every language ("+22.3" over "k" is a different number). Both rules are in `DESIGN.md` under localization.

---

## Core Glossary

| English (en) | German (de) | Japanese (ja) | Russian (ru) | Notes / Context |
| :--- | :--- | :--- | :--- | :--- |
| **Index** | Index | インデックス | Индекс | Core index data structure |
| **Indexing** | Wird indexiert | インデックス中 | Индексация | Active background indexing state |
| **Reindex** | Neu indexieren | 再インデックス | Переиндексировать | Action to reindex project |
| **Symbol** / **Symbols** | Symbol / Symbole | シンボル | Символ / Символы | Code entity (function, class, method) |
| **Edge** / **Edges** | Kante / Kanten | エッジ | Связь / Связи | Graph dependency connection |
| **Guard** | Guard | ガード | Guard | Hook interceptor protection layer |
| **Enforcement** | Durchsetzung | 適用 / ガード適用 | Применение | Guard rule application (not "強制") |
| **Strict** | Strikt | ストリクト | Строгий | Full blocking mode |
| **Coach** | Coach | コーチ | Обучающий | Advisory / suggestions-only mode |
| **Off** | Aus | オフ | Отключен | Disabled mode |
| **Pause** / **Bypass** | Pausieren | 一時停止 | Приостановить | Temporary bypass (not "停止") |
| **Dead exports** | Tote Exporte | 未使用エクスポート | Неиспользуемые экспорты | Exported symbols never imported |
| **Dead code** | Toter Code | デッドコード | Мёртвый код | Unreachable or unused code |
| **Untested** | Ungetestet | 未テスト | Без тестов | Code with no test coverage |
| **Decision** | Entscheidung | 決定事項 | Решение | Architecture decision / record |
| **Memory** | Wissen (surface) / Speicher (RAM) | メモリ | Память | Assistant memory & project knowledge |
| **Corpus** / **Corpora** | Korpus / Korpora | コーパス | Корпус / Корпусы | Saved code slice for assistant |
| **Mined sessions** | Ausgewertete Sitzungen | 抽出済みセッション | Извлечённые сессии | Past assistant transcripts analyzed |
| **Review queue** | Prüfliste | レビュー待ち | Очередь на проверку | Unreviewed mined decisions |
| **Ask** | Fragen | 質問 | Вопрос | AI conversational assistant surface |
| **Insights** | Insights | インサイト | Аналитика | Code intelligence & drift reports |
| **Notebook** | Notebook | ノートブック | Блокнот | Tool scratchpad / query runner |
| **Activity** | Aktivität | アクティビティ | Активность | Live tool & AI request feed |
| **Graph** | Graph | グラフ | Граф | Visual code dependency graph |
| **Tech-debt grade** | Tech-Debt-Note | 技術的負債の評価 | Оценка техдолга | A–F code quality grade |
| **Findings** | Funde | 検出 | Находки | Code smell / issue scanner results |
| **Stale** (session) | Veraltet | 応答なし | Давно молчит | No heartbeat for 120 s — *not* "expired"; the client may come back |
| **Needs attention** | Zu prüfen | 要対応 | Требуют внимания | Workspace KPI tile — 96 px budget, see Principle 5 |
| **Coverage** | Abdeckung | カバレッジ | Покрытие | Dependency & plugin coverage |
| **Dashboard** | Dashboard | ダッシュボード | Дашборд | Top-level projects table — renamed from Workspace at user request; the screen's code (`Workspace.tsx`, `workspace.ts`) keeps the old name, the display label does not |
| **MCP clients** | MCP-Clients | MCP クライアント | MCP-клиенты | Connected editor clients — sentence case in en (shell nav, tray and title agree); ru follows the shell label `MCP-клиенты` |
| **Settings** | Einstellungen | 設定 | Настройки | App & daemon configuration |
| **Usage savings** | Einsparungen | 使用による節約 | Экономия использования | Accumulated cost/token savings (DE plural: Einsparungen) — renamed from "Usage Savings"/«Экономия от использования» for sentence-case consistency with the other nav labels |
| **Setup Assistant** | Einrichtungsassistent | 設定アシスタント | Мастер настройки | macOS Tahoe standard (JA: 設定アシスタント, not ウィザード) |
| **Window** (macOS) | Fenster | ウインドウ | Окно | macOS standard (JA: ウインドウ, not ウィンドウ) |
| **Folder** (macOS) | Ordner | フォルダ | Папка | macOS standard (JA: フォルダ, not フォルダー) |

---

## Hindi (hi)

Settled 2026-09-04 (TRA-803), first pass over the language. The rest of the glossary
rows are still open for Hindi — fill them as each surface is reviewed.

| English (en) | Hindi (hi) | Notes / Context |
| :--- | :--- | :--- |
| **Dashboard** | डैशबोर्ड | Sidebar row, tray, "remove from dashboard". Renamed from वर्कस्पेस when the screen was renamed Workspace→Dashboard; before that it was the one nav label left as Latin "Workspace". |
| **Finding** / **Findings** | निष्कर्ष | Scanner result. Used for the filter group, both KPI criteria captions, the Security column tip, the row badge and the Ask slash-command hint — every one of them previously read "findings" in Latin. Uninflected in the plural, which is normal for a Hindi technical noun. |
| **Critical / High** (severity) | क्रिटिकल / हाई | Transliterated, matching सिक्योरिटी. |
| **Healthy** (KPI) | स्वस्थ | Was "ठीक-ठाक", which means *so-so* — the opposite of what a grade-A tile claims. Kept distinct from `statusOk` = ठीक. |
| **Connect** | कनेक्ट करें | Was "जोड़ें", the same word as the workspace toolbar's **+ Add** — two different actions under one label. |
| **Connected** | कनेक्टेड | Was "जुड़ा हुआ" in MCP clients and "कनेक्टेड" in the setup wizard, for the same state. One word. |
| **Decision** / **Decisions** | निर्णय | The Memory surface's noun. Was Latin "decision(s)" inside Devanagari sentences across Memory, Ask and the stats tab — the TRA-803 defect, settled for this word in the localization audit. Uninflected in the plural. |
| **Corpus** / **Corpora** | कॉर्पस | Transliterated, like सिक्योरिटी. Was Latin "corpus/corpora" in the Memory tab, its counts and its sentences. |
| **Ask** | प्रश्न | Nav label and Ask screen title. Was Latin "Ask" while every other language translated it (fr/ko keep "Ask" as the product name; hi does not). |
| **Graph** / **Memory** / **Notebook** / **Insights** (nav) | ग्राफ़ / मेमोरी / नोटबुक / इनसाइट्स | Sidebar labels, transliterated like the rest of the hi nav. Were Latin while the screens they open were already Devanagari. |
| **Strict** / **Coach** (guard modes) | स्ट्रिक्ट / कोच | Transliterated, matching the onboarding copy that already used कोच मोड in prose. |

## Korean (ko)

| English (en) | Korean (ko) | Notes / Context |
| :--- | :--- | :--- |
| **Healthy** (KPI) | 양호 | |
| **Needs attention** (KPI) | 주의 필요 | |
| **Dashboard** | 대시보드 | Renamed from 작업 공간 when the screen was renamed Workspace→Dashboard. |

No string changes this pass — Korean read correctly on the workspace and MCP Clients
screens. Its one defect was line breaking, fixed in CSS (Principle 6).

## Chinese, Simplified (zh)

Settled 2026-09-05 (TRA-953), first pass over the language. Reviewed on the running
renderer: Workspace, MCP Clients, Settings, Project Overview (Index / Guard / Coverage /
Quality). Layout held everywhere, including the 640×420 window minimum — the defects were
all terminology.

| English (en) | Chinese (zh) | Notes / Context |
| :--- | :--- | :--- |
| **Guard** | guard | Untranslated, as in every other catalogue. Two strings called it 守卫 while thirteen others in the same file said `guard` — one feature, two names, on one screen. |
| **Enforcement** | 管控 | Guard row label; 管控级别 for MCP Clients' "Enforcement level". Was 强制 ("coerce"), the word this glossary already rejects for Japanese. Not 拦截 either: interception is only the strict half of what the guard does. A row labelled 拦截 sits directly under a Coach mode whose own help text promises 从不拦截, and MCP Clients' `levelBase` is CLAUDE.md routing hints with no interception at all. 管控 covers both halves. |
| **Coach** (mode) | 指导 | Advisory, hints-only mode. Was 教练 — a sports coach — in the segmented control, the promotion row and the setup copy. |
| **Strict** (mode) | 严格 | |
| **Off** (mode) | 关闭 | |
| **Daemon** | 守护进程 | Distinct from `guard`. |
| **Quality gates** | 质量门禁 | The CI term, not a literal door. Correct — do not "fix" it. |
| **Findings** | 项发现 | Left as is this pass; it reads thin but is not wrong, and changing it touches the filter group, the badge and the Ask hint together. Next zh pass decides. |

One copy fix beyond the table: the daemon-down empty state said 启动它就能重新看到 —
"start it and you can see again", with nothing to see. Now names the object
(重新看到这些项目), the way the English does.

## Spanish (es)

Reviewed 2026-09-05 (TRA-953) on the same four screens, light appearance, 1100 pt and
the 640×420 minimum. **No string changes.** Recorded so the next pass does not re-open
what was already checked:

| English (en) | Spanish (es) | Notes / Context |
| :--- | :--- | :--- |
| **Guard** | guard / el guard | Untranslated, with the article. Consistent throughout. |
| **Enforcement** | Aplicación | |
| **Coach** (mode) | Guía | |
| **Healthy** (KPI) | Sanos | Fits the 96 px tile budget (Principle 5). |
| **Needs attention** (KPI) | Requieren atención | Fits at the window minimum, where the tile becomes a single row. |
| **Quality gates** | Puertas de calidad | The established Spanish rendering in this domain, not a literal miss. Do not "fix" it. |

The `_many` plural forms added by TRA-450 carry the partitive **de** (`{{n}} de llamadas`,
`Pausar {{count}} de minutos`). That looks wrong at a glance and is right: Spanish's `many`
category is reached at a million, where `un millón **de** minutos` is the grammatical form.
Leave them alone.

## German (de)

Settled 2026-09-08 (TRA-1220). Reviewed on the running renderer across Workspace, Savings,
MCP Clients, Settings, and Project Overview at 1280 pt and the 640×420 minimum.

| English (en) | German (de) | Notes / Context |
| :--- | :--- | :--- |
| **Search settings** | Einstellungen suchen | SearchField placeholder in Settings. Was "Einstellungen durchsuchen" (24 chars), which truncated on the 640×420 window minimum. "Einstellungen suchen" fits comfortably without overflow. |
| **Usage savings** | Einsparungen | Plural. Was "Einsparung" (singular). Standard German accounting and software terminology for accumulated savings / cost reductions. |
| **Run setup…** | Einrichten… | Action button in Settings to launch the setup assistant. Was "Assistent starten…" (18 chars), which crowded the row at 640 px width. "Einrichten…" matches Apple's macOS Tahoe verb pattern and fits within 11 chars. |

## Japanese (ja)

Settled 2026-09-08 (TRA-1220). Reviewed on the running renderer across Workspace, Savings,
MCP Clients, Settings, and Project Overview at 1280 pt and the 640×420 minimum.

| English (en) | Japanese (ja) | Notes / Context |
| :--- | :--- | :--- |
| **Setup Assistant** | 設定アシスタント | macOS Apple HIG standard for the onboarding flow. Was Windows-legacy "初期セットアップウィザード", which was 13 chars long and caused card row crowding. |
| **Run setup…** | 設定を開く… | Button action to launch the setup assistant. Was "ウィザードを実行…", which truncated with an ellipsis inside the button on a 640 px window width. "設定を開く…" is 6 chars and fits cleanly. |
| **Savings estimate copy** | 控えめな下限値であり、誇張のない試算 | Replaced literal idiom translation "下限であって見出しではありません" ("a floor, not a headline"), which makes no sense in Japanese because "見出し" means article title / heading. |

