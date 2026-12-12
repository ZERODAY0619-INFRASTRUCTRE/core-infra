'use strict';

// Run one role per process in the pinned monolith image, behind a private Unix listener.
const {AsyncLocalStorage} = require('node:async_hooks');
const fs = require('node:fs');
const http = require('node:http');
const {createRequire} = require('node:module');
const load = createRequire('/usr/src/app/package.json');
const {createExistingAccountFlow, sessionValue} = require('./monitorss-native-flow.cjs');
const {editorHandler} = require('./native-editor.cjs');
const socketPath = '/incoming/api.sock';
const databaseSocket = '/database/mongo.sock';
const health = '/api/v1/health';
const reads = new Set([health, '/', '/api/v1/users/@me', '/api/v1/user-feeds']);
const edits = new AsyncLocalStorage();

function disabled() {
  throw Error('Operation unavailable on the read-only API');
}

function configuration(role, settings, network) {
  const origin = new URL(settings.origin);
  if (origin.protocol !== 'https:' || origin.origin !== settings.origin ||
      !/^[a-zA-Z0-9_-]+$/.test(settings.database || '') || !settings.session_secret ||
      !settings.session_salt || !/^\d{15,22}$/.test(settings.discord_client_id || '') ||
      !settings.discord_client_secret) throw Error('Invalid private settings');
  const editing = role === 'editor';
  const values = {
    ...settings.defaults,
    NODE_ENV: 'production',
    BACKEND_API_SESSION_SECRET: settings.session_secret,
    BACKEND_API_SESSION_SALT: settings.session_salt,
    BACKEND_API_SESSION_COOKIE_SECURE: 'true',
    BACKEND_API_MONGODB_URI: 'mongodb://' + encodeURIComponent(databaseSocket) + '/' + settings.database,
    BACKEND_API_LOGIN_REDIRECT_URI: origin.origin,
    BACKEND_API_DISCORD_REDIRECT_URI: origin.origin + '/api/v1/discord/callback-v2',
    BACKEND_API_DISCORD_API_BASE_URL: 'https://discord.com/api/v9',
    BACKEND_API_DISCORD_CLIENT_ID: settings.discord_client_id,
    BACKEND_API_DISCORD_CLIENT_SECRET: settings.discord_client_secret,
    BACKEND_API_FEED_REQUESTS_API_HOST: editing ? network.fetchOrigin : 'https://disabled.invalid',
    BACKEND_API_USER_FEEDS_API_HOST: editing ? network.userOrigin : 'https://disabled.invalid',
    BACKEND_API_RABBITMQ_BROKER_URL: editing ? 'amqps://' + network.peerName('broker') : 'amqp://disabled.invalid',
    BACKEND_API_FEED_USER_AGENT: settings.user_agent || 'MonitoRSS API',
  };
  // The upstream configuration schema requires these fields even for a login-only process.
  for (const field of ['DISCORD_BOT_TOKEN', 'FEED_REQUESTS_API_KEY', 'USER_FEEDS_API_KEY']) {
    const key = 'BACKEND_API_' + field;
    if (editing && !settings.editor_settings?.[key]) throw Error('Missing editor configuration');
    values[key] = editing ? settings.editor_settings[key] : 'unused-in-read-only-mode';
  }
  Object.assign(process.env, values);
  return {origin, config: load('./dist/config').loadConfig()};
}

