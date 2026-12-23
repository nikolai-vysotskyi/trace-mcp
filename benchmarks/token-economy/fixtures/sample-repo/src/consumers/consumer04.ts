import { signToken } from '../token';

export function consumer04(userId: string): string {
  return signToken(userId);
}
