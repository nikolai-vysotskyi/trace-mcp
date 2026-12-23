import { signToken } from '../token';

export function consumer26(userId: string): string {
  return signToken(userId);
}
