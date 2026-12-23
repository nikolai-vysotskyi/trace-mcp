import { signToken } from '../token';

export function consumer03(userId: string): string {
  return signToken(userId);
}
