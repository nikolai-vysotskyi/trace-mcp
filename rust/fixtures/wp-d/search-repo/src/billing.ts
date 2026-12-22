import { User } from './auth';

export class BaseService {
  protected log(message: string): void {
    void message;
  }
}

export class BillingService extends BaseService {
  constructor(private readonly users: User | null) {
    super();
  }

  charge(amount: number): boolean {
    return amount > 0 && this.users !== null;
  }
}

export function formatAmount(amount: number): string {
  return `$${amount.toFixed(2)}`;
}
