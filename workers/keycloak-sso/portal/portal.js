import Keycloak from './keycloak.js';

const root = location.origin + '/';
const portal = root + 'portal/';
const oidc = new Keycloak({ url: location.origin, realm: '__SERVICE_REALM__', clientId: '__PORTAL_CLIENT__' });
const status = document.querySelector('#status');
const directory = document.querySelector('.directory nav');
const apps = document.querySelector('#apps');
const search = document.querySelector('.search');
const query = document.querySelector('#query');
const noResults = document.querySelector('#no-results');
const footer = document.querySelector('.list-footer');
const resultCount = document.querySelector('#result-count');
const pages = document.querySelector('.pages');
const previous = document.querySelector('#previous');
const next = document.querySelector('#next');
const adminConsole = document.querySelector('#admin-console');
const logout = document.querySelector('#logout');

// Limit work per layout pass without limiting the number of authorized services.
const batchSize = 48;
let catalog = [];
let matches = [];
let starts = [0];
let end = 0;
let layout = '';

function reset(message) {
    catalog = [];
    matches = [];
    starts = [0];
    end = 0;
    layout = '';
    query.value = '';
    directory.hidden = true;
    directory.classList.remove('expanded');
    apps.classList.remove('filled','tall-row');
    search.hidden = footer.hidden = pages.hidden = noResults.hidden = true;
    resultCount.textContent = '';
    apps.replaceChildren();
    status.textContent = message;
    if (adminConsole) adminConsole.hidden = true;
    logout.hidden = true;
}

