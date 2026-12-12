'use strict';

const dns=require('node:dns');
const net=require('node:net');
const fs=require('node:fs');
const {createRequire}=require('node:module');
const load=createRequire('/usr/src/app/package.json');
const {Agent,buildConnector}=load('undici');
const ipaddr=load('ipaddr.js');
const groups='X25519MLKEM768:secp521r1';
const tlsPolicy={minVersion:'TLSv1.3',maxVersion:'TLSv1.3',ecdhCurve:groups,rejectUnauthorized:true};
const userOrigin='http://user-feeds.invalid';
const fetchOrigin='http://feed-requests.invalid';

function discordRestAgent() {
  // The SDK consumes Undici 6's dispatcher callbacks. The application uses Undici 8 for its other clients.
  const sdkRequire = createRequire(load.resolve('@discordjs/rest'));
  const sdkHttp = sdkRequire('undici');
  const connect = sdkHttp.buildConnector({...tlsPolicy, socketPath: '/discord/discord.sock'});
  return new sdkHttp.Agent({
    connections: 4,
    connect(options, callback) {
      if (options.protocol !== 'https:' || options.hostname !== 'discord.com' ||
          (options.port && Number(options.port) !== 443)) {
        return callback(Error('Destination outside the Discord connection policy'));
      }
      return connect(options, callback);
    }
  });
}

function peerName(kind) {
  const hostname = process.env['MONITORSS_' + kind.toUpperCase() + '_NAME'];
  if (!hostname || !/^[a-z0-9-]+(?:\.[a-z0-9-]+)*$/i.test(hostname)) throw Error('Missing TLS peer name');
  return hostname;
}

function peer(kind){
  const base='/identity/'+kind+'/';
  return {...tlsPolicy,servername:peerName(kind),ca:fs.readFileSync(base+'ca.pem'),
    cert:fs.readFileSync(base+'client.pem'),key:fs.readFileSync(base+'client.key')};
}

function brokerOptions(connectionString) {
  const uri=new URL(connectionString);
  if(!['amqp:','amqps:'].includes(uri.protocol))throw Error('Invalid broker configuration');
  uri.protocol='amqps:';uri.hostname=peerName('broker');uri.port='5671';
  return {url:uri.href,connectionOptions:{...peer('broker'),path:'/broker/broker.sock'}};
}

function stockBroker(connectionString) {
  const {Connection}=load('rabbitmq-client');
  const {url,connectionOptions}=brokerOptions(connectionString);
  return new Connection({url,socket:{path:connectionOptions.path},tls:connectionOptions,connectionTimeout:5000,acquireTimeout:7000});
}

async function cacheClient(connectionString){
  const value=new URL(connectionString);
  if(!['redis:','rediss:'].includes(value.protocol)||!/^\/(\d+)?$|^$/.test(value.pathname))throw Error('Invalid cache configuration');
  const {createClient}=load('redis');
  const client=createClient({socket:{...peer('cache'),path:'/egress/cache.sock',tls:true,connectTimeout:5000,
      reconnectStrategy:attempt=>Math.min(1500,150+attempt*200)},
    username:value.username?decodeURIComponent(value.username):undefined,
    password:value.password?decodeURIComponent(value.password):undefined,database:Number(value.pathname.slice(1)||0)});
  client.on('error',()=>{});
  await client.connect();
  if(await client.ping()!=='PONG')throw Error('Cache health check failed');
  return client;
}

function postgresUri(raw){
  const uri=new URL(raw);
  if(!['postgres:','postgresql:'].includes(uri.protocol))throw Error('Invalid PostgreSQL configuration');
  for(const key of ['host','hostaddr','ssl','sslmode','sslcert','sslkey','sslrootcert'])uri.searchParams.delete(key);
  uri.hostname='localhost';uri.searchParams.set('host','/pg');
  if(load('pg-connection-string').parse(uri.href).host!=='/pg')throw Error('PostgreSQL Unix socket is required');
  return uri.href;
}

function publicAddress(address){
  try{return ipaddr.process(address).range()==='unicast';}catch{return false;}
}
function publicLookup(hostname,options,callback){
  dns.lookup(hostname,{all:true,family:options.family||0},(error,rows)=>{
    if(error)return callback(error);
    const usable=rows.filter(row=>publicAddress(row.address));
    if(!usable.length)return callback(Error('Feed source requires a public address'));
    if(options.all)return callback(null,usable);
    return callback(null,usable[0].address,usable[0].family);
  });
}

function dispatcher(role){
  const routes=new Map();
  if(role==='main')routes.set(userOrigin,buildConnector({socketPath:'/upstream/user/user.sock'}));
  if(role==='main'||role==='user')routes.set(fetchOrigin,buildConnector({socketPath:'/upstream/fetch/fetch.sock'}));
  if(role==='main'||role==='user')routes.set('https://discord.com',buildConnector({...tlsPolicy,socketPath:'/discord/discord.sock'}));
  const internet=buildConnector({...tlsPolicy,lookup:publicLookup});
  return new Agent({connections:4,connect(opts,callback){
    let url;
    try{url=new URL(opts.protocol+'//'+opts.host);}catch{return callback(Error('Invalid destination'));}
    const selected=routes.get(url.origin);
    if(selected)return selected(opts,callback);
    if(role!=='fetch'||url.protocol!=='https:')return callback(Error('Destination outside the feed connection policy'));
    const host=url.hostname.replace(/^\[|\]$/g,'');
    if(net.isIP(host)&&!publicAddress(host))return callback(Error('Feed source requires a public address'));
    return internet(opts,callback);
  }});
}

module.exports={peerName,userOrigin,fetchOrigin,brokerOptions,stockBroker,cacheClient,postgresUri,dispatcher,discordRestAgent};
