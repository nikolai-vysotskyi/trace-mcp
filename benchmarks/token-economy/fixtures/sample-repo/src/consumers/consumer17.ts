import { signToken } from '../token';

export function consumer17(userId: string): string {
  return signToken(userId);
}
