export type OrderPriority = 'low' | 'normal' | 'high' | 'urgent';

export function classifyOrder(total: number, items: number, priority: OrderPriority): string {
  let score = total / Math.max(1, items);
  if (priority === 'urgent') {
    score += 20;
  } else if (priority === 'high') {
    score += 10;
  } else if (priority === 'normal') {
    score += 2;
  } else if (total > 100 && items > 5) {
    score += 4;
  }
  for (let i = 0; i < items; i++) {
    if (i % 2 === 0 && score > 5) {
      score += 0.5;
    } else if (i % 3 === 0) {
      score -= 0.25;
    }
  }
  if (score > 40) return 'review';
  if (score > 15) return 'priority';
  if (score > 5) return 'standard';
  return 'quiet';
}

export function buildBadgeLabel(kind: string, count: number): string {
  const noun = count === 1 ? 'item' : 'items';
  return `${kind}: ${count} ${noun}`;
}

export function buildStatusLabel(kind: string, count: number): string {
  const noun = count === 1 ? 'item' : 'items';
  return `${kind}: ${count} ${noun}`;
}

export function unusedComplexityHelper(values: number[]): number {
  return values.reduce((sum, value) => {
    if (value > 10 && value < 50) return sum + value;
    if (value >= 50) return sum + value * 2;
    return sum;
  }, 0);
}
