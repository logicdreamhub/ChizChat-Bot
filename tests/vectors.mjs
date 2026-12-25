// Regenerates tests/vectors.json from ChizChat's own Trystero build:
//   node tests/vectors.mjs ../ChizChat > tests/vectors.json
import { resolve } from 'node:path';
import { pathToFileURL } from 'node:url';

const dist = resolve(process.argv[2] ?? '../ChizChat', 'node_modules/@trystero-p2p/core/dist');
const load = (f) => import(pathToFileURL(resolve(dist, f)));
const { sha1, genKey, encrypt, deriveRoomNamespace } = await load('crypto.mjs');

const app = 'chizchat-p2p', room = 'room-1', me = 'chizchat-0011223344556677';
const enc = (s) => new TextEncoder().encode(s);
const hex = (b) => Buffer.from(b).toString('hex');
const digest = (alg, s) => crypto.subtle.digest(alg, enc(s));

// sideTopic / sealSide / presenceKey are private to src/trysteroVps.ts; repeated here.
const seed = `inbox|${me}`;
const key = await crypto.subtle.importKey('raw', await digest('SHA-256', `chizchat-side-key|${seed}`), 'AES-GCM', false, ['encrypt']);
const iv = crypto.getRandomValues(new Uint8Array(12));
const ct = await crypto.subtle.encrypt({ name: 'AES-GCM', iv }, key, enc(JSON.stringify({ t: 'knock', from: 'x' })));
const b64 = (b) => Buffer.from(b).toString('base64');

console.log(JSON.stringify({
  rootTopic: await sha1(`Trystero@${app}@${room}`),
  peerTopic: await sha1(`Trystero@${app}@${room}@AbC123`),
  roomToken: await deriveRoomNamespace(app, room),
  cipherText: await encrypt(genKey('', app, room), 'hello ₱'),
  presenceKey: hex(await digest('SHA-1', `chizchat-presence|${me}`)),
  sideTopic: hex(await digest('SHA-1', `chizchat-side|${seed}`)),
  sealed: `${b64(iv)}.${b64(ct)}`,
}, null, 2));
