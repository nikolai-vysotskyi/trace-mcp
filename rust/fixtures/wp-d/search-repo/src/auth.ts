// API_FALLBACK_MARKER: auth docs live beside the service.
import { signToken } from './token';

export interface TokenSource {
  issue(userId: string): string;
}

export interface User {
  id: string;
  email: string;
}

@Injectable()
export class AuthService implements TokenSource {
  private attempts = new Map<string, number>();

  @Log()
  async login(email: string, password: string): Promise<User | null> {
    const normalized = formatEmail(email);
    if (!this.checkPassword(password)) {
      return null;
    }
    return { id: normalized, email };
  }

  @Log()
  issue(userId: string): string {
    return signToken(userId);
  }

  private checkPassword(password: string): boolean {
    return password.length >= 8;
  }
}

export function formatEmail(email: string): string {
  return email.trim().toLowerCase();
}

export function createAuthService(): AuthService {
  return new AuthService();
}