async function start(role) {
  if (!['login', 'editor'].includes(role)) throw Error('Expected login or editor');
  process.umask(0o077);
  const settings = JSON.parse(fs.readFileSync('/settings/app.json', 'utf8'));
  const network = role === 'editor' ? require('./editor-connections.cjs') : require('./discord-unix.cjs');
  const dispatcher = role === 'editor' ? network.dispatcher('main') : network.discordDispatcher('/discord/discord.sock');
  load('undici').setGlobalDispatcher(dispatcher);
  const {origin, config} = configuration(role, settings, network);
  load('./dist/infra/dayjs-locales');
  const mongoose = load('mongoose');
  const {createContainer} = load('./dist/container');
  const {createApp} = load('./dist/app');
  const socket = fs.statSync(databaseSocket);
  if (!socket.isSocket() || socket.uid !== process.getuid()) throw Error('Unexpected database socket');
  mongoose.set('autoIndex', false);
  mongoose.set('autoCreate', false);
  mongoose.plugin(schema => {
    schema.pre(['save', 'insertMany', 'bulkWrite', 'deleteOne', 'deleteMany', 'updateOne',
      'updateMany', 'replaceOne', 'findOneAndDelete', 'findOneAndUpdate', 'findOneAndReplace'], () => {
      if (edits.getStore() !== true) disabled();
    });
    schema.pre('aggregate', function checkPipeline() {
      if (this.pipeline().some(stage => '$out' in stage || '$merge' in stage)) disabled();
    });
  });
  const db = mongoose.createConnection(config.BACKEND_API_MONGODB_URI, {
    directConnection: true, autoIndex: false, autoCreate: false, bufferCommands: false,
    maxPoolSize: 4, connectTimeoutMS: 3000, serverSelectionTimeoutMS: 3500,
  });
  await db.asPromise();
  const ping = () => db.db.command({ping: 1}, {timeoutMS: 3000});
  await ping();
  const reader = createContainer({config, mongoConnection: db, rabbitmq: {
    createPublisher: disabled, createConsumer: disabled,
  }});
  reader.authService.refreshToken = disabled;
  const binding = settings.owner_binding;
  const authorize = role === 'login' && createExistingAccountFlow(reader, origin, binding);
  const app = await createApp(reader);
  await app.ready();

  let broker, writerApp, discord, edit;
  if (role === 'editor') {
    discord = network.discordRestAgent();
    reader.discordApiService.rest.setAgent(discord);
    broker = network.stockBroker(settings.broker_url);
    broker.on('error', () => {});
    const probe = async () => (await broker.acquire()).close();
    await probe();
    const writer = createContainer({config, mongoConnection: db, rabbitmq: broker});
    writer.discordApiService.rest.setAgent(discord);
    writerApp = await createApp(writer);
    await writerApp.ready();
    edit = editorHandler(writerApp, writer, origin, binding, async req => {
      // The native PATCH can persist changes before reporting a failed publication.
      if (req.method === 'PATCH' && /^\/api\/v1\/user-feeds\/[a-f0-9]{24}(?:\?|$)/i.test(req.url)) await probe();
    });
  }

  const server = http.createServer({requestTimeout: 8000, headersTimeout: 5000, maxHeaderSize: 16384}, (req, res) => {
    const reject = status => {
      if (res.headersSent) return res.destroy();
      res.writeHead(status, {'Cache-Control': 'private, no-store'});
      res.end();
    };
    if (req.headers.host !== origin.host) return reject(400);
    const path = req.url.split('?', 1)[0];
    if (edit && path === '/migration/editor') {
      const target = req.headers['x-monitorss-target'];
      if (typeof target !== 'string' || !target.startsWith('/')) return reject(400);
      req.url = target;
      return void edits.run(true, () => edit(req, res)).catch(() => reject(503));
    }
    if (!['GET', 'HEAD'].includes(req.method)) return reject(405);
    if (authorize && ['/migration/discord/owner-start', '/migration/discord/callback'].includes(path)) {
      if (req.method !== 'GET') return reject(405);
      return void authorize(app, req.url, sessionValue(req.headers.cookie), res,
        req.headers['x-monitorss-subject']).catch(() => reject(502));
    }
    if (!reads.has(path) || (role === 'login' && path !== health)) return reject(404);
    req.headers = {host: origin.host, 'x-forwarded-proto': 'https', accept: req.headers.accept || '*/*',
      ...(req.headers.cookie ? {cookie: req.headers.cookie} : {})};
    res.setHeader('Cache-Control', 'private, no-store');
    app.routing(req, res);
  });
  await new Promise((resolve, reject) => server.once('error', reject).listen(socketPath, resolve));
  fs.chmodSync(socketPath, 0o660);
  let closing = false;
  async function shutdown(status) {
    if (closing) return;
    closing = true;
    clearInterval(timer);
    setTimeout(() => process.exit(1), 8000).unref();
    await new Promise(resolve => server.close(resolve));
    await app.close();
    await writerApp?.close();
    await broker?.close();
    await discord?.close();
    await dispatcher.close();
    await db.close();
    process.exit(status);
  }
  let failures = 0;
  const timer = setInterval(async () => {
    try {
      await ping();
      failures = 0;
    } catch {
      if (++failures >= 2) await shutdown(1);
    }
  }, 8000);
  process.once('SIGTERM', () => void shutdown(0));
  process.once('SIGINT', () => void shutdown(0));
  console.log('MonitoRSS API ready', role);
}

if (require.main === module) {
  start(process.argv[2]).catch(() => {
    console.error('MonitoRSS API startup failed');
    process.exit(1);
  });
}
