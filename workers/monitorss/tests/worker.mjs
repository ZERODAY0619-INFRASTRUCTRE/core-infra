import assert from 'node:assert/strict';
import { randomUUID, createHash } from 'node:crypto';
import { readFile } from 'node:fs/promises';
import { createRequire } from 'node:module';
import { join } from 'node:path';
import { fileURLToPath } from 'node:url';
import { gunzipSync } from 'node:zlib';

const { Miniflare, convertV4MiniflareOptions } = createRequire(import.meta.url)('miniflare');
const root = fileURLToPath(new URL('../build/', import.meta.url));
const read = name => readFile(new URL('../' + name, import.meta.url));
const site = 'https://feeds.example.invalid';
const issuer = 'https://sso.example.invalid';
const marker = process.env.MONITORSS_GATE_VERSION ?? 'keycloak-v1';
const role = process.env.MONITORSS_EDITOR_GROUP ?? 'role:feeds:edit';
const realm = process.env.PORTAL_REALM ?? 'services';
const prefix = '/_sso/keycloak';
const check = prefix + '/check';
const app = prefix + '/app';
const chosen = '__Host-monitorss-login=keycloak';
const gate = '__Secure-monitorss-sso=' + randomUUID();
const native = randomUUID();
const session = [chosen, gate, '__Secure-monitorss-native=' + native].join('; ');
const subject = randomUUID();
const state = JSON.stringify({id: randomUUID(), path: check + '?view=discord-linked'});
const pending = randomUUID();
let groups = [role];
let callback = 303;
let assetStatus = 200;
let destination = issuer + '/realms/' + realm + '/protocol/openid-connect/auth';
let writes = 0;
let calls = 0;

async function upstream(request) {
    calls++;
    const url = new URL(request.url);
    assert.equal(url.origin, site);
    const flow = url.searchParams.get('flow');
    const headers = {'X-MonitoRSS-Gate': marker};
    if (url.pathname === prefix + '/oauth2/start') {
        return new Response(null, {status: 302, headers: {...headers, Location: destination}});
    }
    assert.equal(url.pathname, check);
    if (flow === 'editor-identity' || flow === 'discord-identity') {
        assert.equal(request.headers.get('cookie'), gate);
        return Response.json({user: subject, groups}, {headers});
    }
    assert.equal(request.headers.get('x-monitorss-subject'), subject);
    if (flow === 'discord-owner-start') {
        const location = new URL('https://discord.com/api/v9/oauth2/authorize');
        location.search = new URLSearchParams({state, response_type: 'code', scope: 'identify guilds',
            redirect_uri: site + '/api/v1/discord/callback-v2'});
        return new Response(null, {status: 303, headers: {...headers, Location: location.href,
            'X-MonitoRSS-Discord': 'start', 'Set-Cookie': 'session=' + pending + '; Path=/; Secure; HttpOnly'}});
    }
    if (url.searchParams.has('state')) {
        assert.equal(request.headers.get('cookie'), gate + '; session=' + pending);
        assert.equal(url.searchParams.has('iss'), false);
        if (callback !== 303) return new Response(null, {status: callback, headers});
        return new Response(null, {status: 303, headers: {...headers, Location: site + check + '?view=discord-linked',
            'X-MonitoRSS-Discord': 'linked', 'Set-Cookie': 'session=' + native + '; Path=/; Secure; HttpOnly'}});
    }
    assert.equal(request.headers.get('cookie'), gate + '; session=' + native);
    if (flow === 'editor-asset') {
        assert.equal(request.method, 'HEAD');
        return new Response(null, {status: assetStatus, headers});
    }
    assert.equal(flow, 'editor-request');
    if (request.method === 'PATCH') {
        assert.equal(request.headers.get('x-monitorss-target'), '/api/v1/user-feeds/example');
        assert.equal(await request.text(), '{"title":"Edited"}');
        writes++;
        return new Response(null, {status: 204, headers});
    }
    assert.equal(request.headers.get('x-monitorss-target'), '/feeds');
    return new Response('<html><head></head><body>Feeds</body></html>',
        {headers: {...headers, 'Content-Type': 'text/html'}});
}

const modules = await Promise.all([['index.js', 'ESModule'], ['index_bg.wasm', 'CompiledWasm']]
    .map(async ([name, type]) => {
        const path = join(root, name);
        return {type, path, contents: await readFile(path, type === 'ESModule' ? 'utf8' : undefined)};
    }));
