import { signToken } from '../token';

export function consumer13(userId: string): string {
  return signToken(userId);
}
