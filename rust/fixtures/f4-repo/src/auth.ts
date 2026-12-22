import { signToken } from './token';
import { formatEmail } from './utils/format';

export class AuthService {
  private attempts = new Map<string, number>();

  async login(email: string, password: string): Promise<string | null> {
    const normalized = formatEmail(email);
    if (!normalized || !this.checkPassword(password)) {
      return null;
    }
    return signToken(normalized);
  }

  logout(userId: string): void {
    this.clearSession(userId);
  }

  private checkPassword(password: string): boolean {
    return password.length >= 8;
  }

  private clearSession(userId: string): void {
    this.attempts.delete(userId);
  }
}

export function normalizeEmail(email: string): string {
  return formatEmail(email);
}
