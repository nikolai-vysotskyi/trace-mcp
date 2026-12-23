import { describe, expect, it } from 'vitest';
import { normalizeEmail } from '../src/auth';
import { decodeToken, signToken, verifyToken } from '../src/token';

describe('token helpers', () => {
  it('normalizes email casing', () => {
    expect(normalizeEmail('Member@Example.COM')).toBe('member@example.com');
  });

  it('round-trips a signed token', () => {
    const token = signToken('member-1');
    expect(verifyToken(token)).toBe(true);
    expect(decodeToken(token)?.sub).toBe('member-1');
  });
});
