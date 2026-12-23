import { signToken } from '../token';

export function consumer20(userId: string): string {
  return signToken(userId);
}
