import importlib.util
import json
import os
import shutil
import subprocess
from pathlib import Path
import tempfile
import unittest
from unittest.mock import patch

from site_config import ROOT, settings, render, validate

class SiteConfigTests(unittest.TestCase):
    def setUp(self):
        self.values = settings(ROOT / '.env.example', environ={})

    def test_rejects_invalid_settings_before_writing(self):
        cases = [('PUBLIC_BIND_IP', '0.0.0.0'), ('HOST_TAILNET_IP', '192.0.2.1'),
                 ('SSO_HOST', 'sso.example.com|.*'),
                 ('SSO_HOST', 'sso.example.com\nallow'), ('ANUBIS_PROTECTED_DOMAIN', '*.example.com')]
        with tempfile.TemporaryDirectory() as temp:
            output = Path(temp) / 'generated'
            for key, value in cases:
                with self.subTest(key=key, value=value), self.assertRaises(ValueError):
                    render({**self.values, key: value}, output)
                self.assertFalse(output.exists())

    def test_missing_and_duplicate_settings(self):
        with tempfile.TemporaryDirectory() as temp:
            path = Path(temp) / '.env'
            path.write_text('SSO_HOST=sso.example.com\n')
            with self.assertRaises(ValueError): settings(path, environ={})
            path.write_text((ROOT / '.env.example').read_text() + '\nSSO_HOST=other.proxy.example.com\n')
            with self.assertRaises(ValueError): settings(path, environ={})

    def test_literal_quotes_and_shell_precedence(self):
        with tempfile.TemporaryDirectory() as temp:
            path = Path(temp) / '.env'
            path.write_text((ROOT / '.env.example').read_text().replace('SSO_HOST=sso.proxy.example.com', "SSO_HOST='other.proxy.example.com'"))
            self.assertEqual(settings(path, environ={})['SSO_HOST'], 'other.proxy.example.com')
            self.assertEqual(settings(path, environ={'SSO_HOST': 'override.proxy.example.com'})['SSO_HOST'], 'override.proxy.example.com')

    def test_tailscale_management_routes(self):
        with tempfile.TemporaryDirectory() as temp:
            render({**self.values, 'METRICS_LISTEN_IP': '100.64.0.42'}, temp)
            rules = (Path(temp) / 'policy/tailscale.nft').read_text().splitlines()
        self.assertIn('define admin_address = 100.64.0.42', rules)
        self.assertIn('define admin_peers = 100.64.0.0/10', rules)
        self.assertIn('define admin_relay = 172.30.80.4', rules)
        for port, listener in ((3000, 22901), (3001, 22902)):
            scope = 'iifname "tailscale0" ip daddr $admin_address ip saddr $admin_peers'
            self.assertTrue(any(line.startswith(
                f'insert rule inet cpm prerouting {scope} tcp dport {port} counter redirect to :{listener} ')
                for line in rules))
            self.assertTrue(any(line.startswith(
                f'insert rule inet cpm input {scope} ct state new ct status dnat '
                f'ct original proto-dst {port} tcp dport {listener} counter accept ')
                for line in rules))
        self.assertIn('insert rule inet cpm forward iifname "tailscale0" ct status dnat ct state new '
                      'tcp dport 3000 counter drop comment "management-direct"', rules)
        self.assertIn('insert rule inet cpm prerouting ip daddr $admin_relay tcp dport 3001 '
                      'counter return comment "management-relay"', rules)
        self.assertIn('add chain inet cpm management_relay { type nat hook output priority -110; policy accept; }', rules)
        self.assertIn('add rule inet cpm management_relay oifname "lo" ip saddr $admin_relay '
                      'ip daddr $admin_relay tcp dport 3001 counter redirect to :26902 comment "management-relay"', rules)

    def test_render_preserves_scope_and_unchanged_mount_inode(self):
        with tempfile.TemporaryDirectory() as temp:
            output = Path(temp)
            render(self.values, output)
            policy = (output / 'policy/icpm-web.nft').read_text()
            self.assertIn('ip daddr 192.0.2.10 tcp dport 443 accept', policy)
            self.assertIn('policy drop', policy)
            anubis = (output / 'anubis/botPolicies.json').read_text()
            self.assertNotIn('@@', anubis)
            self.assertNotIn('authentik', anubis)
            self.assertFalse((output / 'authentik-outpost.Caddyfile').exists())
            inode = (output / 'policy/icpm-web.nft').stat().st_ino
            render(self.values, output)
            self.assertEqual(inode, (output / 'policy/icpm-web.nft').stat().st_ino)

