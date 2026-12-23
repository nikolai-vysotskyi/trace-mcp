import { signToken } from '../token';

export function consumer07(userId: string): string {
  return signToken(userId);
}