const worker = new Miniflare(convertV4MiniflareOptions({workers: [{
    name: 'monitorss', modulesRoot: root, modules, compatibilityDate: '2026-12-01',
    bindings: {PUBLIC_ORIGIN: site, ISSUER_ORIGIN: issuer, TRANSPORT_HOST: 'transport.example.invalid'},
    outboundService: upstream,
}]}));
function send(path, cookie = '', method = 'GET', origin = site) {
    const headers = {Cookie: cookie, Origin: origin, 'Sec-Fetch-Site': 'same-origin'};
    if (method === 'POST') headers['Content-Type'] = 'application/x-www-form-urlencoded';
    return worker.dispatchFetch(site + path, {
        method, headers, redirect: 'manual', body: method === 'PATCH' ? '{"title":"Edited"}' : undefined,
    });
}
try {
    const provider = prefix + '/provider';
    const choice = provider + '?use=keycloak';
    const form = await send(provider);
    const style = createHash('sha256').update(await read('templates/sign-in.css')).digest('base64');
    assert.ok(form.headers.get('content-security-policy').includes(style));
    assert.ok((await form.text()).includes(choice));
    assert.equal((await send(choice, '', 'POST', issuer)).status, 403);
    assert.equal((await send(provider + '?use=authentik', '', 'POST')).status, 410);
    const login = await send(choice, '', 'POST');
    assert.equal(login.status, 303);
    assert.ok(login.headers.get('set-cookie').includes(chosen));
    assert.equal((await send('/api/v1/discord/callback-v2')).status, 404);
    assert.equal((await send(app + '/feeds', 'session=old')).headers.get('location'), site + provider);
    assert.equal((await send(app + '/api/v1/users/@me')).status, 401);
    assert.equal(calls, 0);

    const start = new URL(login.headers.get('location')).pathname;
    assert.equal((await send(start)).headers.get('location'), destination);
    destination = issuer + '/realms/master/protocol/openid-connect/auth';
    assert.equal((await send(start)).status, 502);
    const challenge = await send(check + '?flow=discord-start', gate);
    assert.equal(challenge.status, 303);
    assert.equal(new URL(challenge.headers.get('location')).origin, 'https://discord.com');
    assert.ok(challenge.headers.get('set-cookie').includes('__Secure-monitorss-discord-pending=' + pending));
    const code = randomUUID();
    const query = new URLSearchParams({state, iss: 'https://discord.com', code});
    const cookie = gate + '; __Secure-monitorss-discord-pending=' + pending;
    const linked = await send(check + '?' + query, cookie);
    assert.equal(linked.status, 303);
    assert.ok(linked.headers.get('set-cookie').includes('__Secure-monitorss-native=' + native));
    for (callback of [400, 401, 403, 429, 503]) {
        const failure = await send(check + '?' + query, cookie);
        assert.equal(failure.status, callback === 503 ? 502 : callback);
        assert.equal(failure.headers.get('set-cookie'), null);
        assert.equal(failure.headers.get('referrer-policy'), 'no-referrer');
        const body = await failure.text();
        assert.ok(!body.includes(code));
        if (callback !== 401) assert.ok(body.includes(check + '?flow=discord-start'));
    }
    const edit = app + '/api/v1/user-feeds/example';
    assert.equal((await send(edit, session, 'PATCH', issuer)).status, 403);
    assert.equal((await send(edit, chosen + '; ' + gate, 'PATCH')).status, 401);
    groups = [];
    assert.equal((await send(edit, session, 'PATCH')).status, 403);
    groups = [role];
    assert.equal((await send(edit, session, 'PATCH')).status, 204);
    assert.equal(writes, 1);
    const page = await send(app + '/feeds', session);
    const history = await read('templates/history.js');
    assert.ok((await page.text()).includes(history.toString()));
    assert.ok(page.headers.get('content-security-policy').includes(createHash('sha256').update(history).digest('base64')));
    const assets = Object.entries(JSON.parse(await read('assets/index.json')));
    const pack = await read('assets/stock-ui.bin');
    assetStatus = 403;
    assert.equal((await send(app + assets[0][0], session)).status, 403);
    assetStatus = 200;
    for (const [path, [offset, compressed, size]] of assets) {
        const result = await send(app + path, session);
        assert.equal(result.status, 200);
        const data = Buffer.from(await result.arrayBuffer());
        assert.equal(data.length, size);
        assert.deepEqual(data, gunzipSync(pack.subarray(offset, offset + compressed)));
    }
    console.log('Verified login, Discord callback, retry, edit authorization and', assets.length, 'assets.');
} finally {
    await worker.dispose();
}
