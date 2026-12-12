#!/usr/bin/env python3
"""Install missing CPM policies without overwriting operator changes."""
import argparse
import os
from pathlib import Path
import subprocess
import tempfile

from site_config import ROOT, settings

parser = argparse.ArgumentParser(description=__doc__)
parser.add_argument('--policy-dir', type=Path, default=Path('/etc/netguard'))
parser.add_argument('--env-file', type=Path, default=ROOT / '.env')
parser.add_argument('--keycloak-only', action='store_true', help='Check both OIDC providers without an Authentik relay.')
args = parser.parse_args()
try:
    values = settings(args.env_file, keycloak_only=args.keycloak_only)
except (ValueError, OSError) as error:
    raise SystemExit(str(error)) from None
args.policy_dir.mkdir(parents=True, exist_ok=True)
for template in sorted((ROOT / 'config/netguard').glob('*.policy.tmpl')):
    target = args.policy_dir / template.stem
    if target.exists():
        subprocess.run(['netguard', 'validate', str(target)], check=True)
        continue
    content = template.read_text().replace('@@PUBLIC_BIND_IP@@', values['PUBLIC_BIND_IP'])
    with tempfile.NamedTemporaryFile(dir=args.policy_dir, suffix='.policy.tmp', mode='w') as tmp:
        tmp.write(content)
        tmp.flush()
        subprocess.run(['netguard', 'validate', tmp.name], check=True)
        os.link(tmp.name, target)
