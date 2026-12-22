import { createUser, UserEntity } from '../domain/user';

export function loadUser(email: string): UserEntity {
  return createUser(email);
}
