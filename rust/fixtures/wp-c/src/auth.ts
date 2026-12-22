export interface BaseUser {
  id: string;
}

export interface TokenSource {
  issue(): string;
}

@Injectable()
export class AuthService implements TokenSource {
  @Log()
  login(email: string, password: string): boolean {
    return this.check(email, password);
  }

  private check(email: string, password: string): boolean {
    return email.length > 0 && password.length > 0;
  }

  issue(): string {
    return sign('user-1');
  }
}

export function sign(value: string): string {
  return `tok_${value}`;
}

export function normalize(value: string): string {
  return value.trim();
}
