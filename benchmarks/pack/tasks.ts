/**
 * Frozen task set for the offline pack benchmark.
 *
 * Every task is measured against committed fixtures only (no model, no
 * network). `expectedFiles` and `evidence` are labels written from reading the
 * fixture sources; they are not derived from the pack, so file/evidence recall
 * measures whether the pack actually kept the material a human would look for.
 *
 * `requiredFiles` is the stricter contract: files the pack MUST emit for that
 * task. It is a subset of `expectedFiles` (hinted files, the direct target) so
 * a natural-language miss shows up in recall instead of failing the contract.
 */

export interface EvidenceSpec {
  /** Fixture-relative path the evidence lives in. */
  file: string;
  /** Exact substring a reader needs to see (not an abstract symbol name). */
  needle: string;
}

export type TaskCategory = 'understand' | 'edit' | 'bugfix' | 'create';
export type TaskLanguage = 'en' | 'ru';
export type TaskHint = 'hinted' | 'natural' | 'n/a';

export interface PackTaskSpec {
  id: string;
  fixture: FixtureId;
  task: string;
  category: TaskCategory;
  language: TaskLanguage;
  hint: TaskHint;
  /** Explicit token_budget passed to get_task_context(mode:"pack"). */
  tokenBudget: number;
  /**
   * True when the budget is expected to bind (fixture source is larger than
   * the budget), so budget utilisation is asserted. False for default-budget
   * tasks on tiny fixtures where unused budget is expected.
   */
  budgetBound: boolean;
  /** Pack mode the server should choose for this task. */
  expectedPackMode: 'understand' | 'edit' | 'create';
  /** Optional `files` override for create-mode paths. */
  files?: string[];
  expectedFiles: string[];
  requiredFiles: string[];
  evidence: EvidenceSpec[];
}

export type FixtureId = 'sample-repo' | 'ticket-gate';

export interface FixtureSpec {
  id: FixtureId;
  /** Committed, repo-relative fixture root. */
  relDir: string;
  /** File extensions counted as "source files" for raw-read baselines. */
  sourceExtensions: string[];
  description: string;
}

export const FIXTURES: FixtureSpec[] = [
  {
    id: 'sample-repo',
    relDir: 'benchmarks/token-economy/fixtures/sample-repo',
    sourceExtensions: ['.ts', '.tsx', '.js', '.php'],
    description:
      '46-file mixed TS/JS/TSX/PHP token-economy fixture (auth/token helpers, 30 callers, PHP model)',
  },
  {
    id: 'ticket-gate',
    relDir: 'rust/fixtures/ticket-gate',
    sourceExtensions: ['.php'],
    description:
      '8-file Laravel-like PHP fixture (TicketController access gate, models, feature test)',
  },
];

