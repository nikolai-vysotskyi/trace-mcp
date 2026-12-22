/**
 * Lazy AI runtime for `createServer`.
 *
 * AI is disabled by default (`ai.enabled = false`), where the server used to
 * `import '../ai/index.js'` at top level anyway — pulling every provider
 * implementation (ONNX, OpenAI-compatible, Anthropic, Gemini, Vertex, ...)
 * plus the reranker onto every server-session boot. For the disabled case the
 * server now constructs `FallbackProvider` directly (from the tiny
 * `ai/fallback.js`) and this module is never loaded.
 *
 * When `ai.enabled` is true, `createLazyAI` starts one background dynamic
 * import of the provider factory and returns service facades whose async
 * methods await it. Sync metadata getters read the resolved service once it is
 * available and otherwise fall back to the configured values.
 *
 * Nothing in the disabled path changes; this module is only reached from
 * `const lazyAI = config.ai?.enabled ? createLazyAI(config) : null` in
 * server.ts.
 */
import type {
  AIProvider,
  EmbeddingService,
  EmbeddingTask,
  GenerateResult,
  InferenceService,
  RerankerService,
} from '../ai/interfaces.js';
import type { TraceMcpConfig } from '../config.js';

const FALLBACK_RERANK_ERROR = 'reranker unavailable (inference provider is fallback)';

export interface LazyAI {
  provider: AIProvider;
  /** Non-null when AI is enabled; falls back to throwing inside callers' try/catch like no reranker. */
  reranker: RerankerService;
}

export function createLazyAI(config: TraceMcpConfig): LazyAI {
  // Start the provider-module load immediately so it overlaps server setup and
  // the client handshake; the catch marks it handled until a consumer awaits.
  const ready: Promise<AIProvider> = import('../ai/index.js').then((mod) =>
    mod.createAIProvider(config),
  );
  ready.catch(() => {});

  let resolvedEmbedding: EmbeddingService | null = null;
  let resolvedInference: InferenceService | null = null;
  let resolvedFastInference: InferenceService | null = null;
  let resolvedReranker: RerankerService | null = null;

  const providerReady = ready;

  const configuredDimensions = config.ai?.embedding_dimensions ?? 0;
  const configuredModel = config.ai?.embedding_model ?? '';
  const configuredProvider = config.ai?.provider ?? 'unknown';

  // Memoize exactly ONE inner embedding service. Providers like Ollama return
  // a fresh stateful service per `embedding()` call (dimensions detected by
  // `probeDimensions` live on that instance), so probing a throwaway instance
  // made `dimensions()`/`modelName()` read a different one and could stamp the
  // wrong size / clear existing vectors. Every async method and sync metadata
  // getter must share this single instance.
  const embeddingReady: Promise<EmbeddingService> = providerReady.then((p) => {
    const service = p.embedding();
    resolvedEmbedding = service;
    return service;
  });
  embeddingReady.catch(() => {});

  const lazyEmbedding: EmbeddingService = {
    async embed(text: string, task?: EmbeddingTask, signal?: AbortSignal): Promise<number[]> {
      return (await embeddingReady).embed(text, task, signal);
    },
    async embedBatch(
      texts: string[],
      task?: EmbeddingTask,
      signal?: AbortSignal,
    ): Promise<number[][]> {
      return (await embeddingReady).embedBatch(texts, task, signal);
    },
    dimensions(): number {
      return resolvedEmbedding?.dimensions() ?? configuredDimensions;
    },
    modelName(): string {
      return resolvedEmbedding?.modelName() ?? configuredModel;
    },
    providerName(): string {
      return resolvedEmbedding?.providerName?.() ?? configuredProvider;
    },
    async probeDimensions(signal?: AbortSignal): Promise<number> {
      const embedding = await embeddingReady;
      const probe = embedding.probeDimensions?.bind(embedding);
      if (probe) return probe(signal);
      return embedding.dimensions();
    },
  };

  const createLazyInference = (mode: 'inference' | 'fast'): InferenceService => {
    let cached: InferenceService | null = null;
    const get = async (): Promise<InferenceService> => {
      const provider = await providerReady;
      if (cached) return cached;
      cached = mode === 'fast' ? provider.fastInference() : provider.inference();
      if (mode === 'fast') resolvedFastInference = cached;
      else resolvedInference = cached;
      return cached;
    };
    return {
      get isFallback(): boolean {
        const current = cached ?? (mode === 'fast' ? resolvedFastInference : resolvedInference);
        if (current) return current.isFallback === true;
        // Before the module resolves, respect an explicit capability disable;
        // credential/consent fallbacks are detected once the provider loads.
        return config.ai?.features?.[mode === 'fast' ? 'fast_inference' : 'inference'] === false;
      },
      async generate(prompt, options) {
        return (await get()).generate(prompt, options);
      },
      async generateDetailed(prompt, options): Promise<GenerateResult> {
        const inner = await get();
        if (inner.generateDetailed) return inner.generateDetailed(prompt, options);
        return { text: await inner.generate(prompt, options), finishReason: undefined };
      },
      async *generateStream(messages, options) {
        const inner = await get();
        if (!inner.generateStream) throw new Error('generateStream not supported');
        yield* inner.generateStream(messages, options);
      },
    };
  };

  const inference = createLazyInference('inference');
  const fastInference = createLazyInference('fast');

  const provider: AIProvider = {
    async isAvailable(): Promise<boolean> {
      return (await providerReady).isAvailable();
    },
    embedding(): EmbeddingService {
      // The single inner service is created by embeddingReady; metadata
      // getters above read that same instance once resolved.
      return lazyEmbedding;
    },
    inference(): InferenceService {
      return inference;
    },
    fastInference(): InferenceService {
      return fastInference;
    },
  };

  const reranker: RerankerService = {
    async rerank(query, documents, topK) {
      const realProvider = await providerReady;
      const realFast = realProvider.fastInference();
      // Previous server skipped constructing the reranker when the fast
      // inference service was the fallback. Callers wrap rerank in try/catch
      // and keep the pre-rerank order, which is exactly that skip path.
      if (realFast.isFallback) throw new Error(FALLBACK_RERANK_ERROR);
      if (!resolvedReranker) {
        const { LLMReranker } = await import('../ai/reranker.js');
        resolvedReranker = new LLMReranker(
          realFast,
          config.ai?.rerank_max_tokens,
          config.ai?.rerank_max_candidates,
        );
      }
      return resolvedReranker.rerank(query, documents, topK);
    },
  };

  return { provider, reranker };
}
