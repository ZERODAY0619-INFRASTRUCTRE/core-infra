"""Render the MonitoRSS redirect rules for review without calling Cloudflare."""

import json
import os
import re
from urllib.parse import urlsplit


def cookie(name, value):
    pair = f"{name}={value}"
    tests = [f'http.cookie eq "{pair}"', f'starts_with(http.cookie, "{pair};")']
    for separator in ("; ", ";"):
        tests.append(f'ends_with(http.cookie, "{separator}{pair}")')
        tests.append(f'http.cookie contains "{separator}{pair};"')
    return "(" + " or ".join(tests) + ")"


def rules(origin):
    host = urlsplit(origin).hostname
    if (not host or origin != "https://" + host or len(host) > 253
            or not re.fullmatch(r"[a-z0-9-]+(?:\.[a-z0-9-]+)+", host)):
        raise ValueError("Expected a canonical HTTPS origin without a path")
    path = "http.request.uri.path"
    read = 'http.request.method in {"GET" "HEAD"}'
    selected = cookie("__Host-monitorss-login", "keycloak")
    pending = cookie("__Secure-monitorss-discord-route", "v1")
    callback = "/api/v1/discord/callback-v2"
    prefix = origin + "/_sso/keycloak"

    def redirect(name, expression, target, status=302, preserve=False):
        return {
            "ref": "monitorss_" + name,
            "action": "redirect",
            "enabled": True,
            "expression": f'(http.host eq "{host}") and ({expression})',
            "action_parameters": {"from_value": {
                "status_code": status,
                "target_url": target,
                "preserve_query_string": preserve,
            }},
        }

    # Keep the Discord callback out of the general API rule, including when the marker is absent.
    application = " or ".join([
        f'({path} eq "/feeds" and {selected})',
        f'(starts_with({path}, "/feeds/") and {path} ne "/feeds/")',
        f'starts_with({path}, "/assets/")',
        f'(starts_with({path}, "/api/v1/") and {path} ne "{callback}")',
        f'({read} and {path} in {{"/settings" "/settings/" "/add-feeds" "/add-feeds/"}})',
    ])
    return [
        redirect("discord", f'http.request.method eq "GET" and {path} eq "{callback}" and {pending}',
                 {"value": prefix + "/check"}, preserve=True),
        redirect("canonical", f'{read} and {path} in {{"/" "/feeds/"}}', {"value": origin + "/feeds"}),
        redirect("login", f'{read} and {path} eq "/feeds" and not {selected}', {"value": prefix + "/provider"}),
        redirect("application", application, {"expression": f'concat("{prefix}/app", {path})'},
                 status=307, preserve=True),
    ]


if __name__ == "__main__":
    print(json.dumps(rules(os.environ["PUBLIC_ORIGIN"]), indent=2))
