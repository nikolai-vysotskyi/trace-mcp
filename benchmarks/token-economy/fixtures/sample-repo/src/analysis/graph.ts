import { AuthService, normalizeEmail } from '../auth';
import { decodeToken, signToken, verifyToken } from '../token';
import { classifyOrder } from '../quality/complexity';

export function buildGraphSummary(email: string): string[] {
  const service = new AuthService();
  const normalized = normalizeEmail(email);
  const token = signToken(normalized);
  const valid = verifyToken(token);
  const decoded = decodeToken(token);
  return [service.constructor.name, normalized, valid ? 'valid' : 'invalid', decoded?.sub ?? ''];
}

export function routePriority(email: string, total: number, items: number): string {
  const normalized = normalizeEmail(email);
  return classifyOrder(total + normalized.length, items, 'high');
}
