import { normalize, sign } from './auth';

export interface Order {
  id: string;
  total: number;
}

export function applyDiscount(total: number, percent: number): number {
  return total - (total * percent) / 100;
}

export class OrderService {
  private orders: Order[] = [];

  add(order: Order): Order {
    this.orders.push(order);
    return order;
  }

  checkout(orderId: string): number {
    const order = this.findOrder(orderId);
    const final = applyDiscount(order.total, 10);
    return final;
  }

  findOrder(orderId: string): Order {
    return this.orders.find((o) => o.id === orderId) ?? { id: orderId, total: 0 };
  }

  describe(orderId: string): string {
    const order = this.findOrder(orderId);
    return normalize(sign(order.id)) + order.total;
  }
}
