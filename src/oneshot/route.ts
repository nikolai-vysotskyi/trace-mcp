/**
 * Decide, without a model call, whether a task should go to one-shot or stay
 * with an agent. One-shot sees only the packed files and is judged only by the
 * project's checks, so a task qualifies when it is a single bounded edit, names
 * code the index can find, and the project has a check to verify it.
 *
 * Every doubt resolves to `agent`: a missed one-shot costs tokens, a wrong one
 * costs a failed attempt on top.
 */
import type { TraceMcpConfig } from '../config.js';
import type { Store } from '../db/store.js';
import { extractTaskHints } from '../tools/navigation/task-context.js';
import { resolveChecks } from '../tools/verification/checks.js';
import { isProvingCheck } from '../tools/verification/test-checks.js';
import type { TaskPack } from '../tools/verification/types.js';

export interface OneshotRoute {
  route: 'oneshot' | 'agent';
  reason: string;
}

const MAX_TASK_CHARS = 2000;
const MAX_LIST_ITEMS = 3;
const MAX_NAMED_TARGETS = 4;

/** Whole words or phrases; `\b` does not work next to Cyrillic letters. */
const words = (...alternatives: string[]): RegExp =>
  new RegExp(`(?<![\\p{L}\\p{N}_])(?:${alternatives.join('|')})(?![\\p{L}\\p{N}_])`, 'iu');

const POLITE = '(?:(?:please|pls|kindly|пожалуйста)[\\s,]+)?';
// "When X happens…" or "Do the…" can open a bug report, so those count as a
// question only when the first sentence ends in "?".
const QUESTION_RE = new RegExp(
  `^\\s*${POLITE}(?:explain|describe|summari[sz]e|tell me|show me|what|how|why|where|which|who|объясн\\p{L}*|расскаж\\p{L}*|опиш\\p{L}*|поясн\\p{L}*|покаж\\p{L}*|что|как|почему|зачем|где|какой|какие|кто)(?![\\p{L}\\p{N}_])` +
    `|^(?!\\s*${POLITE}(?:can|could|would|will) you\\s)[^.!?\\n]*\\?`,
  'iu',
);

const EDIT_RE = words(
  '(?:fix|add|update|implement|modify|change|rename|remove|delete|patch|extend|support|replace|make|set|ensure|return|allow|enable|disable|handle|drop|limit|clamp|exclude|ignore|skip|stop|keep|treat|validate|reject|swap|switch|raise|lower|reduce|increase|strip|correct)(?:e?s|e?d|ing)?',
  'should(?:n.t| not)?',
  'must(?:n.t| not)?',
  '(?:добав|научи|считай|поправ|исправ|расшир|обнов|реализ|удал|убер|убр|переимен|измени|поменя|замени|почини|сдела|огранич|обработ|верн|разреш|запрет|включ|отключ)\\p{L}*',
  'долж(?:ен|на|но|ны)',
);

/** First match wins; the reason is shown to the agent and to orchestrators. */
const AGENT_RULES: Array<[RegExp, string]> = [
  [
    words(
      'do(?: not|n.t) (?:change|modify|edit|touch) (?:the |any )?(?:code|files?|anything)',
      'no (?:code )?changes',
      'only (?:explain|answer)',
      'ничего не меня\\p{L}*',
      'не меня\\p{L}* (?:код|файлы?|проект)',
      'без изменений',
    ),
    'asks for no code change',
  ],
  [
    // "Fix X. Run the tests." is still an edit, so these count only up front.
    new RegExp(
      `^\\s*${POLITE}(?:(?:can|could|would|will) you\\s+)?(?:review(?! (?:comment|nit|note))|check|verify|test|run|audit|look|провер\\p{L}*|запуст\\p{L}*)(?![\\p{L}\\p{N}_])`,
      'iu',
    ),
    'asks to review or run something',
  ],
  [
    // Opening any sentence, these mean the edit depends on what they turn up.
    new RegExp(
      `(?:^|[.!?;:]\\s+|\\n\\s*)${POLITE}(?:(?:can|could|would|will) you\\s+)?(?:compare|measure|evaluate|observe|instrument|collect|benchmark|analy[sz]e|сравн\\p{L}*|посмотр\\p{L}*|измер\\p{L}*|собер\\p{L}*|проанализир\\p{L}*)(?![\\p{L}\\p{N}_])`,
      'iu',
    ),
    'asks to measure or compare something',
  ],
  [
    words(
      'investigate',
      'debug',
      'diagnose',
      'reproduce',
      '(?:find|figure) out',
      'root cause',
      'flaky',
      'intermittent(?:ly)?',
      'profile',
      'разбер\\p{L}*',
      'выясн\\p{L}*',
      'найд\\p{L}* причин\\p{L}*',
      'отлад\\p{L}*',
      'воспроизвед\\p{L}*',
    ),
    'needs investigation first',
  ],
  [
    words(
      'in (?:the|a) browser',
      'screenshots?',
      '(?:open|run|start|launch) the (?:app|site|page|server)',
      'on (?:prod|production|staging)',
      'deploy',
      '(?:check|look at|read) the logs',
      'в браузере',
      'скриншот\\p{L}*',
      'запусти\\p{L}* (?:приложение|сервер|сайт)',
      'на (?:проде|бою|стейдж\\p{L}*)',
      'задепло\\p{L}*',
      'логи',
    ),
    'needs the running app',
  ],
  [
    /(?:^|[.;,]\s*|\b(?:and|then)\s+)(?:commit|push|merge|publish|release|(?:open|create) a (?:pr|pull request))\b/i,
    'includes git or release work',
  ],
  [words('закоммит\\p{L}*', 'запуш\\p{L}*', 'смерж\\p{L}*'), 'includes git or release work'],
  [
    words(
      '(?:as|like) (?:we |i )?(?:discussed|said|agreed|before|above|last time)',
      'the above',
      'same (?:thing|as (?:before|above))',
      '(?:previous|last|earlier) (?:message|answer|attempt|change)',
      'continue',
      'try again',
      '(?:still )?(?:isn.t|not) what I meant',
      'my (?:earlier|previous|last)',
      '(?:change|put|move|switch|bring) (?:it|this|that|them) back',
      'как (?:мы )?(?:обсуждали|договорились|раньше|говорили)',
      'то же самое',
      'как было',
      'продолж\\p{L}*',
    ),
    'depends on the conversation',
  ],
  [
    words(
      'everywhere',
      'across (?:the|all)',
      'all (?:the )?(?:files|modules|tests|components|pages|endpoints)',
      '(?:whole|entire) (?:codebase|project|repo|repository|app)',
      'migrate',
      'rewrite',
      'redesign',
      'architecture',
      'new (?:mcp )?(?:tool|feature|page|service|module|screen|integration)',
      'везде',
      'во всех',
      'весь (?:проект|код)',
      'перепиш\\p{L}*',
      'мигрир\\p{L}*',
      'архитектур\\p{L}*',
    ),
    'touches too much code for one patch',
  ],
];

