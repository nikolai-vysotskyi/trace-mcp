import { signToken } from '../token';

export function consumer09(userId: string): string {
  return signToken(userId);
}
