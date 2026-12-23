import { signToken } from '../token';

export function consumer25(userId: string): string {
  return signToken(userId);
}
