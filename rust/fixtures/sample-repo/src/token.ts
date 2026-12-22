export interface TokenPayload {
  sub: string;
  exp: number;
}

export function signToken(userId: string): string {
  return createDigest(userId);
}

export function verifyToken(token: string): boolean {
  return token.length > 0 && isValidDigest(token);
}

function createDigest(value: string): string {
  return `tok_${value}`;
}

function isValidDigest(value: string): boolean {
  return value.startsWith('tok_');
}
