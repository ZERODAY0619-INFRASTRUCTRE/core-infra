'use strict';

const tls = require('node:tls');
const {createRequire} = require('node:module');
const {Agent} = createRequire('/usr/src/app/package.json')('undici');
const host = 'discord.com';
const allowedGroups = 'X25519MLKEM768:secp521r1';

function discordDispatcher(socketPath, groups = allowedGroups) {
  if (![allowedGroups,'X25519MLKEM768','secp521r1'].includes(groups)) {
    throw Error('TLS group outside the configured policy');
  }
  return new Agent({
    connections: 2,
    connect(options, callback) {
      if (options.protocol !== 'https:' || options.hostname !== host || (options.port && Number(options.port) !== 443)) {
        return callback(Error('Destination outside the Discord connection policy'));
      }
      const socket = tls.connect({path:socketPath,servername:host,minVersion:'TLSv1.3',maxVersion:'TLSv1.3',
        ecdhCurve:groups,rejectUnauthorized:true,ALPNProtocols:['http/1.1']});
      function failed(error) {
        socket.off('secureConnect',connected);
        callback(error);
      }
      function connected() {
        socket.off('error',failed);
        socket.setTimeout(0);
        callback(null,socket);
      }
      socket.once('error',failed);
      socket.once('secureConnect',connected);
      socket.setTimeout(6000,()=>socket.destroy(Error('Discord TLS handshake timed out')));
    }
  });
}
module.exports = {discordDispatcher,allowedGroups};