/** Reason the text alone rules one-shot out, or null when it may qualify. */
export function taskTextBlocker(task: string): string | null {
  const text = task.trim();
  if (QUESTION_RE.test(text)) return 'is a question';
  for (const [pattern, reason] of AGENT_RULES) if (pattern.test(text)) return reason;
  if (text.length > MAX_TASK_CHARS) return 'is too long for one bounded edit';
  if ((text.match(/^\s*(?:[-*•]|\d+[.)])\s+/gm) ?? []).length > MAX_LIST_ITEMS) {
    return 'has several parts';
  }
  if (!EDIT_RE.test(text)) return 'does not ask for a code change';
  return null;
}

/** Indexed files behind each path, route and identifier the task names. */
function locatedTargets(store: Store, task: string): string[][] {
  const hints = extractTaskHints(task);
  const targets: string[][] = [];
  if (hints.filePaths.length > 0) {
    const indexed = store.getAllFiles().map((row) => row.path);
    for (const hint of hints.filePaths) {
      targets.push(indexed.filter((file) => file === hint || file.endsWith(`/${hint}`)));
    }
  }
  if (hints.routes.length > 0) {
    const routes = store.getAllRoutes();
    for (const hint of hints.routes) {
      const files = routes
        .filter((r) => `/${r.uri.replace(/^\/+/, '')}`.toLowerCase() === hint.path)
        .map((r) => (r.file_id == null ? undefined : store.getFileById(r.file_id)?.path));
      targets.push(files.filter((file): file is string => file !== undefined));
    }
  }
  for (const { text } of hints.identifiers) {
    const symbol = store.getSymbolByName(text.split('::').pop() ?? text);
    const file = symbol && store.getFileById(symbol.file_id);
    if (file && !file.path.includes('__external__/')) targets.push([file.path]);
  }
  return targets.filter((files) => files.length > 0);
}

export function decideOneshotRoute(
  task: string,
  project: { store: Store; absRoot: string; config: TraceMcpConfig },
): OneshotRoute {
  const agent = (reason: string): OneshotRoute => ({ route: 'agent', reason });
  const blocker = taskTextBlocker(task);
  if (blocker) return agent(`the task ${blocker}`);

  const targets = locatedTargets(project.store, task);
  if (targets.length === 0) return agent('the task names no file, symbol or route in the index');
  const files = [...new Set(targets.flat())];
  if (new Set(targets.map((t) => t.join())).size > MAX_NAMED_TARGETS) {
    return agent('the task names too many places');
  }

  const verify = project.config.verify;
  if (verify?.enabled === false) {
    return agent('the project has no check that could verify the patch');
  }
  const checks = resolveChecks(
    { checks: [] } as unknown as TaskPack,
    verify,
    files,
    project.absRoot,
  );
  // Syntax/lint only shows the patch parses; a one-shot call has no tools to
  // recover when the change needs more, so leave it to an agent.
  if (!checks.some((check) => isProvingCheck(check.name))) {
    return agent('the project has no check that could verify the patch');
  }
  return { route: 'oneshot', reason: `bounded edit in ${files.slice(0, 3).join(', ')}` };
}
