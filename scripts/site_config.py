"""Validated literal site settings for Compose and mounted configuration."""
import ipaddress
import json
import os
from pathlib import Path
import re
import subprocess
import tempfile
from urllib.parse import urlsplit

from netguard_rules import compile_template

ROOT = Path(__file__).resolve().parent.parent
KEYS = ('METRICS_SCRAPER_IP', 'METRICS_LISTEN_IP', 'PUBLIC_BIND_IP', 'HOST_TAILNET_IP',
        'SSO_HOST', 'ANUBIS_PROTECTED_DOMAIN')

def check_keycloak_services(env_file, environment, sso_host):
    # Validate Compose's effective values without exposing either service's credentials.
    result = subprocess.run([
        'docker', 'compose', '--env-file', str(Path(env_file).resolve()),
        '-f', str(ROOT / 'compose.yaml'),
        '--profile', '*', 'config', '--no-env-resolution', '--format', 'json',
    ], env=environment, capture_output=True)
    if result.returncode:
        raise ValueError('Check the Keycloak OIDC settings in compose.yaml and both sets of VERIFIED_OIDC settings')
    services = json.loads(result.stdout)['services']
    if 'pcpm-authentik-relay' in services:
        raise ValueError('Compose still defines an Authentik relay')
    for name in ('icpm-web', 'pcpm-web'):
        values = services[name]['environment']
        if any(key in values for key in ('OAUTH_ISSUER', 'OAUTH_CLIENT_ID', 'OAUTH_CLIENT_SECRET')):
            raise ValueError('Compose retained legacy OAuth settings for ' + name)
        for field in ('PROVIDER_ID', 'AUDIENCE', 'ISSUER', 'JWKS_URI'):
            value = values.get('INGRESSI_VERIFIED_OIDC_' + field) or ''
            if not value or any(char.isspace() or not char.isprintable() for char in value):
                raise ValueError('Invalid ' + name + ' VERIFIED_OIDC_' + field)
            if field in ('ISSUER', 'JWKS_URI'):
                try:
                    url = urlsplit(value)
                    if (url.scheme != 'https' or not url.hostname or url.port == 0
                            or any(char in value for char in '@?#\\')):
                        raise ValueError()
                except ValueError:
                    raise ValueError('Invalid HTTPS URL for ' + name + ' VERIFIED_OIDC_' + field) from None
                if field == 'ISSUER' and not value.startswith('https://' + sso_host + '/'):
                    raise ValueError('The ' + name + ' OIDC issuer must use SSO_HOST')

def settings(env_file, environ=None):
    values = {}
    # Parse only site keys. Compose reads credentials from the root .env.
    for line in Path(env_file).read_text().splitlines():
        key, sep, value = line.strip().partition('=')
        if sep and key.strip() in KEYS:
            key, value = key.strip(), value.strip()
            if len(value) >= 2 and value[0] == value[-1] and value[0] in "\"'":
                value = value[1:-1]
            if key in values:
                raise ValueError('Duplicate site setting: ' + key)
            values[key] = value
    environment = os.environ if environ is None else environ
    values.update({k: environment[k] for k in KEYS if k in environment})
    validate(values)
    return values

def validate(values):
    for key in KEYS:
        if not values.get(key):
            raise ValueError('Missing site setting: ' + key)
    for key in ('METRICS_SCRAPER_IP', 'METRICS_LISTEN_IP', 'PUBLIC_BIND_IP', 'HOST_TAILNET_IP'):
        try:
            address = ipaddress.IPv4Address(values[key])
            if address.is_unspecified or address.is_multicast or address.is_loopback or address.is_link_local or str(address) == '255.255.255.255':
                raise ValueError()
            if key in ('METRICS_SCRAPER_IP', 'METRICS_LISTEN_IP', 'HOST_TAILNET_IP') and address not in ipaddress.ip_network('100.64.0.0/10'):
                raise ValueError()
        except ValueError:
            raise ValueError('Invalid IPv4 setting: ' + key) from None
    for key in ('SSO_HOST', 'ANUBIS_PROTECTED_DOMAIN'):
        value = values[key]
        labels = value.split('.')
        if len(value) > 253 or len(labels) < 2 or not all(re.fullmatch(r'[a-z0-9](?:[a-z0-9-]{0,61}[a-z0-9])?', label) for label in labels):
            raise ValueError('Invalid lowercase DNS hostname: ' + key)
    if not values['SSO_HOST'].endswith('.' + values['ANUBIS_PROTECTED_DOMAIN']):
        raise ValueError('SSO_HOST must be under ANUBIS_PROTECTED_DOMAIN')

def render(values, output, policy_dir=None):
    validate(values)
    output = Path(output)
    # The relay was removed from the default mode; do not leave a stale artifact behind.
    stale = output / 'authentik-outpost.Caddyfile'
    if stale.is_file():
        stale.unlink()
    replacements = dict(values)
    replacements['SSO_HOST_REGEX'] = values['SSO_HOST'].replace('.', '[.]')
    rendered = []
    templates = ROOT / 'config/templates'
    for source in sorted(templates.rglob('*.tmpl')):
        relative = source.relative_to(templates).with_suffix('')
        content = source.read_text()
        for key, value in replacements.items():
            content = content.replace('@@' + key + '@@', value)
        if '@@' in content:
            raise ValueError('Unresolved template marker: ' + str(source.relative_to(ROOT)))
        if source.name.endswith('.nft.tmpl') and 'NETGUARD_DEFAULT' in content:
            name = 'cpm-' + source.name.removesuffix('.nft.tmpl') + '.policy'
            if policy_dir is None:
                policy = (ROOT / 'config/netguard' / (name + '.tmpl')).read_text()
                for key, value in replacements.items():
                    policy = policy.replace('@@' + key + '@@', value)
            else:
                policy = (Path(policy_dir) / name).read_text()
            content = compile_template(content, policy)
        rendered.append((relative, content))
    output.mkdir(parents=True, exist_ok=True, mode=0o700)
    for relative, content in rendered:
        target = output / relative
        target.parent.mkdir(parents=True, exist_ok=True)
        # Unchanged files keep their inode for existing read-only container mounts.
        if target.is_file() and target.read_text() == content:
            continue
        with tempfile.NamedTemporaryFile(mode='w', dir=target.parent, delete=False) as tmp:
            tmp.write(content)
            temp = Path(tmp.name)
        temp.chmod(0o644)
        temp.replace(target)
    return len(rendered)
