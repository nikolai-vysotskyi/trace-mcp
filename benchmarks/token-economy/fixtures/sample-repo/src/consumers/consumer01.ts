import { signToken } from '../token';

export function consumer01(userId: string): string {
  return signToken(userId);
}
