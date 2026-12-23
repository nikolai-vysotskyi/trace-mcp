import { signToken } from '../token';

export function consumer24(userId: string): string {
  return signToken(userId);
}
