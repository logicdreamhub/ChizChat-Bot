// Regenerates identity-vector.json: a key and signature made the way ChizChat makes them.
import { writeFileSync } from 'node:fs';
const b64u = b => Buffer.from(b).toString('base64url');
const pair = await crypto.subtle.generateKey({ name: 'ECDSA', namedCurve: 'P-256' }, true, ['sign', 'verify']);
const key = b64u(await crypto.subtle.exportKey('spki', pair.publicKey));
const secret = (await crypto.subtle.exportKey('jwk', pair.privateKey)).d;
const text = ['chizchat-id/1', 'room', 'chizchat-a', key, 'chizchat-b', 'otherkey', 'nonce', 'sha-256 aa', 'sha-256 bb'].join('\n');
const sig = b64u(await crypto.subtle.sign({ name: 'ECDSA', hash: 'SHA-256' }, pair.privateKey, new TextEncoder().encode(text)));
writeFileSync(new URL('./identity-vector.json', import.meta.url), JSON.stringify({ secret, key, text, sig }, null, 2) + '\n');
