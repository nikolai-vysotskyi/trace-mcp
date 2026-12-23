import { signToken } from '../token';

export function consumer02(userId: string): string {
  return signToken(userId);
}
