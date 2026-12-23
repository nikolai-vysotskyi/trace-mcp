import { Button } from './ui/Button';
import { formatEmail } from './utils/format';
import { signToken, verifyToken } from './token';

export interface User {
  id: UserId;
  email: string;
  role: Role;
}

export type UserId = string;

export enum Role {
  Admin = 'admin',
  Member = 'member',
}

export const MAX_ATTEMPTS = 5;

/**
 * Authentication service used by the API routes.
 */
export class AuthService implements TokenSource {
  private attempts = new Map<string, number>();

  async login(email: string, password: string): Promise<User | null> {
    const normalized = formatEmail(email);
    const user = await this.findUser(normalized);
    if (!user || !this.checkPassword(user, password)) {
      return null;
    }
    const token = signToken(user.id);
    return { ...user, token };
  }

  logout(userId: UserId): void {
    this.clearSession(userId);
  }

  private async findUser(email: string): Promise<User | null> {
    return this.users.get(email) ?? null;
  }

  private checkPassword(user: User, password: string): boolean {
    return password.length >= 8 && user.email.length > 0;
  }

  private clearSession(userId: UserId): void {
    this.attempts.delete(userId);
  }
}

export function normalizeEmail(email: string): string {
  return formatEmail(email);
}

export const verify = (token: string): boolean => verifyToken(token);

export default function createAuthService(): AuthService {
  return new AuthService();
}
