'use strict';
// Copied into test/ after the agent has finished. The agent never sees it.
const express = require('..');
const request = require('supertest');

const app = (fn) => {
  const a = express();
  a.get('/', (req, res) => fn(res));
  return a;
};
const TYPE = /^application\/problem\+json/;

describe('res.problem()', () => {
  it('sends the defaults for a status', (done) => {
    request(app((res) => res.problem(404)))
      .get('/')
      .expect('Content-Type', TYPE)
      .expect(404, { type: 'about:blank', title: 'Not Found', status: 404 }, done);
  });
  it('merges members and lets them replace type and title', (done) => {
    const members = {
      type: 'https://example.com/stock',
      title: 'Out of stock',
      detail: 'No items left',
      sku: 7,
    };
    request(app((res) => res.problem(409, members)))
      .get('/')
      .expect(409, { ...members, status: 409 }, done);
  });
  it('keeps status equal to the response status', (done) => {
    request(app((res) => res.problem(422, { status: 200 })))
      .get('/')
      .expect(422, { type: 'about:blank', title: 'Unprocessable Entity', status: 422 }, done);
  });
  it('uses the json settings of the app', (done) => {
    const a = app((res) => res.problem(400, { detail: '<b>' }));
    a.set('json escape', true);
    request(a)
      .get('/')
      .expect(/\\u003cb\\u003e/, done);
  });
  it('rejects an invalid status like res.status()', (done) => {
    request(
      app((res) => {
        let name = 'none';
        try {
          res.problem(99);
        } catch (e) {
          name = e.name;
        }
        res.status(200).send(name);
      }),
    )
      .get('/')
      .expect(200, 'RangeError', done);
  });
});
