import { signToken } from '../token';

export function consumer15(userId: string): string {
  return signToken(userId);
}
