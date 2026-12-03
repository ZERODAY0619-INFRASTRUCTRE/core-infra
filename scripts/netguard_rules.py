"""Compile NetGuard allow directives in place in an ordered nftables chain."""
from functools import lru_cache
from pathlib import Path
import re
import subprocess
import tempfile


@lru_cache(maxsize=128)
def compile_allow(directive):
    direction = directive.split()[0]
    with tempfile.TemporaryDirectory() as directory:
        policy = Path(directory) / 'rule.policy'
        policy.write_text(f'input default drop\noutput default drop\n{directive}\n')
        result = subprocess.run(['netguard', 'render', str(policy)], check=True,
                                capture_output=True, text=True)
    # Accept only the audited compiler layout. The surrounding native chain owns
    # defaults, state handling and hook order, which vary across namespaces.
    header = 'create table inet netguard {\n comment "Managed by NetGuard v1"\n'
    pattern = re.escape(header)
    for chain in ('input', 'output'):
        pattern += re.escape(f' chain {chain} {{\n type filter hook {chain} priority -150; policy drop;\n ct state established,related accept\n')
        if chain == direction:
            field = 'saddr' if chain == 'input' else 'daddr'
            interface = 'iifname' if chain == 'input' else 'oifname'
            pattern += rf' (ip {field} [0-9./]+ (?:tcp|udp) dport [0-9]+ accept|{interface} "lo" accept)\n'
        pattern += re.escape(' }\n')
    match = re.fullmatch(pattern + re.escape('}\n'), result.stdout)
    if not match:
        raise ValueError('Unexpected NetGuard compiler output')
    return match[1].replace('/32 ', ' ')


def compile_template(content, policy):
    defaults = {}
    rules = {'input': [], 'output': []}
    for line in policy.splitlines():
        directive = line.partition('#')[0].strip()
        if not directive:
            continue
        parts = directive.split()
        if len(parts) < 3 or parts[0] not in rules:
            raise ValueError('Unsupported CPM policy directive')
        chain = parts[0]
        if parts[1] == 'default' and parts[2:] in (['drop'], ['accept']) and chain not in defaults:
            defaults[chain] = parts[2]
        elif parts[1] == 'allow':
            rules[chain].append(compile_allow(' '.join(parts)))
        else:
            raise ValueError('Unsupported or duplicate CPM policy directive')
    if defaults.keys() != rules.keys():
        raise ValueError('Both filter chain defaults are required')
    for chain in rules:
        header = f'type filter hook {chain} priority -150; policy NETGUARD_DEFAULT;'
        start = content.index(header)
        end = content.index('    }\n', start)
        body = content[start:end]
        marker = '        NETGUARD_ALLOW\n'
        if body.count(marker) != 1:
            raise ValueError('Expected one allow block per filter chain')
        body = body.replace('NETGUARD_DEFAULT', defaults[chain]).replace(
            marker, ''.join(f'        {rule}\n' for rule in rules[chain]))
        content = content[:start] + body + content[end:]
    return content