class SingleEnvTests(unittest.TestCase):
    def test_compose_maps_credentials_without_cross_instance_leaks(self):
        pairs = {}
        for prefix in ('ICPM', 'PCPM'):
            for key in ('SESSION_SECRET', 'ADMIN_USERNAME', 'ADMIN_PASSWORD', 'GEOIPUPDATE_ACCOUNT_ID', 'GEOIPUPDATE_LICENSE_KEY'):
                pairs[prefix + '_' + key] = prefix.lower() + '-' + key.lower() + '-fixture-!hash#literal'
        pairs.update(TS_AUTHKEY='tailnet-fixture', ANUBIS_PRIVATE_KEY_HEX='anubis-fixture')
        example = (ROOT / '.env.example').read_text()
        keys = {line.split('=', 1)[0] for line in example.splitlines() if '=' in line and not line.startswith('#')}
        self.assertTrue(set(pairs) <= keys)
        with tempfile.TemporaryDirectory() as temp:
            env_file = Path(temp) / '.env'
            lines = []
            for line in example.splitlines():
                key = line.split('=', 1)[0]
                lines.append(key + "='" + pairs[key] + "'" if key in pairs else line)
            env_file.write_text('\n'.join(lines) + '\n')
            result = subprocess.run(['docker', 'compose', '--env-file', str(env_file), '-f', str(ROOT / 'compose.yaml'), '--profile', '*', 'config', '--format', 'json'], cwd=ROOT, env={k:v for k,v in os.environ.items() if k not in keys}, check=True, capture_output=True, text=True)
            services = json.loads(result.stdout)['services']
        for name, service in services.items():
            self.assertNotIn('env_file', service)
            env = service.get('environment', {})
            for prefix in ('ICPM', 'PCPM'):
                expected_service = prefix.lower()
                for key in ('SESSION_SECRET', 'ADMIN_USERNAME', 'ADMIN_PASSWORD'):
                    value = pairs[prefix + '_' + key]
                    if name == expected_service + '-web':
                        self.assertEqual(env[key], value)
                    else:
                        self.assertNotIn(value, env.values())
                for key in ('GEOIPUPDATE_ACCOUNT_ID', 'GEOIPUPDATE_LICENSE_KEY'):
                    value = pairs[prefix + '_' + key]
                    if name == expected_service + '-geoipupdate':
                        self.assertEqual(env[key], value)
                    else:
                        self.assertNotIn(value, env.values())
            if name == 'tailscale':
                self.assertEqual(env['TS_AUTHKEY'], pairs['TS_AUTHKEY'])
            else:
                self.assertNotIn(pairs['TS_AUTHKEY'], env.values())
            if name == 'pcpm-anubis':
                self.assertEqual(env['ED25519_PRIVATE_KEY_HEX'], pairs['ANUBIS_PRIVATE_KEY_HEX'])
            else:
                self.assertNotIn(pairs['ANUBIS_PRIVATE_KEY_HEX'], env.values())

class PublishScanTests(unittest.TestCase):
    def test_removed_secret_remains_detected_in_history(self):
        with tempfile.TemporaryDirectory() as temp:
            repo = Path(temp)
            (repo / 'scripts').mkdir()
            shutil.copy(ROOT / 'scripts/scan-publish.py', repo / 'scripts')
            app = repo / 'apps/caddy-proxy-manager'
            app.mkdir(parents=True)
            def git(where, *args):
                return subprocess.run(['git', *args], cwd=where, check=True, capture_output=True)
            for where in (repo, app):
                git(where, 'init')
                git(where, 'config', 'user.name', 'Fixture')
                git(where, 'config', 'user.email', 'fixture@example.invalid')
            (app / 'README').write_text('fixture')
            git(app, 'add', '.'); git(app, 'commit', '-m', 'fixture')
            (repo / '.gitignore').write_text('.env\napps/\n')
            token = 'fixture-sensitive-' + '7' * 32
            (repo / '.env').write_text('SESSION_SECRET=' + token)
            (repo / 'accidental.txt').write_text(token)
            git(repo, 'add', '.'); git(repo, 'commit', '-m', 'fixture')
            git(repo, 'rm', 'accidental.txt'); git(repo, 'commit', '-m', 'remove file')
            result = subprocess.run(['python3', str(repo / 'scripts/scan-publish.py')], cwd=repo, capture_output=True, text=True)
            self.assertEqual(result.returncode, 1)
            self.assertIn('infra:history:', result.stdout)
            self.assertNotIn(token, result.stdout + result.stderr)

