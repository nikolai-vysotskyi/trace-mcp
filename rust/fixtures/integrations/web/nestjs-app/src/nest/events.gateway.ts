import { WebSocketGateway, SubscribeMessage, WebSocketServer } from '@nestjs/websockets';

@WebSocketGateway({ namespace: 'events', cors: true })
export class EventsGateway {
  @WebSocketServer()
  server: any;

  @SubscribeMessage('ping')
  handlePing() {
    return 'pong';
  }

  @SubscribeMessage('join')
  handleJoin() {
    return 'joined';
  }
}
