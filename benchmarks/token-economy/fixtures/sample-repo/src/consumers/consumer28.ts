import { signToken } from '../token';

export function consumer28(userId: string): string {
  return signToken(userId);
}
