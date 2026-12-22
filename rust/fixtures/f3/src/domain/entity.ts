export interface Entity {
  id: string;
}

export class BaseEntity implements Entity {
  id = '';
}

export function normalizeId(id: string): string {
  return id.trim();
}

export function unusedHelper(value: string): string {
  return value;
}
