import { AuthService } from './auth';

export function startSession(auth: AuthService, email: string, password: string): string | null {
  return auth.login(email, password);
}
