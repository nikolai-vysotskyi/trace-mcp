import { signToken } from '../token';

export function consumer22(userId: string): string {
  return signToken(userId);
}
