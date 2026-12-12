import assert from 'node:assert/strict';
import { randomUUID } from 'node:crypto';
import { readFile } from 'node:fs/promises';
import { createRequire } from 'node:module';
import { join, resolve } from 'node:path';
import { fileURLToPath } from 'node:url';

const { Miniflare, convertV4MiniflareOptions } = createRequire(import.meta.url)('miniflare');
const root = process.argv[2] ? resolve(process.argv[2]) : fileURLToPath(new URL('../build/', import.meta.url));
const modules = await Promise.all([
    ['index.js', 'ESModule'],
    ['index_bg.wasm', 'CompiledWasm'],
].map(async ([name, type]) => {
    const path = join(root, name);
    return { type, path, contents: await readFile(path, type === 'ESModule' ? 'utf8' : undefined) };
}));

const host = 'sso.example.invalid';
const origin = 'https://' + host;
const account = '/realms/master/account';
const auth = '/realms/master/protocol/openid-connect/auth';
const referrer = '?referrer=security-admin-console&referrer_uri='
    + encodeURIComponent(origin + '/admin/master/console/#/master');
let forwarded = 0;
const worker = new Miniflare(convertV4MiniflareOptions({ workers: [{
    name: 'account',
    modulesRoot: root,
    modules,
    compatibilityDate: '2026-01-01',
    bindings: {
        CANONICAL_HOST: host,
        TRANSPORT_HOST: 'transport.example.invalid',
        ADMIN_ORIGIN: origin,
        ORIGIN_TOKEN: randomUUID(),
    },
    outboundService: async () => {
        forwarded++;
        return new Response(null, { status: 204 });
    },
}] }));

function request(path, headers = {}, method = 'GET') {
    return worker.dispatchFetch(origin + path, { headers, method, redirect: 'manual' });
}

function authorize(redirect) {
    return request(auth + '?' + new URLSearchParams({
        client_id: 'account-console',
        response_type: 'code',
        code_challenge: 'a'.repeat(43),
        code_challenge_method: 'S256',
        redirect_uri: redirect,
    }));
}

try {
    const html = { Accept: 'text/html,application/xhtml+xml' };
    for (const method of ['GET', 'HEAD']) {
        for (const query of [referrer, '']) {
            const response = await request(account + query, html, method);
            assert.equal(response.status, 302, 'Manage account must normalize the document before OIDC starts');
            assert.equal(response.headers.get('location'), origin + account + '/' + query);
            assert.equal(response.headers.get('referrer-policy'), 'no-referrer');
            assert.match(response.headers.get('cache-control'), /no-store/);
            assert.equal(await response.text(), '');
        }
    }
    assert.equal(forwarded, 0);
    assert.equal((await request(account + '/', html)).status, 204);
    assert.equal((await authorize(origin + account + '/' + referrer)).status, 204);
    assert.equal((await request(account, { Accept: 'application/json' })).status, 204);
    assert.equal((await request(account, { ...html, Authorization: 'Bearer ' + randomUUID() })).status, 204);
    assert.equal((await request(account, { Origin: origin }, 'POST')).status, 204);
    assert.equal(forwarded, 5);

    // Normalizing a document must not expand the set of valid callbacks.
    assert.equal((await authorize(origin + account)).status, 403);
    assert.equal((await authorize('https://other.invalid' + account + '/')).status, 403);
    assert.equal((await request(account, { Origin: 'https://other.invalid' }, 'POST')).status, 403);
    assert.equal(forwarded, 5);
    console.log('Account entry, API forwarding and callback checks passed.');
} finally {
    await worker.dispose();
}
