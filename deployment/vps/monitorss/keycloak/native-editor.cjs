'use strict';

const {createHash, timingSafeEqual} = require('node:crypto');
const editorGroup = process.env.MONITORSS_EDITOR_GROUP ?? 'role:feeds:edit';
const subjectPattern = /^[0-9a-f]{8}(?:-[0-9a-f]{4}){3}-[0-9a-f]{12}$/i;
const writeMethods = new Set(['POST','PUT','PATCH','DELETE']);

function matches(value, expected) {
  return typeof value === 'string' && timingSafeEqual(createHash('sha256').update(value).digest(), expected);
}

function editorHandler(app, container, origin, binding, beforeDispatch) {
  if (!/^[a-zA-Z0-9_.:-]{1,128}$/.test(editorGroup)) throw Error('Invalid editor group');
  for (const name of ['subject','native','discord']) {
    if (!/^[a-f0-9]{64}$/.test(binding[name])) throw Error('Incomplete MonitoRSS ownership binding');
  }
  const owner = Object.fromEntries(Object.entries(binding).map(([key,value]) => [key,Buffer.from(value,'hex')]));
  const respond = (res,status) => {
    res.writeHead(status,{'Cache-Control':'private, no-store','X-Content-Type-Options':'nosniff'});
    res.end();
  };

  return async function serve(req, res) {
    res.setHeader('Cache-Control','private, no-store');
    if (req.headers.host !== origin.host || !req.url.startsWith('/') || req.url.length>8704 ||
        /^\/\/|[#\\\x00-\x20]/.test(req.url) || /%2f|%2e|%5c/i.test(req.url.split('?',1)[0])) return respond(res,400);
    if (req.headers['x-monitorss-group'] !== editorGroup || !subjectPattern.test(req.headers['x-monitorss-subject'] || '') ||
        !matches(req.headers['x-monitorss-subject'],owner.subject)) return respond(res,403);
    if (!['GET','HEAD'].includes(req.method) && !writeMethods.has(req.method)) return respond(res,405);
    if (writeMethods.has(req.method) && (req.headers.origin !== origin.origin || req.headers['sec-fetch-site'] !== 'same-origin')) return respond(res,403);
    const path = new URL(req.url,origin).pathname;
    if (!(path==='/feeds'||path.startsWith('/feeds/')||path.startsWith('/assets/')||path.startsWith('/api/v1/'))) return respond(res,404);
    // Only the owner-bound Discord callback can admit a session. The stock logout revokes both tokens.
    if (/^\/api\/v1\/discord\/(?:login|callback)(?:[-/]|$)/.test(path)) return respond(res,404);
    if (path==='/api/v1/discord/logout' && (req.method!=='GET'||req.headers['sec-fetch-site']!=='same-origin'||
        (req.headers.origin && req.headers.origin!==origin.origin)))return respond(res,403);
    const cookies = (req.headers.cookie || '').split(';').map(v=>v.trim()).filter(v=>v.startsWith('session='));
    if (cookies.length !== 1) return respond(res,401);
    const parsed = app.parseCookie(cookies[0]);
    let token;
    try { token = app.decodeSecureSession(parsed.session)?.get('accessToken'); } catch { return respond(res,401); }
    if (!token?.discord?.id) return respond(res,401);
    if (!matches(token.discord.id,owner.discord)) return respond(res,403);
    const user = await container.userRepository.findByDiscordId(token.discord.id);
    if (!user || !matches(user.id,owner.native)) return respond(res,403);
    if ((user.sessionEpoch ?? 0) !== (token.sessionEpoch ?? 0)) return respond(res,401);
    if (beforeDispatch) {
      try {await beforeDispatch(req);} catch {return respond(res,503);}
    }
    // Only this private Unix listener accepts the gateway's identity. The native handlers keep their own feed permissions and token refresh.
    const forwarded = {host:origin.host,'x-forwarded-proto':'https',cookie:cookies[0]};
    for (const name of ['accept','accept-encoding','accept-language','content-type','content-length','origin','sec-fetch-site',
      'range','if-none-match','if-modified-since','if-match','if-unmodified-since']) {
      if (req.headers[name] !== undefined) forwarded[name] = req.headers[name];
    }
    req.headers = forwarded;
    app.routing(req,res);
  };
}

module.exports = {editorHandler};
