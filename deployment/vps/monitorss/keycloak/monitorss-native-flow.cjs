'use strict';

const {createHash} = require('node:crypto');
const destination = '/_sso/keycloak/check?view=discord-linked';
const profile = '/api/v1/users/@me';
const prefix = '/migration/discord/';
const lifetime = 10 * 60 * 1000;

function sessionValue(header) {
  if (typeof header !== 'string') return '';
  const values = header.split(';').map(part => part.trim()).filter(part => part.startsWith('session='));
  if (values.length !== 1) return '';
  const value = values[0].slice(8);
  return /^[^\s,;\x00-\x1f]{1,8000}$/.test(value) ? value : '';
}

function responseSession(response) {
  const header = response.headers['set-cookie'];
  const lines = Array.isArray(header) ? header : [header];
  if (lines.length !== 1 || typeof lines[0] !== 'string' || !/;\s*Secure(?:;|$)/i.test(lines[0]) ||
      !/;\s*HttpOnly(?:;|$)/i.test(lines[0])) return '';
  return sessionValue(lines[0].split(';')[0]);
}

function stateId(state) {
  try {
    const parsed = JSON.parse(state);
    if (parsed.path === destination && /^[0-9a-f]{8}-[0-9a-f]{4}-4[0-9a-f]{3}-[89ab][0-9a-f]{3}-[0-9a-f]{12}$/.test(parsed.id)) return parsed.id;
  } catch {}
  return '';
}

function createExistingAccountFlow(container, origin, binding) {
  const pending = new Map();
  const digest = value => createHash('sha256').update(value).digest('hex');
  if (!binding || !['subject','native','discord'].every(key => /^[0-9a-f]{64}$/.test(binding[key]))) {
    throw Error('Invalid account binding');
  }
  // The stock callback normally creates users and synchronizes email. This flow can only reopen an existing identity.
  container.usersService.initDiscordUser = async discordId => {
    const user = await container.userRepository.findByDiscordId(discordId);
    if (!user) throw Error('Existing MonitoRSS account required');
    return user;
  };
  return async function handle(app, path, session, res, subject = '') {
    const reply = (status, headers = {}) => {
      res.writeHead(status, {'Cache-Control':'private, no-store','Referrer-Policy':'no-referrer',...headers});
      res.end();
    };
    const input = new URL(path, origin);
    const ownerStart = input.pathname === prefix+'owner-start' && !input.search;
    const subjectHash = /^[0-9a-f]{8}(?:-[0-9a-f]{4}){3}-[0-9a-f]{12}$/.test(subject) ? digest(subject) : '';
    if (ownerStart && subjectHash !== binding.subject) return reply(403);
    if (!ownerStart && !session) return reply(401);
    const invoke = (url, cookie='') => app.inject({method:'GET', url,
      headers:{host:origin.host,'x-forwarded-proto':'https',accept:'application/json',...(cookie ? {cookie:'session='+cookie} : {})}});
    const now = Date.now();
    for (const [id, record] of pending) if (record.expires <= now) pending.delete(id);
    if (ownerStart || (input.pathname === prefix+'start' && !input.search)) {
      let nativeHash = binding.native, discordHash = binding.discord;
      if (!ownerStart) {
        const lookup = await invoke(profile,session);
        if (lookup.statusCode !== 200) return reply(401);
        const source = lookup.json().result;
        if (!source || typeof source.id !== 'string' || !source.id || !/^\d{15,22}$/.test(source.discordUserId)) return reply(403);
        nativeHash = digest(source.id);
        discordHash = digest(source.discordUserId);
      }
      if (pending.size >= 64) return reply(429);
      const start = await invoke('/api/v1/discord/login-v2?jsonState='+encodeURIComponent(JSON.stringify({path:destination})));
      if (start.statusCode !== 303) return reply(502);
      const location = new URL(start.headers.location);
      const id = stateId(location.searchParams.get('state'));
      const issued = responseSession(start);
      if (!id || !issued || location.searchParams.get('redirect_uri') !== origin.origin+'/api/v1/discord/callback-v2') return reply(502);
      pending.set(id,{nativeHash,discordHash,subjectHash:ownerStart ? subjectHash : '',sessionDigest:digest(issued),expires:now+lifetime});
      return reply(303,{'Location':location.href,'Set-Cookie':'session='+issued+'; Path=/; Secure; HttpOnly','X-MonitoRSS-Discord':'start'});
    }
    if (input.pathname !== prefix+'callback') return reply(404);
    const params = input.searchParams;
    const recordId = stateId(params.get('state'));
    const source = pending.get(recordId);
    if (!source || source.sessionDigest !== digest(session) || params.getAll('state').length !== 1) return reply(403);
    if (source.subjectHash && source.subjectHash !== subjectHash) return reply(403);
    pending.delete(recordId);
    if (params.get('error') === 'access_denied') return reply(403);
    if (params.size !== 2 || params.getAll('code').length !== 1 || !(params.get('code') || '').trim()) return reply(400);
    const callback = await invoke('/api/v1/discord/callback-v2'+input.search,session);
    const issued = responseSession(callback);
    if (callback.statusCode !== 303 || callback.headers.location !== origin.origin+destination || !issued) return reply(403);
    const check = await invoke(profile,issued);
    if (check.statusCode !== 200) return reply(403);
    const verified = check.json().result;
    if (typeof verified?.id !== 'string' || typeof verified.discordUserId !== 'string' ||
        digest(verified.id) !== source.nativeHash || digest(verified.discordUserId) !== source.discordHash) return reply(403);
    return reply(303,{'Location':origin.origin+destination,'Set-Cookie':'session='+issued+'; Path=/; Secure; HttpOnly','X-MonitoRSS-Discord':'linked'});
  };
}

module.exports = {createExistingAccountFlow,sessionValue,destination};