export const PACK_TASKS: PackTaskSpec[] = [
  // ── sample-repo: understand (English) ────────────────────────────────────
  {
    id: 'understand-en-hinted-token',
    fixture: 'sample-repo',
    task: 'explain how signToken and verifyToken work together in src/token.ts',
    category: 'understand',
    language: 'en',
    hint: 'hinted',
    tokenBudget: 16000,
    budgetBound: false,
    expectedPackMode: 'understand',
    expectedFiles: ['src/token.ts', 'src/auth.ts', 'src/utils/format.ts', 'tests/auth.test.ts'],
    requiredFiles: ['src/token.ts', 'src/auth.ts'],
    evidence: [
      { file: 'src/token.ts', needle: 'export function signToken' },
      { file: 'src/token.ts', needle: 'export function verifyToken' },
      { file: 'src/token.ts', needle: "value.startsWith('tok_')" },
      { file: 'src/auth.ts', needle: 'import { signToken, verifyToken }' },
      { file: 'tests/auth.test.ts', needle: 'round-trips a signed token' },
    ],
  },
  {
    id: 'understand-en-natural-auth',
    fixture: 'sample-repo',
    task: 'explain how user authentication verifies and decodes tokens',
    category: 'understand',
    language: 'en',
    hint: 'natural',
    tokenBudget: 16000,
    budgetBound: false,
    expectedPackMode: 'understand',
    expectedFiles: ['src/auth.ts', 'src/token.ts', 'src/api/routes.ts', 'tests/auth.test.ts'],
    requiredFiles: ['src/auth.ts', 'src/token.ts'],
    evidence: [
      { file: 'src/auth.ts', needle: 'class AuthService' },
      { file: 'src/auth.ts', needle: 'signToken(user.id)' },
      { file: 'src/token.ts', needle: 'export function verifyToken' },
      { file: 'src/api/routes.ts', needle: 'export async function handleLogin' },
    ],
  },
  // ── sample-repo: understand (Russian) ────────────────────────────────────
  {
    id: 'understand-ru-hinted-decode',
    fixture: 'sample-repo',
    task: 'объясни как decodeToken проверяет токен в src/token.ts',
    category: 'understand',
    language: 'ru',
    hint: 'hinted',
    tokenBudget: 16000,
    budgetBound: false,
    expectedPackMode: 'understand',
    expectedFiles: ['src/token.ts', 'src/auth.ts', 'tests/auth.test.ts'],
    requiredFiles: ['src/token.ts'],
    evidence: [
      { file: 'src/token.ts', needle: 'export function decodeToken' },
      { file: 'src/token.ts', needle: "const payload = token.slice(4).split('.')" },
      { file: 'tests/auth.test.ts', needle: 'decodeToken' },
    ],
  },
  {
    id: 'understand-ru-natural-auth',
    fixture: 'sample-repo',
    task: 'как устроена аутентификация пользователя и выдача токена',
    category: 'understand',
    language: 'ru',
    hint: 'natural',
    tokenBudget: 16000,
    budgetBound: false,
    expectedPackMode: 'understand',
    expectedFiles: ['src/auth.ts', 'src/token.ts', 'src/api/routes.ts', 'tests/auth.test.ts'],
    requiredFiles: ['src/auth.ts', 'src/token.ts'],
    evidence: [
      { file: 'src/auth.ts', needle: 'class AuthService' },
      { file: 'src/token.ts', needle: 'export function signToken' },
      { file: 'src/api/routes.ts', needle: 'export async function handleLogin' },
    ],
  },
  // ── sample-repo: edit/bugfix ─────────────────────────────────────────────
  {
    id: 'edit-en-hinted-token',
    fixture: 'sample-repo',
    task: 'fix the token signing bug in src/token.ts so signToken returns a prefixed digest',
    category: 'edit',
    language: 'en',
    hint: 'hinted',
    tokenBudget: 16000,
    budgetBound: false,
    expectedPackMode: 'edit',
    expectedFiles: ['src/token.ts', 'tests/auth.test.ts', 'src/auth.ts'],
    requiredFiles: ['src/token.ts'],
    evidence: [
      { file: 'src/token.ts', needle: 'export function signToken' },
      { file: 'src/token.ts', needle: 'function createDigest' },
      { file: 'tests/auth.test.ts', needle: 'round-trips a signed token' },
    ],
  },
  {
    id: 'edit-en-natural-expiry',
    fixture: 'sample-repo',
    task: 'fix token expiry decoding when the payload has no expiry',
    category: 'bugfix',
    language: 'en',
    hint: 'natural',
    tokenBudget: 16000,
    budgetBound: false,
    expectedPackMode: 'edit',
    expectedFiles: ['src/token.ts', 'tests/auth.test.ts', 'src/auth.ts'],
    requiredFiles: ['src/token.ts'],
    evidence: [
      { file: 'src/token.ts', needle: 'export function decodeToken' },
      { file: 'src/token.ts', needle: 'Number(payload[1])' },
      { file: 'tests/auth.test.ts', needle: 'decodeToken(token)?.sub' },
    ],
  },
  {
    id: 'edit-ru-hinted-email',
    fixture: 'sample-repo',
    task: 'fix форматирование email в src/utils/format.ts (trim и lower case)',
    category: 'edit',
    language: 'ru',
    hint: 'hinted',
    tokenBudget: 16000,
    budgetBound: false,
    expectedPackMode: 'edit',
    expectedFiles: ['src/utils/format.ts', 'src/auth.ts', 'tests/auth.test.ts'],
    requiredFiles: ['src/utils/format.ts'],
    evidence: [
      { file: 'src/utils/format.ts', needle: 'export function formatEmail' },
      { file: 'src/utils/format.ts', needle: 'email.trim().toLowerCase()' },
      { file: 'tests/auth.test.ts', needle: 'normalizes email casing' },
    ],
  },
  {
    id: 'edit-ru-natural-expiry',
    fixture: 'sample-repo',
    task: 'fix проверку срока действия токена — verifyToken возвращает неверный результат',
    category: 'edit',
    language: 'ru',
    hint: 'natural',
    tokenBudget: 16000,
    budgetBound: false,
    expectedPackMode: 'edit',
    expectedFiles: ['src/token.ts', 'src/auth.ts', 'tests/auth.test.ts'],
    requiredFiles: ['src/token.ts'],
    evidence: [
      { file: 'src/token.ts', needle: 'export function verifyToken' },
      { file: 'src/token.ts', needle: 'function isValidDigest' },
      { file: 'src/auth.ts', needle: 'export const verify' },
    ],
  },
  // ── sample-repo: tight budgets (force truncation) ─────────────────────────
  {
    id: 'edit-en-tight-budget-token',
    fixture: 'sample-repo',
    task: 'fix the token signing bug in src/token.ts',
    category: 'edit',
    language: 'en',
    hint: 'hinted',
    // Was 2000. Every selected file now fits in that, so it forced nothing.
    tokenBudget: 1300,
    budgetBound: true,
    expectedPackMode: 'edit',
    expectedFiles: ['src/token.ts', 'tests/auth.test.ts'],
    requiredFiles: ['src/token.ts'],
    evidence: [
      { file: 'src/token.ts', needle: 'export function signToken' },
      { file: 'src/token.ts', needle: 'function createDigest' },
      { file: 'src/token.ts', needle: 'return `tok_${value}.${4_102_444_800}`' },
    ],
  },
  {
    id: 'understand-en-tight-budget-auth',
    fixture: 'sample-repo',
    task: 'explain how user authentication verifies and decodes tokens',
    category: 'understand',
    language: 'en',
    hint: 'natural',
    tokenBudget: 2000,
    budgetBound: true,
    expectedPackMode: 'understand',
    expectedFiles: ['src/auth.ts', 'src/token.ts', 'src/api/routes.ts'],
    requiredFiles: ['src/auth.ts', 'src/token.ts'],
    evidence: [
      { file: 'src/auth.ts', needle: 'class AuthService' },
      { file: 'src/auth.ts', needle: 'signToken(user.id)' },
      { file: 'src/token.ts', needle: 'export function verifyToken' },
    ],
  },
  // ── sample-repo: create mode ──────────────────────────────────────────────
  {
    id: 'create-en-session',
    fixture: 'sample-repo',
    task: 'create a new session token helper in src/session.ts with revokeToken',
    category: 'create',
    language: 'en',
    hint: 'n/a',
    tokenBudget: 3000,
    budgetBound: false,
    expectedPackMode: 'create',
    files: ['src/session.ts'],
    expectedFiles: ['src/session.ts'],
    requiredFiles: ['src/session.ts'],
    evidence: [],
  },
  // ── ticket-gate: Laravel-like PHP fixture ───────────────────────────────────
  {
    id: 'ticket-understand-en',
    fixture: 'ticket-gate',
    task: 'explain how TicketController gates access to ticket contact details',
    category: 'understand',
    language: 'en',
    hint: 'natural',
    tokenBudget: 16000,
    budgetBound: false,
    expectedPackMode: 'understand',
    expectedFiles: [
      'app/Http/Controllers/TicketController.php',
      'app/Models/User.php',
      'tests/Feature/TicketContactGateTest.php',
    ],
    requiredFiles: ['app/Http/Controllers/TicketController.php', 'app/Models/User.php'],
    evidence: [
      {
        file: 'app/Http/Controllers/TicketController.php',
        needle: 'public function userHasTicketAccess',
      },
      { file: 'app/Http/Controllers/TicketController.php', needle: "return 'admin';" },
      { file: 'app/Http/Controllers/TicketController.php', needle: 'public function maskContact' },
      { file: 'app/Models/User.php', needle: 'public function isPaid' },
    ],
  },
  {
    id: 'ticket-edit-en-admin-reason',
    fixture: 'ticket-gate',
    task: 'add an access_source admin branch to TicketController',
    category: 'edit',
    language: 'en',
    hint: 'natural',
    tokenBudget: 16000,
    budgetBound: false,
    expectedPackMode: 'edit',
    expectedFiles: [
      'app/Http/Controllers/TicketController.php',
      'app/Models/User.php',
      'tests/Feature/TicketContactGateTest.php',
    ],
    requiredFiles: [
      'app/Http/Controllers/TicketController.php',
      'tests/Feature/TicketContactGateTest.php',
    ],
    evidence: [
      {
        file: 'app/Http/Controllers/TicketController.php',
        needle: 'public function accessSource',
      },
      { file: 'app/Models/User.php', needle: 'public function isAdmin' },
      {
        file: 'tests/Feature/TicketContactGateTest.php',
        needle: 'testAdminOpensTicketContactsWithAdminReason',
      },
    ],
  },
  {
    id: 'ticket-edit-ru-subscription',
    fixture: 'ticket-gate',
    task: 'fix доступ к контактам тикетов для пользователей без подписки в TicketController',
    category: 'edit',
    language: 'ru',
    hint: 'natural',
    tokenBudget: 16000,
    budgetBound: false,
    expectedPackMode: 'edit',
    expectedFiles: [
      'app/Http/Controllers/TicketController.php',
      'app/Models/User.php',
      'tests/Feature/TicketContactGateTest.php',
    ],
    requiredFiles: ['app/Http/Controllers/TicketController.php'],
    evidence: [
      { file: 'app/Models/User.php', needle: 'public function isPaid' },
      {
        file: 'app/Http/Controllers/TicketController.php',
        needle: 'public function userHasTicketAccess',
      },
      { file: 'app/Http/Controllers/TicketController.php', needle: 'maskContact' },
    ],
  },
  {
    id: 'ticket-edit-tight-budget',
    fixture: 'ticket-gate',
    task: 'fix TicketController access check for admin users',
    category: 'edit',
    language: 'en',
    hint: 'natural',
    tokenBudget: 900,
    budgetBound: true,
    expectedPackMode: 'edit',
    expectedFiles: ['app/Http/Controllers/TicketController.php', 'app/Models/User.php'],
    requiredFiles: ['app/Http/Controllers/TicketController.php'],
    evidence: [
      {
        file: 'app/Http/Controllers/TicketController.php',
        needle: 'public function accessSource',
      },
      { file: 'app/Models/User.php', needle: 'public function isAdmin' },
    ],
  },
];
