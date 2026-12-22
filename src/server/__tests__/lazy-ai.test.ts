import { describe, expect, it, vi } from 'vitest';
import type { TraceMcpConfig } from '../../config.js';

const embeddingCalls = { count: 0 };

vi.mock('../../ai/index.js', () => {
  return {
    createAIProvider: () => ({
      async isAvailable() {
        return true;
      },
      embedding() {
        embeddingCalls.count++;
        // Mirrors OllamaProvider.embedding(): a new stateful service per call,
        // with dimensions discovered by probeDimensions() on that instance.
        const service = {
          current: 768,
          async embed() {
            return [];
          },
          async embedBatch() {
            return [];
          },
          dimensions() {
            return service.current;
          },
          modelName() {
            return 'probed-model';
          },
          providerName() {
            return 'ollama';
          },
          async probeDimensions() {
            service.current = 1024;
            return 1024;
          },
        };
        return service;
      },
      inference() {
        return {
          async generate() {
            return '';
          },
        };
      },
      fastInference() {
        return {
          async generate() {
            return '';
          },
          isFallback: false,
        };
      },
    }),
  };
});

describe('createLazyAI', () => {
  it('memoizes one inner embedding service across probe, embed and sync metadata', async () => {
    const { createLazyAI } = await import('../lazy-ai.js');
    const config = {
      ai: { enabled: true, provider: 'ollama' },
    } as unknown as TraceMcpConfig;

    const ai = createLazyAI(config);
    const embedding = ai.provider.embedding();
    expect(ai.provider.embedding()).toBe(embedding);

    expect(await embedding.probeDimensions?.()).toBe(1024);
    await embedding.embedBatch(['hello']);
    expect(embedding.dimensions()).toBe(1024);
    expect(embedding.modelName()).toBe('probed-model');
    expect(embedding.providerName?.()).toBe('ollama');
    expect(embeddingCalls.count).toBe(1);
  });
});
