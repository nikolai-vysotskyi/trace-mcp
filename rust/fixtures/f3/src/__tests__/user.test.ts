import { createUser } from '../domain/user';

export function runUserTest(): string {
  return createUser('a@b.c').email;
}
