export function signToken(userId: string): string {
  return `tok_${userId}`;
}

export function verifyToken(token: string): boolean {
  return token.startsWith('tok_');
}
