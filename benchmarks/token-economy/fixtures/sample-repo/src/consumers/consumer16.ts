import { signToken } from '../token';

export function consumer16(userId: string): string {
  return signToken(userId);
}
