import { signToken } from '../token';

export function consumer10(userId: string): string {
  return signToken(userId);
}
