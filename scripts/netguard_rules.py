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


def compile_template(content):
    lines = []
    chain = None
    for line in content.splitlines(keepends=True):
        opening = re.fullmatch(r'    chain (\w+) \{\n', line)
        if opening:
            chain = opening[1]
        elif line == '    }\n':
            chain = None
        elif line.lstrip().startswith('netguard '):
            directive = line.strip().removeprefix('netguard ')
            if chain not in ('input', 'output') or not directive.startswith(f'{chain} allow '):
                raise ValueError('NetGuard directive outside matching filter chain')
            line = '        ' + compile_allow(directive) + '\n'
        lines.append(line)
    return ''.join(lines)
