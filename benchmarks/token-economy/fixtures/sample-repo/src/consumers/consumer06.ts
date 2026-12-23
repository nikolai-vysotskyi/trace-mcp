import { signToken } from '../token';

export function consumer06(userId: string): string {
  return signToken(userId);
}
