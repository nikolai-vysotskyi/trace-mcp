import { Hono } from 'hono';

const app = new Hono();
app.use('/api/*', auth());
