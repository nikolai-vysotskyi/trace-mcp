import { signToken } from '../token';

export function consumer14(userId: string): string {
  return signToken(userId);
}
