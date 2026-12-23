import { signToken } from '../token';

export function consumer12(userId: string): string {
  return signToken(userId);
}
