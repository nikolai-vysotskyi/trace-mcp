import { Controller, MessagePattern, EventPattern } from '@nestjs/microservices';

@Controller('orders')
export class OrdersController {
  @MessagePattern('order.create')
  createOrder() {
    return 'created';
  }

  @MessagePattern({ cmd: 'order.cancel' })
  cancelOrder() {
    return 'cancelled';
  }

  @EventPattern('order.paid')
  onPaid() {
    return 'paid';
  }
}