class KeycloakTests(unittest.TestCase):
    def setUp(self):
        temp = tempfile.TemporaryDirectory()
        self.addCleanup(temp.cleanup)
        self.root = Path(temp.name)
        self.output = self.root / 'generated'
        self.site = self.root / 'site.env'
        self.environment = {key: os.environ[key] for key in ('PATH', 'HOME') if key in os.environ}
        issuer = 'https://sso.proxy.example.com/realms/fixture'
        self.oidc = {}
        for app in ('ICPM', 'PCPM'):
            prefix = app + '_VERIFIED_OIDC_'
            self.oidc.update({prefix+'PROVIDER_ID': app+'-provider', prefix+'AUDIENCE': app+'-client',
                              prefix+'ISSUER': issuer, prefix+'JWKS_URI': issuer+'/protocol/openid-connect/certs'})
        lines = (ROOT / '.env.example').read_text().splitlines()
        self.site.write_text('\n'.join(line for line in lines if not line.startswith('AUTHENTIK_')
                                         and '_VERIFIED_OIDC_' not in line)
                             + '\n' + ''.join(f'{key}={value}\n' for key, value in self.oidc.items()))

    def command(self, *args, overrides=None):
        return subprocess.run(args, cwd=ROOT, env={**self.environment, **(overrides or {})},
                              capture_output=True, text=True)

    def generate(self, *args, overrides=None):
        return self.command('python3', 'scripts/render-config.py', '--env-file', str(self.site),
                            '--output', str(self.output), *args, overrides=overrides)

    def test_requires_complete_oidc_configuration(self):
        cases = [(key, '') for key in self.oidc]
        cases.extend([('ICPM_VERIFIED_OIDC_ISSUER', 'http://sso.example.invalid'),
                      ('PCPM_VERIFIED_OIDC_ISSUER', 'https://unrelated.example.invalid/realms/fixture'),
                      ('PCPM_VERIFIED_OIDC_JWKS_URI', 'https://fixture@example.invalid/certs'),
                      ('ICPM_VERIFIED_OIDC_PROVIDER_ID', ' ')])
        for key, value in cases:
            with self.subTest(key=key):
                result = self.generate('--use-policy-templates', overrides={key: value})
                self.assertNotEqual(result.returncode, 0)
                self.assertNotIn('fixture@example.invalid', result.stderr + result.stdout)
                self.assertFalse(self.output.exists())

    def test_renders_without_relay_or_authentik_exceptions(self):
        shared = self.root / 'shared'
        render(settings(ROOT / '.env.example', environ={}), shared)
        def contents(directory):
            return {str(path.relative_to(directory)): path.read_bytes() for path in directory.rglob('*') if path.is_file()}
        policies = self.root / 'policies'
        result = self.command('python3', 'scripts/init-netguard-policies.py',
                              '--env-file', str(self.site), '--policy-dir', str(policies))
        self.assertEqual(result.returncode, 0, result.stderr)
        result = self.generate('--policy-dir', str(policies))
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertEqual(contents(self.output), contents(shared))
        self.assertNotIn('authentik-outpost.Caddyfile', contents(self.output))
        self.assertNotIn('authentik', (self.output / 'anubis/botPolicies.json').read_text())

    def test_base_compose_is_keycloak_only(self):
        flags = ['-f', 'compose.yaml']
        result = self.command('docker', 'compose', '--env-file', str(self.site), *flags,
                              '--profile', '*', 'config', '--no-env-resolution', '--format', 'json')
        self.assertEqual(result.returncode, 0, result.stderr)
        services = json.loads(result.stdout)['services']
        self.assertNotIn('pcpm-authentik-relay', services)
        self.assertNotIn('pcpm-authentik-relay', services['pcpm-web'].get('depends_on', {}))
        for app in ('icpm-web', 'pcpm-web'):
            environment = services[app]['environment']
            self.assertFalse(any(key in environment for key in ('OAUTH_ISSUER', 'OAUTH_CLIENT_ID', 'OAUTH_CLIENT_SECRET')))
            self.assertTrue(all(environment.get('INGRESSI_VERIFIED_OIDC_' + field)
                                for field in ('PROVIDER_ID', 'AUDIENCE', 'ISSUER', 'JWKS_URI')))

    def test_resolved_compose_config_requires_oidc_values(self):
        site = self.root / 'missing-oidc.env'
        site.write_text('\n'.join(line for line in (ROOT / '.env.example').read_text().splitlines()
                                   if '_VERIFIED_OIDC_' not in line) + '\n')
        result = self.command('docker', 'compose', '--env-file', str(site), '-f', 'compose.yaml',
                              '--profile', '*', 'config', '--quiet')
        self.assertNotEqual(result.returncode, 0)

    def test_render_allows_keycloak_protocol_paths_and_drops_stale_relay(self):
        output = self.root / 'rendered'
        output.mkdir()
        (output / 'authentik-outpost.Caddyfile').write_text('stale')
        render(settings(ROOT / '.env.example', environ={}), output)
        self.assertFalse((output / 'authentik-outpost.Caddyfile').exists())
        policy = json.loads((output / 'anubis/botPolicies.json').read_text())
        rules = {rule['name']: rule for rule in policy['bots']}
        self.assertIn('keycloak-oidc-protocol', rules)
        expression = rules['keycloak-oidc-protocol']['expression']
        self.assertIn('/realms/[^/]+/protocol/openid-connect/(token|userinfo|introspect|revoke|device)', expression)
        self.assertIn('/realms/[^/]+/protocol/openid-connect/certs', expression)
        self.assertIn('/realms/[^/]+/.well-known/openid-configuration', expression)
        self.assertNotIn('authentik', json.dumps(policy))

    def test_systemd_unit_uses_the_default_compose_files(self):
        unit = (ROOT / 'deployment/systemd/netguard-compose@cpm.service.d/60-cpm.conf').read_text()
        self.assertNotIn('keycloak-only', unit)
        self.assertFalse((ROOT / 'deployment/systemd/60-cpm-keycloak-only.conf.example').exists())

if __name__ == '__main__': unittest.main()
