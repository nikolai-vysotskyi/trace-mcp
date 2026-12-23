import { signToken } from '../token';

export function consumer19(userId: string): string {
  return signToken(userId);
}
