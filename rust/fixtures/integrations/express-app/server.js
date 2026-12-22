const express = require('express');
const { router } = require('./routes/users');

const app = express();
app.use(express.json());
app.use('/api', router);

app.get('/health', (req, res) => res.json({ ok: true }));
app.post('/users', createUser);
app.use(function (err, req, res, next) {
  res.status(500).send('error');
});
app.param('id', loadUser);
