export interface TokenPayload {
  sub: string;
  exp: number;
}

export interface TokenSource {
  login(email: string, password: string): Promise<{ token: string } | null>;
}

export function signToken(userId: string): string {
  return createDigest(userId);
}

export function verifyToken(token: string): boolean {
  return token.length > 0 && isValidDigest(token);
}

export function decodeToken(token: string): TokenPayload | null {
  if (!verifyToken(token)) return null;
  const payload = token.slice(4).split('.');
  if (payload.length !== 2) return null;
  return { sub: payload[0], exp: Number(payload[1]) };
}

function createDigest(value: string): string {
  return `tok_${value}.${4_102_444_800}`;
}

function isValidDigest(value: string): boolean {
  return value.startsWith('tok_');
}
