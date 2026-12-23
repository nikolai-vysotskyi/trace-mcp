import { signToken } from '../token';

export function consumer27(userId: string): string {
  return signToken(userId);
}
