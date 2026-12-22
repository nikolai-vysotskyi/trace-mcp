import { OrderService } from './orders';

export function handleCheckout(service: OrderService, orderId: string): number {
  return service.checkout(orderId);
}
