import assert from 'node:assert/strict';
import { readFile } from 'node:fs/promises';
import { test } from 'node:test';

import { accountView, verifiedUser } from '../portal/account.js';

function session() {
    return {
        idTokenParsed: { acr: '2', sub: 'current' },
        subject: 'current',
        updateToken: async () => false,
        loadUserInfo: async () => ({ sub: 'current', preferred_username: 'skyler' }),
    };
}

test('only show the identity of the current MFA session', async () => {
    const oidc = session();
    assert.equal((await verifiedUser(oidc)).preferred_username, 'skyler');
    for (const acr of ['1', undefined, ['2'], '2.5']) {
        const weak = session();
        weak.idTokenParsed.acr = acr;
        weak.loadUserInfo = () => assert.fail('UserInfo must wait for MFA');
        await assert.rejects(verifiedUser(weak), /authentication required/);
    }
    oidc.idTokenParsed.sub = 'another';
    await assert.rejects(verifiedUser(oidc), /subject/);
    const stale = session();
    stale.loadUserInfo = async () => ({ sub: 'another' });
    await assert.rejects(verifiedUser(stale), /subject/);
    const expired = session();
    expired.loadUserInfo = async () => {
        expired.subject = undefined;
        return { sub: 'current' };
    };
    await assert.rejects(verifiedUser(expired), /subject/);
});

test('the greeting is text and never falls back to private profile fields', () => {
    const name = {};
    const actions = {};
    const welcome = {};
    const link = { removeAttribute(key) { delete this[key]; } };
    const elements = { '#username': name, '#welcome': welcome, '#account-console': link, '.account-actions': actions };
    const view = accountView({ querySelector: selector => elements[selector] });
    view.show({ preferred_username: ' <b>skyler</b> ' }, 'services');
    assert.equal(name.textContent, '<b>skyler</b>');
    assert.equal(welcome.hidden, false);
    assert.equal(actions.hidden, false);
    assert.equal(link.href, '/realms/services/account/');
    for (const preferred_username of [undefined, '   ', 42]) {
        view.show({ preferred_username, email: 'private@example.invalid', sub: 'current' }, 'services');
        assert.equal(name.textContent, '');
        assert.equal(welcome.hidden, true);
        assert.equal(actions.hidden, false);
    }
    view.show({ preferred_username: 'skyler' }, 'services');
    view.clear();
    assert.equal(name.textContent, '');
    assert.equal(welcome.hidden, true);
    assert.equal(actions.hidden, true);
    assert.equal(link.href, undefined);
});

test('the service brand does not rename the realm and username stays in UserInfo', async () => {
    const readConfig = async name => JSON.parse(await readFile(
        new URL('../../../deployment/keycloak/portal/' + name + '.json', import.meta.url), 'utf8'));
    assert.deepEqual(await readConfig('service-brand'), {
        displayName: 'TOMORI ID', displayNameHtml: 'TOMORI ID',
    });
    const { protocolMapper, config } = await readConfig('username-mapper');
    assert.equal(protocolMapper, 'oidc-usermodel-property-mapper');
    assert.equal(config['user.attribute'], 'username');
    assert.equal(config['claim.name'], 'preferred_username');
    assert.equal(config['userinfo.token.claim'], 'true');
    for (const key of ['access.token.claim', 'id.token.claim', 'introspection.token.claim', 'lightweight.claim']) {
        assert.equal(config[key], 'false');
    }
});

test('replacing a UserInfo response removes revoked links, including search results', async t => {
    const elements = new Map();
    function element() {
        return {
            children: [], dataset: {}, value: '', classList: { remove() {}, toggle() {} },
            setAttribute() {}, prepend() {},
            addEventListener(event, handler) { this[event] = handler; },
            append(child) { this.children.push(child); },
            replaceChildren(...children) { this.children = children; },
            getBoundingClientRect: () => ({ bottom: 100 }),
        };
    }
    const root = {
        createElement: element,
        querySelector(selector) {
            if (!elements.has(selector)) elements.set(selector, element());
            return elements.get(selector);
        },
    };
    globalThis.document = root;
    globalThis.ResizeObserver = class { observe() {} };
    globalThis.getComputedStyle = () => ({ paddingBottom: '0', fontSize: '16px' });
    t.after(() => {
        delete globalThis.document;
        delete globalThis.ResizeObserver;
        delete globalThis.getComputedStyle;
    });
    const { showDirectory } = await import('../portal/directory.js');
    const card = id => ({ id, name: id, url: 'https://' + id + '.example.invalid/' });
    const links = () => elements.get('#apps').children.map(row => row.children[0].href);
    const query = elements.get('#query');
    assert.equal(showDirectory({ sso_applications: { first: [card('one')], second: [card('two')] } }), 2);
    assert.equal(showDirectory({ sso_applications: { second: [card('two')] } }), 1);
    assert.deepEqual(links(), [card('two').url]);
    query.value = 'one';
    query.input();
    assert.deepEqual(links(), []);
    query.value = '';
    query.input();
    assert.deepEqual(links(), [card('two').url]);
    assert.equal(showDirectory({ sso_launch_paths: { monitorss: '/feeds' } }), 0);
    assert.deepEqual(links(), []);
    query.input();
    assert.deepEqual(links(), []);
    assert.equal(elements.get('.directory nav').hidden, true);
    showDirectory({ sso_applications: { first: [card('one')] } });
    assert.throws(() => showDirectory({ sso_applications: [card('one')] }), /Invalid application groups/);
    assert.deepEqual(links(), []);
});