function entries(groups, paths) {
    if (groups === undefined) return [];
    if (!groups || typeof groups !== 'object' || Array.isArray(groups)) throw new Error('Invalid application groups');
    if (paths !== undefined && (!paths || typeof paths !== 'object' || Array.isArray(paths))) throw new Error('Invalid launch paths');
    const lists = Object.values(groups);
    if (lists.some(list => !Array.isArray(list))) throw new Error('Invalid application groups');
    const ids = new Set();
    // Validate the whole claim before showing any page, including off-screen links.
    return lists.flat().map((item, index) => {
        if (!item || typeof item.id !== 'string' || !/^[a-z0-9][a-z0-9-]{0,62}$/.test(item.id)
            || ids.has(item.id) || typeof item.name !== 'string' || !item.name.trim() || item.name.length > 128
            || typeof item.url !== 'string' || item.url.length > 2048 || /[\s\\?#\u0000-\u001f\u007f]/.test(item.url)) {
            throw new Error('Invalid application');
        }
        const address = new URL(item.url);
        if (address.protocol !== 'https:' || !address.hostname || address.username || address.password || address.port) {
            throw new Error('Invalid application address');
        }
        if (paths && Object.hasOwn(paths,item.id)) {
            const path=paths[item.id];
            if (typeof path!=='string' || path.length>512 || !/^\/(?:[a-zA-Z0-9_-]+\/)*[a-zA-Z0-9_-]+\/?$/.test(path)) {
                throw new Error('Invalid application launch path');
            }
            // MonitoRSS independently verifies the current editor session.
            if (item.id === 'monitorss') {
                if (address.pathname !== '__FEED_CHECK__' || path !== '/feeds') {
                    throw new Error('Unexpected MonitoRSS launch path');
                }
                address.pathname = '__FEED_EDITOR__';
            } else {
                address.pathname = path;
            }
        }
        ids.add(item.id);
        const name = item.name.trim();
        return {name, href: address.href, key: name.normalize().toLowerCase(), tint: String(index % 4)};
    });
}

function tile(item) {
    const anchor = document.createElement('a');
    anchor.href = item.href;
    anchor.textContent = item.name;
    anchor.referrerPolicy = 'no-referrer';
    anchor.rel = 'noreferrer';
    const mark = document.createElement('span');
    mark.className = 'app-mark';
    mark.setAttribute('aria-hidden', 'true');
    mark.dataset.initial = Array.from(item.name)[0];
    mark.dataset.tint = item.tint;
    anchor.prepend(mark);
    const row = document.createElement('li');
    row.append(anchor);
    return row;
}

function geometry() {
    return [directory.clientWidth, directory.clientHeight, apps.clientWidth, apps.clientHeight,
        getComputedStyle(directory).fontSize].join('/');
}

// Grid items stretch to the height of the tallest label in each row.
function wholeTiles() {
    const bottom = apps.getBoundingClientRect().bottom - parseFloat(getComputedStyle(apps).paddingBottom);
    let visible = 0;
    for (const row of apps.children) {
        if (row.getBoundingClientRect().bottom > bottom + 0.5) break;
        visible++;
    }
    return visible;
}

function render() {
    const offset = starts.at(-1);
    const count = matches.length;
    apps.classList.remove('filled','tall-row');
    noResults.hidden = count !== 0;
    footer.hidden = search.hidden && offset === 0;
    pages.hidden = false;
    apps.replaceChildren(...matches.slice(offset, offset + batchSize).map(tile));
    let visible = wholeTiles();
    if (footer.hidden && visible < count) {
        // A short viewport can need paging even with search hidden.
        footer.hidden = false;
        visible = wholeTiles();
    }
    if (count && !visible) {
        // At extreme zoom, allow the page to grow to fit a single unusually tall row.
        apps.classList.add('tall-row');
        visible = 1;
    }
    end = offset + visible;
    while (apps.childElementCount > visible) apps.lastElementChild.remove();
    apps.classList.toggle('filled', end < count && visible > 0);
    pages.hidden = offset === 0 && end === count;
    previous.disabled = offset === 0;
    next.disabled = end === count;
    const range = visible === 1 ? String(end) : `${offset + 1}–${end}`;
    resultCount.textContent = pages.hidden ? `${count}개` : `${range} / ${count}개`;
    layout = geometry();
}

function filter() {
    const term = query.value.trim().normalize().toLowerCase();
    matches = term ? catalog.filter(item => item.key.includes(term)) : catalog;
    starts = [0];
    render();
}
query.addEventListener('input', filter);
query.addEventListener('keydown', event => {
    if (event.key !== 'Escape' || event.isComposing || !query.value) return;
    event.preventDefault();
    query.value = '';
    filter();
});
function turnPage(forward) {
    if (forward) starts.push(end);
    else starts.pop();
    render();
    apps.querySelector('a')?.focus({preventScroll: true});
}
previous.addEventListener('click', () => turnPage(false));
next.addEventListener('click', () => turnPage(true));

// Reflow the current search when the viewport or font metrics change.
function reflow() {
    if (directory.hidden || layout === geometry()) return;
    const focused = apps.contains(document.activeElement);
    starts = [0];
    render();
    if (focused) apps.querySelector('a')?.focus({preventScroll: true});
}
const observer = new ResizeObserver(reflow);
observer.observe(directory);
observer.observe(apps);

async function display() {
    reset('앱 목록을 확인하고 있습니다.');
    await oidc.updateToken(30);
    const assurance = Number(oidc.idTokenParsed?.acr);
    if (!Number.isInteger(assurance) || assurance < 2) throw new Error('Additional authentication required');
    const info = await oidc.loadUserInfo();
    if (!oidc.subject || info.sub !== oidc.subject) throw new Error('Session subject changed');
    catalog = entries(info.sso_applications,info.sso_launch_paths);
    directory.hidden = catalog.length === 0;
    directory.classList.toggle('expanded', catalog.length > 4);
    search.hidden = catalog.length <= 8;
    status.textContent = catalog.length ? '' : '이 계정에 등록된 앱 바로가기가 없습니다.';
    // The master realm authenticates administrators independently of the service directory.
    if (adminConsole) adminConsole.hidden = false;
    logout.hidden = false;
    if (catalog.length) filter();
}

function unavailable() {
    reset('앱 목록을 불러오지 못했습니다. 새로고침해 주세요.');
}

logout.addEventListener('click', () => {
    reset('로그아웃하고 있습니다.');
    oidc.logout({redirectUri: portal + 'signed-out'}).catch(unavailable);
});
window.addEventListener('pagehide', () => reset('로그인을 확인하고 있습니다.'));
window.addEventListener('pageshow', event => {
    if (event.persisted) location.reload();
});
oidc.onTokenExpired = () => reset('로그인을 다시 확인하려면 새로고침해 주세요.');
try {
    const options = {pkceMethod: 'S256', responseMode: 'fragment', flow: 'standard',
                     checkLoginIframe: false, redirectUri: portal};
    options.onLoad = 'login-required';
    if (await oidc.init(options)) {
        await display();
    } else {
        unavailable();
    }
} catch {
    unavailable();
}
