"""Envoy render helpers for the hosted recovery fixture."""

from copy import deepcopy

import yaml

from binaries import ROOT, require
from pki import COMPANIONS, mesh_hostname

KIND_ENVOY = ROOT / "ops/deploy/apps/overlays/kind-mesh/envoy-mesh.yaml"
RESERVED_PATH = "/iam/internal/auth/session-liveness/fallback"
RETRY_HEADERS = (
    "x-envoy-retry-on",
    "x-envoy-retry-grpc-on",
    "x-envoy-max-retries",
    "x-envoy-hedge-on-per-try-timeout",
)


def connection_manager(config, listener_name):
    listener, = [item for item in config["static_resources"]["listeners"] if item["name"] == listener_name]
    filter_chain, = listener["filter_chains"]
    connection_manager, = [item for item in filter_chain["filters"]
                           if item["name"] == "envoy.filters.network.http_connection_manager"]
    return connection_manager["typed_config"]


def routes(config, listener_name):
    vhost, = connection_manager(config, listener_name)["route_config"]["virtual_hosts"]
    return vhost["routes"]


def reserved_relay_routes():
    return [
        {
            "match": {
                "path": RESERVED_PATH,
                "headers": [
                    {"name": ":method", "string_match": {"exact": "POST"}},
                    {"name": ":path", "string_match": {"exact": RESERVED_PATH}},
                    # Keep request-controlled retries and hedges out of the router.
                    *({"name": name, "present_match": False} for name in RETRY_HEADERS),
                ],
            },
            "route": {"cluster": "session_authority"},
        },
        {"match": {"prefix": "/"}, "direct_response": {"status": 404}},
    ]


def loaded_reserved_relay(listener_dump):
    """Recognize the hosted static private listener and its complete route table."""
    reason = "E2E_RESERVED_TRANSPORT_RELAY"
    require(not listener_dump.get("dynamic_listeners"), reason)
    listener, = [
        entry["listener"] for entry in listener_dump["static_listeners"]
        if entry["listener"]["name"] == "ci_session_authority"
        or entry["listener"].get("address", {}).get("socket_address", {}).get("port_value") == 18447
    ]
    require(listener["name"] == "ci_session_authority"
            and listener["address"]["socket_address"]["port_value"] == 18447
            and not listener.get("default_filter_chain")
            and not listener.get("additional_addresses")
            and not listener.get("listener_filters"), reason)
    chain, = listener["filter_chains"]
    http, = chain["filters"]
    socket = chain["transport_socket"]
    tls = socket["typed_config"]
    validation = tls["common_tls_context"]["validation_context"]
    require(not chain.get("filter_chain_match")
            and http["name"] == "envoy.filters.network.http_connection_manager"
            and socket["name"] == "envoy.transport_sockets.tls"
            and tls.get("@type") == "type.googleapis.com/envoy.extensions.transport_sockets.tls.v3.DownstreamTlsContext"
            and tls.get("require_client_certificate") is True and bool(validation.get("trusted_ca"))
            and validation["match_typed_subject_alt_names"] == [
                {"san_type": "DNS", "matcher": {"exact": "ext-authz"}},
            ], reason)
    manager = http["typed_config"]
    require(manager.get("@type") == "type.googleapis.com/envoy.extensions.filters.network.http_connection_manager.v3.HttpConnectionManager"
            and manager.get("normalize_path") is False and manager.get("merge_slashes", False) is False
            and set(manager) <= {"@type", "stat_prefix", "normalize_path", "merge_slashes", "route_config",
                                 "http_filters", "path_with_escaped_slashes_action"}
            and manager.get("path_with_escaped_slashes_action", "IMPLEMENTATION_SPECIFIC_DEFAULT")
            in ("IMPLEMENTATION_SPECIFIC_DEFAULT", "KEEP_UNCHANGED")
            and manager["http_filters"] == [{"name": "envoy.filters.http.router", "typed_config": {
                "@type": "type.googleapis.com/envoy.extensions.filters.http.router.v3.Router",
            }}], reason)
    route_config = manager["route_config"]
    host, = route_config["virtual_hosts"]
    require(set(route_config) <= {"name", "virtual_hosts"}
            and set(host) <= {"name", "domains", "routes"}
            and host["domains"] == ["*"] and host["routes"] == reserved_relay_routes(), reason)
    return (("POST", RESERVED_PATH, "session_authority"),)


def _select_reserved_relay(config):
    manager = connection_manager(config, "ci_session_authority")
    # Match the original request target, including the absence of a query.
    manager["normalize_path"] = False
    manager["merge_slashes"] = False
    host, = manager["route_config"]["virtual_hosts"]
    host["routes"] = reserved_relay_routes()


def add_companions(config, run_id, *, reserved_fallback=False):
    require(isinstance(reserved_fallback, bool), "E2E_RESERVED_FALLBACK_SELECTOR")
    overlay, = [item for item in yaml.safe_load_all(KIND_ENVOY.read_text(encoding="utf-8"))
                if item["kind"] == "ConfigMap" and item["metadata"]["name"] == "envoy-mesh-config"]
    kind = yaml.safe_load(overlay["data"]["envoy.yaml"])
    companion_routes = [route for route in routes(kind, "listener_mesh")
                        if route.get("route", {}).get("cluster") in COMPANIONS]
    require(len(companion_routes) == 5, "E2E_COMPANION_MESH_ROUTE_INVENTORY")
    routes(config, "ci_browser").extend(companion_routes)

    clusters = config["static_resources"]["clusters"]
    iam, = [cluster for cluster in clusters if cluster["name"] == "iam"]
    for service in COMPANIONS:
        host = mesh_hostname(run_id, service)
        cluster = deepcopy(iam)
        cluster["name"] = service
        assignment = cluster["load_assignment"]
        assignment["cluster_name"] = service
        endpoint, = assignment["endpoints"]
        backend, = endpoint["lb_endpoints"]
        backend["endpoint"]["address"]["socket_address"]["address"] = host
        tls = cluster["transport_socket"]["typed_config"]
        tls["sni"] = host
        peer, = tls["common_tls_context"]["validation_context"]["match_typed_subject_alt_names"]
        peer["matcher"]["exact"] = host
        clusters.append(cluster)

    if reserved_fallback:
        _select_reserved_relay(config)


def create_services(campaign):
    for service in COMPANIONS:
        role = "mesh-" + service
        campaign.create({
            "apiVersion": "v1", "kind": "Service",
            "metadata": {"name": campaign.state["name"] + "-" + role},
            "spec": {
                "selector": {"aiforall.dev/k6-run": campaign.state["run_id"], "aiforall.dev/k6-role": role},
                "ports": [{"name": "https", "port": 8443, "targetPort": "https"}],
            },
        })
