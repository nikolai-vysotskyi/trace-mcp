import { helperA } from './cycle-a';

export function helperB(depth: number): number {
  if (depth <= 0) return 1;
  return helperA(depth - 1) + 2;
}
