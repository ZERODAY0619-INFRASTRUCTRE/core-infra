#!/usr/bin/env python3
"""Exercise the actual metric relabel rules in an offline Prometheus container."""
import json
import os
from pathlib import Path
import re
import subprocess

ROOT = Path(__file__).resolve().parent
IMAGE = "prom/prometheus@sha256:d186bac2228c7c13e8e5f882c19239eaea083061282dc8e9586450fcea049bc9"
CONFIG = """global:
  scrape_interval: 1s
  scrape_timeout: 800ms
scrape_configs:
- job_name: continuum_router
  metrics_path: /metrics.txt
  static_configs:
    - targets: ['127.0.0.1:18081']
"""

# Both keys consume the same model. Merging their series would lose a counter.
SAMPLES = """
llm_tokens_total{api_key_id="fixture-first",backend="test",model="example",kind="prompt",outcome="completed",user_id="private",email="private"} 11
llm_tokens_total{api_key_id="fixture-second",backend="test",model="example",kind="prompt",outcome="completed"} 17
llm_tokens_total{api_key_id="fixture-first",backend="test",model="example",kind="completion",outcome="completed"} 7
llm_tokens_total{api_key_id="fixture-first",backend="test",model="example",kind="completion",outcome="cancelled"} 3
llm_tokens_total{api_key_id="fixture-first",backend="test",model="alternate",kind="prompt",outcome="completed"} 5
request_rejected_total{key_id="fixture-first",stage="auth"} 1
request_rejected_total{key_id="unattributed",stage="auth"} 4
api_key_info{api_key_id="fixture-first",email="private"} 1
http_requests_total{backend="test",endpoint="/v1/chat",method="POST",status_code="200"} 2
http_requests_total{backend="test",endpoint="/v1/models",method="GET",status_code="401"} 9
backend_healthy{backend="test",url="private"} 1
"""

SERVER = """
set -eu
cd /tmp
mkdir tsdb inputs
cat > config.yml <<'YAML'
{config}
YAML
cat > inputs/metrics.txt <<'METRICS'
{samples}
METRICS
/bin/promtool check config config.yml >&2
cat > interval.yml <<'CASES'
{cases}
CASES
/bin/promtool test rules interval.yml >&2
httpd -p 127.0.0.1:18081 -h /tmp/inputs
/bin/prometheus --config.file=config.yml --web.listen-address=127.0.0.1:19090 \\
  --storage.tsdb.path=/tmp/tsdb --log.level=warn >&2 &
pid=$!
trap 'kill "$pid" 2>/dev/null || true' EXIT
for n in $(seq 1 25); do
    if wget -qO - 'http://127.0.0.1:19090/api/v1/query?query=up' | grep -q '"1"'; then
        wget -qO - 'http://127.0.0.1:19090/api/v1/query?query=%7Bjob%3D%22continuum_router%22%7D'
        exit 0
    fi
    sleep 0.5
done
exit 1
"""


def interval_cases():
    """Use the actual panel expressions, including the new-series and reset paths."""
    dashboard = json.loads((ROOT / "continuum-usage.json").read_text())
    targets = {p["id"]: p["targets"][0]["expr"] for p in dashboard["panels"]
               if p["id"] in {11, 12, 13}}
    labels = 'job="continuum_router",instance="test"'
    def series(key, model, kind, values):
        fields = f'key_alias="{key}",model="{model}",kind="{kind}",outcome="completed",backend="test"'
        return {"series": "llm_tokens_total{" + labels + "," + fields + "}", "values": values}

    def expect(panel, total, key=".*", model=".*"):
        expr = targets[panel].replace("$__range", "1m")
        for field, value in (("key", key), ("model", model), ("outcome", ".*"), ("backend", ".*")):
            expr = expr.replace("$" + "{" + field + "}", value)
        return {"expr": expr, "eval_time": "1m", "exp_samples": [{"labels": "{}", "value": total}]}

    # The first counter predates monitoring, the second appears mid-window,
    # and the last resets. Identical subsequent samples must not add usage.
    return json.dumps({"evaluation_interval": "15s", "tests": [{
        "interval": "15s",
        "input_series": [
            {"series": "model_cache_size{" + labels + "}", "values": "1 1 1 1 1"},
            series("key-1", "first", "prompt", "58 87 116 116 116"),
            series("key-1", "first", "completion", "60 78 102 102 102"),
            series("key-1", "second", "prompt", "_ _ _ 159 159"),
            series("key-1", "second", "completion", "_ _ _ 90 90"),
            series("key-2", "first", "prompt", "3 10 2 4 4"),
        ],
        "promql_expr_test": [
            expect(11, 217, "key-1"), expect(12, 132, "key-1"),
            expect(13, 349, "key-1"), expect(13, 249, "key-1", "second"),
            expect(13, 11, "key-2"), expect(13, 360),
        ],
    }]}, separators=(",", ":"))


def check():
    job = (ROOT / "prometheus-job.yml").read_text()
    rules = job[job.index("  metric_relabel_configs:"):]
    script = SERVER.format(config=CONFIG + rules, samples=SAMPLES.strip(), cases=interval_cases())
    result = subprocess.run(
        ["docker", "run", "--rm", "-i", "--network=none", "--read-only",
         "--cap-drop=ALL", "--security-opt=no-new-privileges",
         "--tmpfs=/tmp:rw,nosuid,nodev,size=96m,mode=1777",
         "--entrypoint=/bin/sh", os.getenv("PROMETHEUS_IMAGE", IMAGE), "-s"],
        input=script, capture_output=True, text=True, timeout=60,
    )
    if result.returncode:
        raise SystemExit(result.stderr[-1800:])
    assert not any(s in result.stdout for s in (
        'fixture-', 'private', '"api_key_id"', '"key_id"', '"user_id"', '"email"', '"url"',
        'api_key_info', '/v1/models',
    ))
    rows = json.loads(result.stdout)["data"]["result"]
    tokens = {int(r["value"][1]): r["metric"] for r in rows
              if r["metric"]["__name__"] == "llm_tokens_total"}
    assert set(tokens) == {11, 17, 7, 3, 5}
    aliases = {v: m["key_alias"] for v, m in tokens.items()}
    assert all(re.fullmatch(r"key-[0-9]+", alias) for alias in aliases.values())
    assert aliases[11] == aliases[7] == aliases[3] == aliases[5] != aliases[17]
    assert tokens[3]["outcome"] == "cancelled" and tokens[5]["model"] == "alternate"
    rejects = {r["metric"]["key_alias"] for r in rows
               if r["metric"]["__name__"] == "request_rejected_total"}
    assert rejects == {aliases[11], "unattributed"}
    assert sum(r["metric"]["__name__"] == "http_requests_total" for r in rows) == 1
    assert any(r["metric"]["__name__"] == "backend_healthy" for r in rows)
    print("PASS: key and model separation, label privacy, first samples and counter resets")


if __name__ == "__main__":
    check()
