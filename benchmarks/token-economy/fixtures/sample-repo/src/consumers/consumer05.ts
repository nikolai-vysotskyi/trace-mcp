import { signToken } from '../token';

export function consumer05(userId: string): string {
  return signToken(userId);
}
