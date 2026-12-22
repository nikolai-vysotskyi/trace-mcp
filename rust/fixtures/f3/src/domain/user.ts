import { BaseEntity, Entity, normalizeId } from './entity';

export class UserEntity extends BaseEntity implements Entity {
  constructor(public email: string) {
    super();
  }

  greet(): string {
    return normalizeId(this.email);
  }
}

export function createUser(email: string): UserEntity {
  if (!email) {
    return new UserEntity('unknown');
  }
  return new UserEntity(email);
}
