"""Use the checked-in edge matches with an isolated, HTTP-only IAM fixture."""

import json
from pathlib import Path
import sys

import yaml


ROOT = Path(__file__).resolve().parents[3]
HCM = "type.googleapis.com/envoy.extensions.filters.network.http_connection_manager.v3.HttpConnectionManager"
ROUTER = "type.googleapis.com/envoy.extensions.filters.http.router.v3.Router"


def fixture_cluster():
    return {
        "name": "iam", "type": "STRICT_DNS", "connect_timeout": "2s",
        "load_assignment": {"cluster_name": "iam", "endpoints": [
            {"lb_endpoints": [{"endpoint": {"address": {
                "socket_address": {"address": "iam-fixture", "port_value": 8080},
            }}}]},
        ]},
    }


def render():
    source = yaml.safe_load((ROOT / "ops/deploy/mesh/envoy.yaml").read_text(encoding="utf-8"))
    resources = source["static_resources"]
    chain, = resources["listeners"][0]["filter_chains"]
    manager, = chain["filters"]
    ingress = manager["typed_config"]
    host, = ingress["route_config"]["virtual_hosts"]
    routes = host["routes"]
    buffer, = [item for item in ingress["http_filters"] if item["name"] == "envoy.filters.http.buffer"]
    wanted = [
        route for route in routes
        if route.get("name") in {"web_static", "web_static_account_lifecycle_followup",
                                 "web_static_password_recovery", "web_static_project",
                                 "web_static_work_connections", "web_static_organizations"}
        or route["match"].get("path") == "/iam/.well-known/jwks.json"
        or route["match"].get("prefix") == "/iam/"
    ]
    if len(wanted) != 8:
        raise ValueError("Expected web, lifecycle follow-up, project, organizations, work connections, recovery, public JWKS and IAM fallback routes")
    web_cluster, = (cluster for cluster in resources["clusters"] if cluster["name"] == "web")
    return {"static_resources": {
        "listeners": [{
            "name": "web_smoke", "address": {"socket_address": {"address": "0.0.0.0", "port_value": 10000}},
            "filter_chains": [{"filters": [{
                "name": "envoy.filters.network.http_connection_manager",
                "typed_config": {
                    "@type": HCM,
                    "stat_prefix": "web_smoke",
                    "common_http_protocol_options": ingress["common_http_protocol_options"],
                    "stream_idle_timeout": ingress["stream_idle_timeout"],
                    "request_timeout": ingress["request_timeout"],
                    "route_config": {"name": "web_smoke", "ignore_port_in_host_matching": True, "virtual_hosts": [{
                        "name": "web", "domains": host["domains"],
                        "routes": [
                            {key: value for key, value in route.items() if key != "typed_per_filter_config"}
                            for route in wanted
                        ],
                    }]},
                    "http_filters": [buffer, {"name": "envoy.filters.http.router", "typed_config": {"@type": ROUTER}}],
                },
            }]}],
        }],
        "clusters": [web_cluster, fixture_cluster()],
    }}


if __name__ == "__main__":
    Path(sys.argv[1]).write_text(json.dumps(render()), encoding="utf-8")
