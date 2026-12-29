/** Programmatic API for the headless one-shot pack -> verify_patch runner. */
export * from './types.js';
export {
  DEFAULT_API_KEY_ENV_ORDER,
  DEFAULT_ONESHOT_BASE_URL,
  DEFAULT_ONESHOT_EFFORT,
  DEFAULT_ONESHOT_MODEL,
  DEFAULT_ONESHOT_TIMEOUT_MS,
  emptyOneshotFailure,
  formatOneshotHuman,
  resolveOneshotEffort,
  resolveOneshotTimeoutMs,
  runOneshot,
} from './runner.js';
export {
  MAX_RESPONSE_CHARS,
  canonicalPatchHash,
  extractJsonObject,
  findTruncatedFileRewrites,
  parsePatchResponse,
  stripCodeFences,
  validatePatchShape,
} from './parse.js';
export {
  ONESHOT_ANSWER_SYSTEM_PROMPT,
  ONESHOT_QUALITY_BAR,
  ONESHOT_RESEARCH_FIRST,
  ONESHOT_SYSTEM_PROMPT,
  MAX_FEEDBACK_CHARS,
  buildOneshotSystemPrompt,
  buildUserMessage,
  compactVerifyFeedback,
  formatPackForModel,
  shouldIncludeQualityBar,
  type FormatPackForModelOptions,
  type VerifyFeedbackOptions,
} from './prompt.js';
export {
  OneshotHttpTimeoutError,
  httpPost,
  type OneshotHttpPostRequest,
  type OneshotHttpPostResponse,
} from './transport.js';
export {
  DEFAULT_ONESHOT_FILE_CONCURRENCY,
  DEFAULT_SPLIT_FILE_MAX_CHARS,
  MAX_ONESHOT_FILE_CONCURRENCY,
  MAX_SPLIT_CONTRACT_CHARS,
  MAX_SPLIT_FILE_PARTS,
  MAX_SPLIT_PLAN_FILES,
  MIN_ONESHOT_FILE_CONCURRENCY,
  ONESHOT_SPLIT_FILE_SYSTEM_PROMPT,
  ONESHOT_SPLIT_PLANNER_SYSTEM_PROMPT,
  buildSplitFileSystemPrompt,
  buildSplitFileUserMessage,
  buildSplitPlannerUserMessage,
  generateSplitFiles,
  isMultiFileCreatePack,
  isTimeoutOrGatewayError,
  parseSplitPlan,
  resolveOneshotFileConcurrency,
  type SplitFilePlan,
  type SplitFilePromptOptions,
  type SplitGenerationFailure,
  type SplitGenerationOptions,
  type SplitGenerationResult,
  type SplitGenerationSuccess,
  type SplitPlan,
} from './split.js';
export { accumulateUsage, createOneshotTokens } from './usage.js';
export {
  OneshotModelError,
  ONESHOT_SESSION_ID_ENV,
  checkOneshotOutboundConsent,
  consentProviderForBaseUrl,
  ensureOneshotOutboundConsent,
  isOpencodeBaseUrl,
  requestChatCompletion,
  resolveOneshotSessionId,
  traceMcpUserAgent,
} from './client.js';
export {
  discoverOpencodeApiKey,
  opencodeCredentialDbCandidates,
} from './credentials.js';
