"""Proxy challenge bodies must not be interpreted as valid alert or team arrays."""
REPLACEMENTS = (
    ('s=(a??[]).map(e=>e.name)', 's=(Array.isArray(a)?a:[]).map(e=>e.name)'),
    ('if(!d||!u)return d;', 'if(!Array.isArray(d))return [];if(!u)return d;'),
    ('error:p,refetch:g,canCreate:x', 'error:p??(d!=null&&!Array.isArray(d)?{message:"Unexpected alert response. Reload and retry."}:void 0),refetch:g,canCreate:x'),
)
def patch(source):
    for original, replacement in REPLACEMENTS:
        if source.count(original) != 1:
            raise ValueError(f'Expected exactly one patch target: {original}')
        source = source.replace(original, replacement)
    return source
