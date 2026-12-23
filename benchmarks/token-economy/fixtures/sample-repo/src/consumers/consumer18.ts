import { signToken } from '../token';

export function consumer18(userId: string): string {
  return signToken(userId);
}
