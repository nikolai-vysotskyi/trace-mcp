import express from 'express';

const app = express();
app.use('/api', (req, res, next) => next());
