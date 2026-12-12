'use strict';

const assert = require('node:assert/strict');
const {createHash, randomUUID} = require('node:crypto');
const {test} = require('node:test');
const {editorHandler} = require('./native-editor.cjs');
const {createExistingAccountFlow, destination} = require('./monitorss-native-flow.cjs');

const digest = value => createHash('sha256').update(value).digest('hex');
const origin = new URL('https://feeds.example.invalid');
const subject = randomUUID();
const user = {id: randomUUID(), discordUserId: '1'.repeat(18), sessionEpoch: 1};
const binding = {subject: digest(subject), native: digest(user.id), discord: digest(user.discordUserId)};
const container = {
  usersService: {},
  userRepository: {findByDiscordId: async id => id === user.discordUserId ? user : null},
};

function response() {
  return {
    setHeader() {},
    writeHead(status, headers) { this.status = status; this.headers = headers; },
    end() {},
  };
}

test('only the bound account can use a Discord authorization once', async () => {
  const handle = createExistingAccountFlow(container, origin, binding);
  const state = JSON.stringify({id: randomUUID(), path: destination});
  const session = randomUUID();
  let callbackCount = 0;
  let discordId = user.discordUserId;
  const app = {inject: async ({url}) => {
    if (url === '/api/v1/users/@me') {
      return {statusCode: 200, json: () => ({result: {...user, discordUserId: discordId}})};
    }
    const start = url.startsWith('/api/v1/discord/login-v2?');
    if (!start) callbackCount++;
    const query = new URLSearchParams({state, redirect_uri: origin.origin + '/api/v1/discord/callback-v2'});
    return {statusCode: 303, headers: {
      location: start ? 'https://discord.com/api/v9/oauth2/authorize?' + query : origin.origin + destination,
      'set-cookie': 'session=' + (start ? session : randomUUID()) + '; Secure; HttpOnly',
    }};
  }};
  async function call(action, cookie, who = subject) {
    const res = response();
    await handle(app, '/migration/discord/' + action, cookie, res, who);
    if (res.status !== 303) assert.equal(res.headers['Set-Cookie'], undefined);
    return res.status;
  }
  const callback = 'callback?' + new URLSearchParams({state, code: randomUUID()});
  assert.equal(await call('owner-start', '', randomUUID()), 403);
  assert.equal(await call('owner-start', ''), 303);
  assert.equal(await call(callback, session, randomUUID()), 403);
  assert.equal(await call(callback, randomUUID()), 403);
  assert.equal(callbackCount, 0);
  assert.equal(await call(callback, session), 303);
  assert.equal(await call(callback, session), 403);
  assert.equal(callbackCount, 1);
  discordId = '2'.repeat(18);
  assert.equal(await call('owner-start', ''), 303);
  assert.equal(await call(callback, session), 403);
  await assert.rejects(container.usersService.initDiscordUser(discordId));
});

test('feed writes require the correct session, owner, role, origin and broker', async () => {
  const headers = {
    host: origin.host, origin: origin.origin, 'sec-fetch-site': 'same-origin',
    'x-monitorss-group': process.env.MONITORSS_EDITOR_GROUP ?? 'role:feeds:edit',
    'x-monitorss-subject': subject, cookie: 'session=' + randomUUID(),
  };
  let epoch = 1;
  let available = false;
  let writes = 0;
  const app = {
    parseCookie: () => ({session: headers.cookie}),
    decodeSecureSession: () => ({get: () => ({discord: {id: user.discordUserId}, sessionEpoch: epoch})}),
    routing(req, res) {
      assert.equal(req.headers['x-monitorss-subject'], undefined);
      writes++;
      res.writeHead(204);
    },
  };
  const edit = editorHandler(app, container, origin, binding, async () => {
    if (!available) throw Error('Broker unavailable');
  });
  async function patch(changes) {
    const res = response();
    await edit({url: '/api/v1/user-feeds/' + 'a'.repeat(24), method: 'PATCH', headers: {...headers, ...changes}}, res);
    return res.status;
  }
  assert.equal(await patch({cookie: ''}), 401);
  assert.equal(await patch({'x-monitorss-subject': randomUUID()}), 403);
  assert.equal(await patch({'x-monitorss-group': 'reader'}), 403);
  assert.equal(await patch({origin: 'https://other.invalid'}), 403);
  epoch = 0;
  assert.equal(await patch(), 401);
  epoch = 1;
  assert.equal(await patch(), 503);
  assert.equal(writes, 0);
  available = true;
  assert.equal(await patch(), 204);
  assert.equal(writes, 1);
});
