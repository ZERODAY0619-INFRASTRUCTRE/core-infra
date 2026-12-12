'use strict';

const fs=require('node:fs');
const {createRequire}=require('node:module');
const load=createRequire('/usr/src/app/package.json');
const network=require('./editor-connections.cjs');
const role=process.argv[2];
let stage='configuration';
if(!['user','fetch'].includes(role))throw Error('Unknown editor API service');

async function start(){
  process.umask(0o007);
  const conf=JSON.parse(fs.readFileSync('/settings/app.json','utf8'));
  if(conf.role!==role||!conf.apiKey)throw Error('Incomplete API configuration');
  const agent=network.dispatcher(role);
  load('undici').setGlobalDispatcher(agent);
  stage='database';
  const sql=load(role==='user'?'./dist/src/stores/postgres':'./dist/stores/postgres');
  const pool=sql.initPool(network.postgresUri(conf.postgres),{max:4});
  pool.options.max=4;
  const check=await pool.query('select inet_server_addr() is null as local');
  if(check.rows[0]?.local!==true)throw Error('Private database transport required');
  stage='cache';
  const redis=await network.cacheClient(conf.redis);
  stage='stock router';
  let app;
  const sock='/incoming/'+role+'.sock';
  if(role==='fetch'){
    const cache=load('./dist/cache-storage/cache-storage').createCacheStorageService(redis);
    const store=load('./dist/stores/postgres/partitioned-requests-store').createPartitionedRequestsStore(pool);
    const objects=load('./dist/object-file-storage/object-file-storage').createObjectFileStorageService(conf.objectStorage||{});
    const fetcher=load('./dist/feed-fetcher/feed-fetcher').createFeedFetcherService({defaultUserAgent:conf.userAgent,
      requestTimeoutMs:conf.timeout,objectFileStorage:objects,cacheStorage:cache,partitionedRequestsStore:store});
    const limiter=load('./dist/host-rate-limiter/host-rate-limiter').createHostRateLimiterService(cache);
    app=load('./dist/http/app').createApp({apiKey:conf.apiKey,feedFetcher:fetcher,partitionedRequestsStore:store,hostRateLimiter:limiter});
    await app.listen({path:sock});
  }else{
    if(!conf.fetchApiKey)throw Error('Missing feed service authentication');
    Object.assign(process.env,{USER_FEEDS_API_KEY:conf.apiKey,USER_FEEDS_FEED_REQUESTS_API_KEY:conf.fetchApiKey});
    const bootstrap=fs.readFileSync('/usr/src/app/dist/index.js','utf8');
    for(const locale of bootstrap.matchAll(/^require\("(dayjs\/locale\/[a-z0-9-]+)"\);$/gm))load(locale[1]);
    const parsed=load('./dist/src/stores/redis').createRedisParsedArticlesCacheStore(redis);
    let discord;
    // The producer is only needed when an authenticated user explicitly asks the native app to send a test.
    async function getDiscord(){
      if(!discord){
        const client=load('./dist/src/delivery').createSynzenDiscordRestClient({
          rabbitmqUri:network.brokerOptions(conf.broker),clientId:conf.discordClientId,botToken:conf.discordBotToken});
        discord=client.initialize().then(()=>client).catch(err=>{discord=undefined;throw err;});
      }
      return discord;
    }
    const ctx={deliveryRecordStore:sql.createPostgresDeliveryRecordStore(pool),articleFieldStore:sql.createPostgresArticleFieldStore(pool),
      responseHashStore:sql.createPostgresResponseHashStore(pool),parsedArticlesCacheStore:parsed,
      feedRequestsServiceHost:network.fetchOrigin+'/v1/feed-requests',
      discordClient:{enqueue:async(...args)=>(await getDiscord()).enqueue(...args),sendApiRequest:async(...args)=>(await getDiscord()).sendApiRequest(...args)}};
    app=await load('./dist/src/http/server').createHttpServer(ctx,sock);
  }
  fs.chmodSync(sock,0o660);
  console.log('EDITOR_API_READY '+role);
  let closing=false;
  async function shutdown(){
    if(closing)return;closing=true;
    const timeout=setTimeout(()=>process.exit(1),8000);timeout.unref();
    await app.close();await agent.close();redis.destroy();await sql.closePool();process.exit(0);
  }
  process.once('SIGTERM',()=>void shutdown());process.once('SIGINT',()=>void shutdown());
}
start().catch(e=>{
  console.error('EDITOR_API_FAILED '+role+' '+stage+' '+String(e.code||e.name).replace(/[^A-Z0-9_]/gi,'').slice(0,48));
  process.exit(1);
});
