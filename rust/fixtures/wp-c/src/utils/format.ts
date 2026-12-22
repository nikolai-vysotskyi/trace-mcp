export function formatMoney(cents: number): string {
  return `$${(cents / 100).toFixed(2)}`;
}

export function clamp(value: number, max: number): number {
  return value > max ? max : value;
}
