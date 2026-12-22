const router = require('express').Router();

router.param('slug', handle);
