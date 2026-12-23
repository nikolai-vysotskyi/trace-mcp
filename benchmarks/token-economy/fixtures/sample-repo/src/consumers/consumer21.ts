import { signToken } from '../token';

export function consumer21(userId: string): string {
  return signToken(userId);
}
