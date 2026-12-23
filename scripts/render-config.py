#!/usr/bin/env python3
import argparse
import os
from pathlib import Path
from site_config import ROOT, check_keycloak_services, render, settings

parser = argparse.ArgumentParser(description='Render validated site configuration without printing values.')
parser.add_argument('--env-file', type=Path, default=ROOT / '.env')
parser.add_argument('--output', type=Path, default=ROOT / 'deployment/generated')
parser.add_argument('--policy-dir', type=Path, default=Path('/etc/netguard'))
parser.add_argument('--use-policy-templates', action='store_true', help='Use repository policy templates for offline checks.')
args = parser.parse_args()
try:
    values = settings(args.env_file)
    check_keycloak_services(args.env_file, os.environ, values['SSO_HOST'])
    count = render(values, args.output, None if args.use_policy_templates else args.policy_dir)
except (ValueError, OSError) as error:
    raise SystemExit(str(error)) from None
print(f'PASS: rendered {count} configuration files (values omitted)')
