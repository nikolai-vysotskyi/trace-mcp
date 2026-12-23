import { AuthService, normalizeEmail } from '../auth';
import { signToken, verifyToken } from '../token';
import { formatEmail } from '../utils/format';
import { classifyOrder } from '../quality/complexity';
import { buildGraphSummary } from '../analysis/graph';

const authService = new AuthService();

export async function handleLogin(email: string, password: string): Promise<string | null> {
  const normalized = formatEmail(email);
  const user = await authService.login(normalized, password);
  return user ? signToken(user.email) : null;
}

export function handleMe(token: string): { ok: boolean; email: string } {
  const ok = verifyToken(token);
  return { ok, email: ok ? normalizeEmail('member@example.com') : '' };
}

export function handleSummary(email: string, total: number, items: number): string[] {
  return [...buildGraphSummary(email), classifyOrder(total, items, 'urgent')];
}
