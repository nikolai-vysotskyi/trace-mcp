import { AuthService } from './auth';

describe('AuthService', () => {
  it('logs in with a valid password', () => {
    const service = new AuthService();
    const token = service.login('user@example.com', 'password123');
    expect(token).toBeDefined();
  });
});
