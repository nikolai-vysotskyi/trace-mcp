import express from 'express';

const router = express.Router();
router.use((err, req, res, next) => {
  res.status(500).end();
});
