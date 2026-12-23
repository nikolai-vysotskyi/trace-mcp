import { signToken } from '../token';

export function consumer23(userId: string): string {
  return signToken(userId);
}
