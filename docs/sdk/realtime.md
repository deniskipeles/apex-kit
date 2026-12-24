# Real-time API

Two transports, same job: the WebSocket client for interactive apps, the SSE client for
one-way streams where a proxy forbids upgrades.

| Class | Transport | Endpoint |
| --- | --- | --- |
| `ApexKitRealtimeWSClient` | WebSocket | `{ws base}/ws` |
| `ApexKitRealtimeSSEClient` | Server-Sent Events | `{base}/api/v1/sse` |

Both live next to the REST client and share its auth: pass `apex.getToken()` and the client
authenticates the stream for you.

## WebSocket client (`ApexKitRealtimeWSClient`)

```ts
import { ApexKit, ApexKitRealtimeWSClient } from '@apexkit/sdk';

const apex = new ApexKit('https://api.example.com');
await apex.auth.login('user@example.com', 'secret');

const realtime = new ApexKitRealtimeWSClient(apex.baseUrl, apex.getToken());
realtime.connect();
```

The constructor rewrites `http`/`https` to `ws`/`wss` and appends `/ws`, so always pass the
same origin you gave `ApexKit` — no `/api/v1`, no trailing path.

| Method | Purpose |
| --- | --- |
| `connect()` | Open the socket; authenticates and re-subscribes on every (re)connect |
| `disconnect()` | Close the socket and stop reconnecting |
| `subscribe(filter)` | Add a multiplexed subscription; returns an unsubscribe closure |
| `unsubscribe(filter \| '*')` | Remove one subscription by filter, or `'*'` for all |
| `sendSignal(channel, event, data)` | Broadcast an ephemeral message to a channel |
| `search(collectionId, query, limit?)` | Ask the server for instant-search hits over the socket |
| `onEvent(cb)` | Listen to every message; returns a removal closure |
| `isConnected` | Property, `true` while the socket is open |

### Connection behaviour

- On open the client sends `{ type: 'Auth', payload: { token } }` when a token is set, then
  replays every active subscription — you do not re-subscribe after a reconnect.
- On close it rejects any pending `search()` calls and reconnects every 3 seconds.
- `disconnect()` sets an internal flag before closing, so the reconnect timer does not fire.
  Call `connect()` to resume.

### Subscribing to changes

```ts
const offInserts = realtime.subscribe({ collectionId: 'posts', eventType: 'Insert' });

const offPending = realtime.subscribe({
  collectionId: 'orders',
  dataFilter: { status: 'pending' },
});

const offChat = realtime.subscribe({ channel: 'room_42', customEvent: 'NewMessage' });

offInserts();        // drop one subscription
realtime.unsubscribe('*');   // drop them all
```

| `SubscriptionFilter` | Type | Meaning |
| --- | --- | --- |
| `collectionId` | `number \| string` | Collection to watch |
| `recordId` | `number` | Single record |
| `eventType` | `string` | `Insert` / `Update` / `Delete` |
| `dataFilter` | `Record<string, any>` | Server-side predicate on record data |
| `channel` | `string` | Custom channel namespace |
| `customEvent` | `string` | Filter custom events by label |
| `topic` | `string` | Override the multiplexing key (default: deterministic hash of the filter) |

Subscriptions are multiplexed over one socket by a stable hash of the filter, so identical
filters collapse into one server-side topic, and re-subscribing is idempotent. Set `topic`
explicitly when you want two different filters to share a topic.

### Signals (client to client)

```ts
realtime.sendSignal('room_42', 'UserTyping', { user: 'Ada' });
```

Ephemeral: the server does not store or replay these. `sendSignal` is a no-op while the socket
is closed — check `realtime.isConnected` if the message matters.

### Instant search over the socket

```ts
const hits = await realtime.search('posts', 'websockets', 5);
hits[0];   // { id, score, snippet }
```

Rejects with `Error('Socket not connected')` when offline and
`Error('Search request timed out')` after 5 seconds.

### Handling events

```ts
const off = realtime.onEvent((msg) => {
  if (msg.type === 'Insert' || msg.type === 'Update' || msg.type === 'Delete') {
    console.log(msg.type, msg.payload.data);
  }
  if (msg.type === 'Custom') {
    const { event, data } = msg.payload;
    if (event === 'UserTyping') console.log(`${data.user} is typing`);
  }
});

off();
```

Auth acks and error frames are swallowed by the client; `Pong` text frames are ignored.

## SSE client (`ApexKitRealtimeSSEClient`)

```ts
import { ApexKitRealtimeSSEClient } from '@apexkit/sdk';

const stream = new ApexKitRealtimeSSEClient(apex.baseUrl, apex.getToken());
stream.connect({ collection: 'posts', eventName: 'Insert', filter: { status: 'live' } });

const off = stream.onEvent((msg) => console.log(msg));
off();
stream.disconnect();
```

| Method | Purpose |
| --- | --- |
| `connect({ channel?, eventName?, filter?, collection? })` | Open the stream; closes any previous one |
| `disconnect()` | Close it |
| `onEvent(cb)` | Listen; returns a removal closure |

| Option | Type | Maps to |
| --- | --- | --- |
| `channel` | `string` | `?channel=` |
| `eventName` | `string` | `?event=` |
| `collection` | `string \| number` | `?collection=` |
| `filter` | `string \| Record<string, any>` | `?filter=` (objects are JSON-encoded) |

The token is appended as `?token=` and the connection uses `withCredentials: true`, so
cookie-based sessions work too. Each `message` frame is JSON-parsed and forwarded to listeners;
unparseable frames are logged and skipped.

Differences from the WebSocket client, all deliberate: no multiplexed subscriptions (use the
query parameters), no signals, no request/response search, and reconnection is whatever
`EventSource` does natively — call `connect()` again to change filters.

## Types

```ts
interface SubscriptionFilter {
  topic?: string;
  collectionId?: number | string;
  recordId?: number;
  eventType?: string;
  dataFilter?: Record<string, any>;
  channel?: string;
  customEvent?: string;
}

interface InstantResult {
  id: number;
  score: number;
  snippet: Record<string, any>;
}
```
