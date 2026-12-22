/**
 * Structured context assembly for AI tools.
 * Groups items by role (primary, dependencies, callers, type context)
 * and allocates token budget proportionally or by priority.
 */
import { type AssembledItem, assembleContext, type ContextItem } from './assembly.js';

interface StructuredContextRequest {
  primary: ContextItem[];
  dependencies: ContextItem[];
  callers: ContextItem[];
  typeContext: ContextItem[];
  totalBudget: number;
  budgetWeights?: { primary: number; dependencies: number; callers: number; typeContext: number };
  /**
   * 'weighted' (default, backward compatible) splits the budget by category
   * weights, so a category can be truncated even while another category leaves
   * budget unused.
   *
   * 'priority' spends the budget sequentially — primary first, then
   * dependencies, callers, type context — so requested symbol bodies are
   * guaranteed first call on the budget and low-value dependents only receive
   * what remains. This is the review/PR-context packing policy.
   */
  allocation?: 'weighted' | 'priority';
  /** Prefer full bodies before signature/omission fallbacks (default true in priority mode). */
  fullFirst?: boolean;
}

interface StructuredContextResult {
  primary: AssembledItem[];
  dependencies: AssembledItem[];
  callers: AssembledItem[];
  typeContext: AssembledItem[];
  totalTokens: number;
  truncated: boolean;
}

const DEFAULT_WEIGHTS = { primary: 0.4, dependencies: 0.3, callers: 0.2, typeContext: 0.1 };

export function assembleStructuredContext(
  request: StructuredContextRequest,
): StructuredContextResult {
  if (request.allocation === 'priority') {
    return assembleByPriority(request);
  }
  return assembleByWeights(request);
}

function assembleByPriority(request: StructuredContextRequest): StructuredContextResult {
  const fullFirst = request.fullFirst ?? true;
  let remaining = Math.max(0, request.totalBudget);
  let totalTokens = 0;
  let truncated = false;

  const take = (items: ContextItem[]): AssembledItem[] => {
    const result = assembleContext(items, remaining, { fullFirst });
    remaining -= result.totalTokens;
    totalTokens += result.totalTokens;
    truncated = truncated || result.truncated;
    return result.items;
  };

  const primary = take(request.primary);
  const dependencies = take(request.dependencies);
  const callers = take(request.callers);
  const typeContext = take(request.typeContext);

  return { primary, dependencies, callers, typeContext, totalTokens, truncated };
}

function assembleByWeights(request: StructuredContextRequest): StructuredContextResult {
  const weights = request.budgetWeights ?? DEFAULT_WEIGHTS;
  const budget = request.totalBudget;
  const fullFirst = request.fullFirst ?? false;

  // Redistribute budget from empty categories to non-empty ones proportionally
  type Category = 'primary' | 'dependencies' | 'callers' | 'typeContext';
  const categories: Category[] = ['primary', 'dependencies', 'callers', 'typeContext'];
  const itemCounts: Record<Category, number> = {
    primary: request.primary.length,
    dependencies: request.dependencies.length,
    callers: request.callers.length,
    typeContext: request.typeContext.length,
  };

  let surplusWeight = 0;
  let activeWeight = 0;
  for (const cat of categories) {
    if (itemCounts[cat] === 0) {
      surplusWeight += weights[cat];
    } else {
      activeWeight += weights[cat];
    }
  }

  const effectiveWeights: Record<Category, number> = {
    primary: 0,
    dependencies: 0,
    callers: 0,
    typeContext: 0,
  };
  for (const cat of categories) {
    if (itemCounts[cat] === 0) {
      effectiveWeights[cat] = 0;
    } else if (activeWeight > 0) {
      // Original weight + proportional share of surplus
      effectiveWeights[cat] = weights[cat] + surplusWeight * (weights[cat] / activeWeight);
    }
  }

  const primaryResult = assembleContext(
    request.primary,
    Math.floor(budget * effectiveWeights.primary),
    {
      fullFirst,
    },
  );
  const depsResult = assembleContext(
    request.dependencies,
    Math.floor(budget * effectiveWeights.dependencies),
    { fullFirst },
  );
  const callersResult = assembleContext(
    request.callers,
    Math.floor(budget * effectiveWeights.callers),
    { fullFirst },
  );
  const typeResult = assembleContext(
    request.typeContext,
    Math.floor(budget * effectiveWeights.typeContext),
    { fullFirst },
  );

  return {
    primary: primaryResult.items,
    dependencies: depsResult.items,
    callers: callersResult.items,
    typeContext: typeResult.items,
    totalTokens:
      primaryResult.totalTokens +
      depsResult.totalTokens +
      callersResult.totalTokens +
      typeResult.totalTokens,
    truncated:
      primaryResult.truncated ||
      depsResult.truncated ||
      callersResult.truncated ||
      typeResult.truncated,
  };
}

/**
 * Render structured context into a flat string for LLM prompts.
 */
export function renderStructuredContext(result: StructuredContextResult): string {
  const sections: string[] = [];

  if (result.primary.length > 0) {
    sections.push(`=== Primary Symbol ===\n${result.primary.map((i) => i.content).join('\n\n')}`);
  }
  if (result.dependencies.length > 0) {
    sections.push(
      `=== Dependencies ===\n${result.dependencies.map((i) => i.content).join('\n\n')}`,
    );
  }
  if (result.callers.length > 0) {
    sections.push(`=== Callers ===\n${result.callers.map((i) => i.content).join('\n\n')}`);
  }
  if (result.typeContext.length > 0) {
    sections.push(
      `=== Type Hierarchy ===\n${result.typeContext.map((i) => i.content).join('\n\n')}`,
    );
  }

  return sections.join('\n\n');
}
