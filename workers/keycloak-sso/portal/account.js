export async function verifiedUser(oidc) {
    await oidc.updateToken(30);
    const { acr, sub } = oidc.idTokenParsed ?? {};
    const assurance = typeof acr === 'string' && /^\d+$/.test(acr) ? Number(acr) : acr;
    if (!Number.isSafeInteger(assurance) || assurance < 2) {
        throw new Error('Additional authentication required');
    }
    if (!sub || sub !== oidc.subject) throw new Error('Session subject changed');
    const info = await oidc.loadUserInfo();
    if (sub !== oidc.subject || info.sub !== sub) throw new Error('Session subject changed');
    return info;
}

export function accountView(root) {
    const welcome = root.querySelector('#welcome');
    const username = root.querySelector('#username');
    const account = root.querySelector('#account-console');
    const actions = root.querySelector('.account-actions');

    function show(info, realm) {
        // A missing username must not expose an email address or a subject identifier.
        const name = typeof info.preferred_username === 'string' ? info.preferred_username.trim() : '';
        username.textContent = name;
        welcome.hidden = !name;
        account.href = '/realms/' + encodeURIComponent(realm) + '/account/';
        actions.hidden = false;
    }

    function clear() {
        actions.hidden = true;
        account.removeAttribute('href');
        welcome.hidden = true;
        username.textContent = '';
    }

    return { show, clear };
}
