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
                 ('AUTHENTIK_UPSTREAM_IP', '100.64.0.20\n}'), ('SSO_HOST', 'sso.example.com|.*'),
                 ('SSO_HOST', 'sso.example.com\nallow'), ('ANUBIS_PROTECTED_DOMAIN', '*.example.com'),
                 ('AUTHENTIK_UPSTREAM_PORT', '65536'), ('AUTHENTIK_UPSTREAM_PORT', '443 accept'),
                 ('AUTHENTIK_TLS_INSECURE', 'yes')]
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

    def test_render_preserves_scope_and_unchanged_mount_inode(self):
        with tempfile.TemporaryDirectory() as temp:
            output = Path(temp)
            render(self.values, output)
            policy = (output / 'policy/icpm-web.nft').read_text()
            self.assertIn('ip daddr 192.0.2.10 tcp dport 443 accept', policy)
            self.assertIn('policy drop', policy)
            anubis = (output / 'anubis/botPolicies.json').read_text()
            self.assertIn('^sso[.]proxy[.]example[.]com[.]?(?::443)?$', anubis)
            caddy = output / 'authentik-outpost.Caddyfile'
            self.assertNotIn('tls_insecure_skip_verify', caddy.read_text())
            inode = caddy.stat().st_ino
            render(self.values, output)
            self.assertEqual(inode, caddy.stat().st_ino)
            render({**self.values, 'AUTHENTIK_TLS_INSECURE': 'true'}, output)
            self.assertIn('tls_insecure_skip_verify', caddy.read_text())

class SingleEnvTests(unittest.TestCase):
    def test_compose_maps_credentials_without_cross_instance_leaks(self):
        pairs = {}
        for prefix in ('ICPM', 'PCPM'):
            for key in ('SESSION_SECRET', 'ADMIN_USERNAME', 'ADMIN_PASSWORD', 'OAUTH_CLIENT_ID', 'OAUTH_CLIENT_SECRET', 'GEOIPUPDATE_ACCOUNT_ID', 'GEOIPUPDATE_LICENSE_KEY'):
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
                for key in ('SESSION_SECRET', 'ADMIN_USERNAME', 'ADMIN_PASSWORD', 'OAUTH_CLIENT_ID', 'OAUTH_CLIENT_SECRET'):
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

class KeycloakOnlyTests(unittest.TestCase):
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

    def test_requires_explicit_mode_and_complete_oidc_configuration(self):
        result = self.generate('--use-policy-templates')
        self.assertNotEqual(result.returncode, 0)
        self.assertIn('Missing site setting: AUTHENTIK_UPSTREAM_IP', result.stderr)
        cases = [(key, '') for key in self.oidc]
        cases.extend([('ICPM_VERIFIED_OIDC_ISSUER', 'http://sso.example.invalid'),
                      ('PCPM_VERIFIED_OIDC_ISSUER', 'https://unrelated.example.invalid/realms/fixture'),
                      ('PCPM_VERIFIED_OIDC_JWKS_URI', 'https://fixture@example.invalid/certs'),
                      ('ICPM_VERIFIED_OIDC_PROVIDER_ID', ' '),
                      ('AUTHENTIK_UPSTREAM_PORT', '10443')])
        for key, value in cases:
            with self.subTest(key=key):
                result = self.generate('--keycloak-only', '--use-policy-templates', overrides={key: value})
                self.assertNotEqual(result.returncode, 0)
                self.assertNotIn('fixture@example.invalid', result.stderr + result.stdout)
                self.assertFalse(self.output.exists())

    def test_renders_only_required_files_and_preserves_the_retained_tree(self):
        shared = self.root / 'shared'
        render(settings(ROOT / '.env.example', environ={}), shared)
        def contents(directory):
            return {str(path.relative_to(directory)): path.read_bytes() for path in directory.rglob('*') if path.is_file()}
        before = contents(shared)
        policies = self.root / 'policies'
        result = self.command('python3', 'scripts/init-netguard-policies.py', '--keycloak-only',
                              '--env-file', str(self.site), '--policy-dir', str(policies))
        self.assertEqual(result.returncode, 0, result.stderr)
        result = self.generate('--keycloak-only', '--policy-dir', str(policies))
        self.assertEqual(result.returncode, 0, result.stderr)
        expected = before.copy()
        expected.pop('authentik-outpost.Caddyfile')
        actual = contents(self.output)
        anubis = 'anubis/botPolicies.json'
        policy = json.loads(expected.pop(anubis))
        policy['bots'] = [rule for rule in policy['bots'] if rule['name'] not in
                          ('authentik-oidc-protocol', 'authentik-public-static')]
        self.assertEqual(json.loads(actual.pop(anubis)), policy)
        self.assertEqual(actual, expected)
        self.output = shared
        result = self.generate('--keycloak-only', '--use-policy-templates')
        self.assertNotEqual(result.returncode, 0)
        self.assertIn('Refusing to overwrite', result.stderr)
        self.assertEqual(contents(shared), before)

    def test_overlay_changes_only_the_relay_and_legacy_credentials(self):
        def model(*files):
            flags = [arg for file in files for arg in ('-f', file)]
            result = self.command('docker', 'compose', '--env-file', str(self.site), '-f', 'compose.yaml',
                                  *flags, '--profile', '*', 'config', '--no-env-resolution', '--format', 'json')
            self.assertEqual(result.returncode, 0, result.stderr)
            return json.loads(result.stdout)
        for base in ([], ['compose.release.yaml']):
            expected = model(*base)
            services = expected['services']
            del services['pcpm-authentik-relay'], services['pcpm-web']['depends_on']['pcpm-authentik-relay']
            for app in ('icpm-web', 'pcpm-web'):
                for key in ('OAUTH_ISSUER', 'OAUTH_CLIENT_ID', 'OAUTH_CLIENT_SECRET'):
                    del services[app]['environment'][key]
            for boot in ([], ['compose.keycloak.yaml']):
                actual = model(*base, 'compose.keycloak-only.yaml', *boot)
                self.assertEqual(actual, expected)

    def test_keycloak_only_unit_keeps_both_sides_of_the_service_lifecycle_in_sync(self):
        units = ROOT / 'deployment/systemd'
        original = (units / 'netguard-compose@cpm.service.d/60-cpm.conf').read_text()
        alternate = (units / '60-cpm-keycloak-only.conf.example').read_text()
        self.assertEqual(alternate.count(' -f compose.keycloak-only.yaml'), 2)
        self.assertEqual(alternate.count('scripts/render-config.py --keycloak-only'), 1)
        self.assertEqual(alternate.replace(' -f compose.keycloak-only.yaml', '')
                         .replace('scripts/render-config.py --keycloak-only', 'scripts/render-config.py'), original)

if __name__ == '__main__': unittest.main()
