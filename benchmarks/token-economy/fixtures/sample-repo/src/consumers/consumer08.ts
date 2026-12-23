import { signToken } from '../token';

export function consumer08(userId: string): string {
  return signToken(userId);
}
