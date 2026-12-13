import Keycloak from './keycloak.js';
import { accountView, verifiedUser } from './account.js';
import { clearDirectory, showDirectory } from './directory.js';

const portal = location.origin + '/portal/';
const realm = '__SERVICE_REALM__';
const oidc = new Keycloak({ url: location.origin, realm, clientId: '__PORTAL_CLIENT__' });
const status = document.querySelector('#status');
const account = accountView(document);
let revision = 0;

function reset(message) {
    revision++;
    account.clear();
    clearDirectory();
    status.textContent = message;
}

function unavailable() {
    reset('앱 목록을 불러오지 못했습니다. 새로고침해 주세요.');
}

async function refreshDirectory() {
    reset('앱 목록을 확인하고 있습니다.');
    const current = revision;
    try {
        const info = await verifiedUser(oidc);
        // A late response cannot restore a previous session or an outdated list.
        if (current !== revision) return;
        const count = showDirectory(info);
        account.show(info, realm);
        status.textContent = count ? '' : '이 계정에 등록된 앱 바로가기가 없습니다.';
    } catch {
        if (current === revision) unavailable();
    }
}

async function start() {
    const options = {
        pkceMethod: 'S256', responseMode: 'fragment', flow: 'standard',
        checkLoginIframe: false, redirectUri: portal, onLoad: 'login-required',
    };
    if (!await oidc.init(options)) throw new Error('Login required');
    document.addEventListener('visibilitychange', () => {
        if (document.hidden) reset('로그인을 확인하고 있습니다.');
        else if (oidc.authenticated) void refreshDirectory();
    });
    if (!document.hidden) await refreshDirectory();
}

document.querySelector('#logout').addEventListener('click', () => {
    reset('로그아웃하고 있습니다.');
    oidc.logout({redirectUri: portal + 'signed-out'}).catch(unavailable);
});
window.addEventListener('pagehide', () => reset('로그인을 확인하고 있습니다.'));
window.addEventListener('pageshow', event => {
    if (event.persisted) location.reload();
});
oidc.onAuthLogout = oidc.onTokenExpired = () => reset('로그인을 다시 확인하려면 새로고침해 주세요.');
await start().catch(unavailable);
