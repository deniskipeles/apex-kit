import { test, beforeEach } from 'node:test';
import assert from 'node:assert/strict';

import {
  ApexError,
  ApexKit,
  ApexKitRealtimeSSEClient,
  ApexKitRealtimeWSClient,
} from '../dist/index.js';

const BASE = 'https://api.test';

let calls;

function stubFetch(responder) {
  calls = [];
  globalThis.fetch = async (url, init = {}) => {
    calls.push({ url: String(url), method: init.method ?? 'GET', body: init.body, headers: init.headers });
    return responder(calls.length);
  };
}

const json = (body, status = 200) =>
  new Response(JSON.stringify(body), { status, headers: { 'content-type': 'application/json' } });

beforeEach(() => stubFetch(() => json({ items: [], total: 0 })));

test('searchRecordsWithSQLQueryEngine sends the query object as the body', async () => {
  const apex = new ApexKit(BASE);
  const query = { select: [{ fn: 'sum', field: 'amount', as: 'total' }], group_by: ['category'] };

  await apex.collection('sales').searchRecordsWithSQLQueryEngine(query);

  assert.equal(calls[0].url, `${BASE}/api/v1/collections/sales/query`);
  assert.deepEqual(JSON.parse(calls[0].body), query);
});

test('reIndex scopes the collection id', async () => {
  const apex = new ApexKit(BASE);

  await apex.admins.reIndex(7);

  assert.equal(calls[0].url, `${BASE}/api/v1/admin/collections/7/reindex`);
});

test('list encodes page, filter and expand', async () => {
  const apex = new ApexKit(BASE);

  await apex.collection('posts').list({ page: 2, filter: { status: 'draft' }, expand: 'author' });

  assert.equal(
    calls[0].url,
    `${BASE}/api/v1/collections/posts/records?page=2&filter=%7B%22status%22%3A%22draft%22%7D&expand=author`,
  );
});

test('an empty 200 body resolves null instead of throwing', async () => {
  stubFetch(() => new Response('', { status: 200, headers: { 'content-length': '0' } }));
  const apex = new ApexKit(BASE);

  assert.equal(await apex.auth.resendVerification('user@example.com'), null);
});

test('errors surface as ApexError', async () => {
  stubFetch(() => json({ error: 'not found' }, 404));
  const apex = new ApexKit(BASE);

  await assert.rejects(apex.collection('posts').get(1), (err) => {
    assert.ok(err instanceof ApexError);
    assert.equal(err.status, 404);
    return true;
  });
});

test('file URLs carry the storage prefix and query options', () => {
  const apex = new ApexKit(BASE);

  assert.equal(apex.files.getFileUrl('a.png'), `${BASE}/api/v1/storage/file/a.png`);
  assert.equal(
    apex.files.getFileUrl('a.png', { thumb: 'small', blur: 5 }),
    `${BASE}/api/v1/storage/file/a.png?thumb=small&blur=5`,
  );
});

test('the SSE client connects under /api/v1, with or without it in the base', () => {
  const urls = [];
  globalThis.EventSource = class {
    constructor(url) {
      urls.push(url);
    }
    close() {}
  };

  new ApexKitRealtimeSSEClient(BASE, 'tok').connect({ collection: 'posts' });
  new ApexKitRealtimeSSEClient(`${BASE}/api/v1`, 'tok').connect({});

  assert.deepEqual(urls, [
    `${BASE}/api/v1/sse?collection=posts&token=tok`,
    `${BASE}/api/v1/sse?token=tok`,
  ]);
});

test('the WS client dedupes equivalent filters and stops reconnecting on disconnect', () => {
  const sent = [];
  globalThis.WebSocket = class {
    static OPEN = 1;
    constructor(url) {
      this.url = url;
      this.readyState = 1;
    }
    send(payload) {
      sent.push(JSON.parse(payload));
    }
    close() {
      this.readyState = 3;
    }
  };

  const ws = new ApexKitRealtimeWSClient(BASE, 'tok');
  ws.socket = new globalThis.WebSocket('wss://api.test/ws');
  ws.isConnected = true;

  ws.subscribe({ collectionId: 5, eventType: 'Insert' });
  ws.subscribe({ eventType: 'Insert', collectionId: 5 });
  assert.equal(sent.length, 1, 'same filter, different key order, must reuse the topic');

  ws.disconnect();
  assert.equal(ws.shouldReconnect, false);
});
