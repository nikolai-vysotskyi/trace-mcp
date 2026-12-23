export function add(a, b) {
  return a + b;
}

export const double = (x) => add(x, x);

export function sumAll(values) {
  return values.reduce((acc, value) => add(acc, value), 0);
}
