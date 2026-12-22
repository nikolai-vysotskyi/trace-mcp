import { Hono } from 'hono';

const app = new Hono();

app.get('/hello', (c) => c.text('hi'));
app.on('POST', '/submit', (c) => c.text('ok'));
app.route('/api', api);
app.use('/admin/*', auth());
app.use(logger());
