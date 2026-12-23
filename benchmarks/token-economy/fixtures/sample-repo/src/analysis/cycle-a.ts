import { helperB } from './cycle-b';

export function helperA(depth: number): number {
  if (depth <= 0) return 0;
  return helperB(depth - 1) + 1;
}

export function entryA(): number {
  return helperA(3);
}
