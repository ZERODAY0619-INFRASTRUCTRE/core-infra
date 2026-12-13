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
        PORTAL_ENABLED: '1',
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

async function checkImage(path, filename, mime) {
    const image = await request(path);
    assert.equal(image.status, 200, 'The Worker must serve ' + path);
    assert.equal(image.headers.get('content-type'), mime);
    assert.equal(image.headers.get('x-content-type-options'), 'nosniff');
    const original = await readFile(new URL('../portal/' + filename, import.meta.url));
    assert.deepEqual(Buffer.from(await image.arrayBuffer()), original);
    const head = await request(path, {}, 'HEAD');
    assert.equal(head.status, 200);
    assert.equal(head.headers.get('content-type'), mime);
    assert.equal((await head.arrayBuffer()).byteLength, 0);
    assert.equal((await request(path, {}, 'POST')).status, 405);
    assert.equal((await request(path + '?v=1')).status, 400);
    return original;
}

function iconSizes(ico) {
    assert.equal(ico.readUInt16LE(0), 0);
    assert.equal(ico.readUInt16LE(2), 1, 'Expected an ICO file');
    // ICONDIR has a six-byte header followed by one 16-byte entry per size.
    return Array.from({ length: ico.readUInt16LE(4) }, (_, i) => {
        const offset = 6 + i * 16;
        assert.equal(ico[offset], ico[offset + 1]);
        return ico[offset] + 'x' + ico[offset + 1];
    }).sort();
}

async function checkPortalPage(path, sizes, images) {
    const response = await request(path);
    assert.equal(response.status, 200);
    const page = await response.text();
    const link = page.match(/<link rel="icon" href="\/favicon\.ico" type="image\/x-icon" sizes="([^"]+)">/);
    assert.ok(link, 'Missing favicon on ' + path);
    assert.deepEqual(link[1].split(' ').sort(), sizes);
    const policy = response.headers.get('content-security-policy').split(';').map(rule => rule.trim());
    const allowed = images.map(image => origin + image);
    assert.deepEqual(policy.filter(rule => rule.startsWith('img-src ')), ['img-src ' + allowed.join(' ')]);
    assert.ok(policy.includes("default-src 'none'"));
    return page;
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
    const realm = process.env.PORTAL_REALM ?? 'services';
    const serviceAccount = '/realms/' + realm + '/account';
    const language = '/resources/' + realm + '/account/';
    const link = '?referrer=portal&referrer_uri=' + encodeURIComponent(origin + '/portal/');
    const localized = await request(language + 'ko-KR');
    assert.equal(localized.status, 204, 'The service account translation must reach Keycloak');
    for (const tag of ['', 'en/key', 'en.html', 'ko%2Fen', 'en_' + 'x'.repeat(33)]) {
        assert.equal((await request(language + tag)).status, 404);
    }
    assert.equal((await request(language + 'en', {}, 'POST')).status, 405);
    assert.equal((await request('/resources/' + realm + '-other/account/en')).status, 404);
    for (const method of ['GET', 'HEAD']) {
        const response = await request(serviceAccount + link, html, method);
        assert.equal(response.status, 302);
        assert.equal(response.headers.get('location'), origin + serviceAccount + '/' + link);
    }
    assert.equal((await request(serviceAccount + '/', html)).status, 204);
    assert.equal((await request(serviceAccount, { Accept: 'application/json' })).status, 204);
    assert.equal((await request(serviceAccount, { ...html, Authorization: 'Bearer ' + randomUUID() })).status, 204);
    assert.equal((await request(serviceAccount, { Origin: 'https://other.invalid' }, 'POST')).status, 403);
    assert.equal((await authorize(origin + serviceAccount + '/')).status, 403);
    const iconPath = '/favicon.ico';
    const logoPath = '/portal/tomori.png';
    const sizes = iconSizes(await checkImage(iconPath, 'favicon.ico', 'image/x-icon'));
    assert.ok(sizes.includes('16x16') && sizes.includes('32x32'));
    assert.equal((await request('/favicon.ico.bak')).status, 404);
    await checkImage(logoPath, 'tomori.png', 'image/png');
    await checkPortalPage('/', sizes, [iconPath]);
    await checkPortalPage('/portal/signed-out', sizes, [iconPath]);
    const page = await checkPortalPage('/portal/', sizes, [iconPath, logoPath]);
    assert.match(page, /<img\b[^>]*src="\/portal\/tomori\.png"[^>]*alt=""/);
    assert.match(page, /id="welcome"[^>]*hidden>Welcome <bdi id="username"><\/bdi>/);
    assert.match(page, /id="account-console"[^>]*rel="noopener noreferrer"/);
    assert.match(page, /id="admin-console" href="\/admin\/"/);
    for (const name of ['portal', 'account', 'directory']) {
        const script = await request('/portal/' + name + '.js');
        assert.equal(script.status, 200);
        assert.match(script.headers.get('content-type'), /^text\/javascript/);
        assert.match(script.headers.get('cache-control'), /no-store/);
        await script.text();
    }
    assert.equal(forwarded, 9);
    console.log('Portal favicon and logo, account entry, API forwarding and callback checks passed.');
} finally {
    await worker.dispose();
}
