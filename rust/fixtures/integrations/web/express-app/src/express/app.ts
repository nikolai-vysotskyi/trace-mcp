import express from 'express';

const app = express();
const router = express.Router();

app.get('/health', (req, res) => res.send('ok'));
router.post('/users', (req, res) => res.end());
app.use('/api', (req, res) => res.end());
app.param('id', (req, res, next) => next());
app.use(function (err, req, res, next) {
  res.status(500).end();
});
