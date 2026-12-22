import { loadUser } from '../infrastructure/repo';

export function badImport(email: string): string {
  return loadUser(email).email;
}
