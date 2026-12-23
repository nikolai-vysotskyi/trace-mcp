import { signToken } from '../token';

export function consumer30(userId: string): string {
  return signToken(userId);
}
