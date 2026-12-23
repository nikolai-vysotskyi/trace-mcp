import { signToken } from '../token';

export function consumer29(userId: string): string {
  return signToken(userId);
}
