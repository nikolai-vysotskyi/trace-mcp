import { signToken } from '../token';

export function consumer11(userId: string): string {
  return signToken(userId);
}
