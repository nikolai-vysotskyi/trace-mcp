import Fastify from 'fastify';

const fastify = Fastify();
fastify.get('/ping', async () => 'pong');
fastify.route({ method: 'PUT', url: '/items/:id', handler: update });
fastify.addHook('onRequest', hook);
fastify.register(plugin);
