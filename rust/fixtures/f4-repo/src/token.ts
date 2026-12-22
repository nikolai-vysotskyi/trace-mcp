export function signToken(userId: string): string {
  return `signed:${userId}`;
}

export function verifyToken(token: string): boolean {
  return token.startsWith('signed:');
}
