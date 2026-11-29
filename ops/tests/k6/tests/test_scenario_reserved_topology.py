"""Synthetic Kubernetes and Envoy responses through the real topology collector."""

from copy import deepcopy
import json
from pathlib import Path
import sys
import unittest
from unittest.mock import Mock

sys.path.insert(0, str(Path(__file__).resolve().parents[1] / "ci"))
from binaries import Refused
from campaign import Campaign, NS

RUN = "a" * 32
NAME = "k6-" + RUN
PUBLIC, PRIVATE = NAME + "-iam", "iam"
POD, RS, DEPLOYMENT, PUBLIC_UID, PRIVATE_UID, OTHER = [
    f"{i:08d}-0000-0000-0000-000000000000" for i in range(1, 7)
]
SELECTOR = {"aiforall.dev/k6-run": RUN, "aiforall.dev/k6-role": "iam"}
PATH = "/iam/internal/auth/session-liveness/fallback"
FORWARD = (("POST", PATH, "session_authority"),)
EDGE = ("edge-pod", "edge-container", 0)
IAM = (POD, "containerd://iam", 0)


def owner(kind, name, uid, version="apps/v1"):
    return {"apiVersion": version, "kind": kind, "name": name, "uid": uid, "controller": True}


def metadata(name, uid, **extra):
    return {"namespace": NS, "name": name, "uid": uid, **extra}


class ReservedTopologyTests(unittest.TestCase):
    def setUp(self):
        runtime = Mock(directory=Path("unused"), state={
            "name": NAME, "run_id": RUN, "edge_identity": list(EDGE),
            "resources": [{"kind": kind, "name": name, "uid": uid} for kind, name, uid in (
                ("Deployment", PUBLIC, DEPLOYMENT), ("Service", PUBLIC, PUBLIC_UID), ("Service", PRIVATE, PRIVATE_UID),
            )],
        })
        self.campaign = Campaign(runtime)
        self.campaign.identity = Mock(return_value=EDGE)
        self.campaign.publish = Mock()
        self.pods = [{"metadata": metadata("owned-iam", POD, labels=SELECTOR,
                                          ownerReferences=[owner("ReplicaSet", "owned-rs", RS)]),
                      "status": {"phase": "Running", "podIP": "10.244.0.20",
                                 "conditions": [{"type": "Ready", "status": "True"}],
                                 "containerStatuses": [{"name": "iam", "ready": True, "containerID": IAM[1], "restartCount": 0}]}}]
        self.rs = {"metadata": metadata("owned-rs", RS, ownerReferences=[owner("Deployment", PUBLIC, DEPLOYMENT)])}
        self.deployment = {"metadata": metadata(PUBLIC, DEPLOYMENT)}
        self.services, self.slices, static_clusters, hosts = {}, {}, [], []
        for alias, uid, ip, cluster in ((PUBLIC, PUBLIC_UID, "10.96.0.10", "iam"),
                                        (PRIVATE, PRIVATE_UID, "10.96.0.11", "session_authority")):
            self.services[alias] = {"metadata": metadata(alias, uid), "spec": {
                "clusterIP": ip, "selector": SELECTOR,
                "ports": [{"name": "https", "port": 8443, "targetPort": "https", "protocol": "TCP"}],
            }}
            self.slices[alias] = [{
                "metadata": metadata("slice", OTHER, labels={"kubernetes.io/service-name": alias},
                                     ownerReferences=[owner("Service", alias, uid, "v1")]),
                "addressType": "IPv4",
                "ports": [{"name": "https", "port": 8443, "protocol": "TCP"}],
                "endpoints": [{"addresses": ["10.244.0.20"], "conditions": {"ready": True},
                               "targetRef": {"kind": "Pod", "namespace": NS, "uid": POD, "name": "owned-iam"}}],
            }]
            static_clusters.append({"cluster": {"name": cluster, "type": "STRICT_DNS", "load_assignment": {
                "cluster_name": cluster, "endpoints": [{"lb_endpoints": [{"endpoint": {"address": {
                    "socket_address": {"address": f"{alias}.{NS}.svc.cluster.local", "port_value": 8443}
                }}}]}],
            }}})
            hosts.append({"name": cluster, "host_statuses": [{"address": {
                "socket_address": {"address": ip, "port_value": 8443}
            }}]})
        self.routes = [{
            "match": {"path": PATH, "headers": [
                {"name": ":method", "string_match": {"exact": "POST"}},
                {"name": ":path", "string_match": {"exact": PATH}},
                *({"name": header, "present_match": False} for header in (
                    "x-envoy-retry-on", "x-envoy-retry-grpc-on", "x-envoy-max-retries", "x-envoy-hedge-on-per-try-timeout")),
            ]},
            "route": {"cluster": "session_authority"},
        }, {"match": {"prefix": "/"}, "direct_response": {"status": 404}}]
        self.manager = {
            "@type": "type.googleapis.com/envoy.extensions.filters.network.http_connection_manager.v3.HttpConnectionManager",
            "normalize_path": False,
            "route_config": {"virtual_hosts": [{"domains": ["*"], "routes": self.routes}]},
            "http_filters": [{"name": "envoy.filters.http.router", "typed_config": {
                "@type": "type.googleapis.com/envoy.extensions.filters.http.router.v3.Router",
            }}],
        }
        self.tls = {
            "@type": "type.googleapis.com/envoy.extensions.transport_sockets.tls.v3.DownstreamTlsContext",
            "require_client_certificate": True,
            "common_tls_context": {"validation_context": {
                "trusted_ca": {"filename": "/app/certs/ca.crt"},
                "match_typed_subject_alt_names": [{"san_type": "DNS", "matcher": {"exact": "ext-authz"}}],
            }},
        }
        self.listener = {
            "name": "ci_session_authority", "address": {"socket_address": {"port_value": 18447}},
            "filter_chains": [{
                "filters": [{"name": "envoy.filters.network.http_connection_manager", "typed_config": self.manager}],
                "transport_socket": {"name": "envoy.transport_sockets.tls", "typed_config": self.tls},
            }],
        }
        self.dump = {"configs": [
            {"@type": "type.googleapis.com/envoy.admin.v3.ListenersConfigDump",
             "static_listeners": [{"listener": self.listener}]},
            {"@type": "type.googleapis.com/envoy.admin.v3.ClustersConfigDump", "static_clusters": static_clusters},
        ]}
        self.hosts = {"cluster_statuses": hosts}
        runtime.k.side_effect = self.kube
        self.campaign.http = Mock(side_effect=self.admin)

    def kube(self, args):
        kind = args[1]
        if kind == "pods":
            result = {"items": self.pods}
        elif kind == "replicaset":
            result = self.rs
        elif kind == "deployment":
            result = self.deployment
        elif kind == "service":
            result = self.services[args[2]]
        elif kind == "endpointslices":
            result = {"items": self.slices[args[3].split("=", 1)[1]]}
        else:
            self.fail(f"unexpected synthetic Kubernetes read: {kind}")
        return json.dumps(result).encode()

    def admin(self, url):
        if url == "http://127.0.0.1:19901/config_dump":
            return 200, json.dumps(self.dump).encode()
        if url == "http://127.0.0.1:19901/clusters?format=json":
            return 200, json.dumps(self.hosts).encode()
        self.fail("unexpected synthetic Admin read")

    def collect(self):
        return self.campaign.reserved_transport_topology(expected_edge=EDGE, expected_authority=IAM)

    def test_both_owned_aliases_and_loaded_relay_match_without_publishing(self):
        topology = self.collect()
        self.assertEqual(topology.authority_identity, IAM)
        self.assertEqual(topology.edge_identity, EDGE)
        self.assertEqual(topology.private_forward_routes, FORWARD)
        self.campaign.publish.assert_not_called()

    def test_foreign_or_extra_pod_or_endpoint_refuses(self):
        for variant in ("foreign-service", "foreign-slice", "foreign-pod", "extra-endpoint", "extra-slice",
                        "not-ready", "extra-pod", "replacement"):
            with self.subTest(variant=variant), self.assertRaises(Refused):
                self.setUp()
                if variant == "foreign-service":
                    self.services[PRIVATE]["metadata"]["uid"] = OTHER
                elif variant == "foreign-slice":
                    self.slices[PRIVATE][0]["metadata"]["ownerReferences"][0]["uid"] = OTHER
                elif variant == "foreign-pod":
                    self.slices[PRIVATE][0]["endpoints"][0]["targetRef"]["uid"] = OTHER
                elif variant == "extra-endpoint":
                    self.slices[PRIVATE][0]["endpoints"].append(deepcopy(self.slices[PRIVATE][0]["endpoints"][0]))
                elif variant == "extra-slice":
                    self.slices[PRIVATE].append(deepcopy(self.slices[PRIVATE][0]))
                elif variant == "not-ready":
                    self.slices[PRIVATE][0]["endpoints"][0]["conditions"]["ready"] = False
                elif variant == "extra-pod":
                    self.pods.append({"metadata": {"deletionTimestamp": "2026-11-29T00:00:00Z"}})
                else:
                    self.pods[0]["status"]["containerStatuses"][0]["restartCount"] = 1
                self.collect()

    def test_loaded_legacy_or_missing_deny_or_wrong_alias_refuses(self):
        for variant in ("legacy", "wrong-method", "no-deny", "no-client-cert", "retry", "extra-listener", "other-cluster-ip"):
            with self.subTest(variant=variant), self.assertRaises(Refused):
                self.setUp()
                if variant == "legacy":
                    self.routes[0]["match"]["path"] = PATH.removesuffix("/fallback")
                elif variant == "wrong-method":
                    self.routes[0]["match"]["headers"][0]["string_match"]["exact"] = "GET"
                elif variant == "no-deny":
                    self.routes.pop()
                elif variant == "no-client-cert":
                    self.tls["require_client_certificate"] = False
                elif variant == "retry":
                    self.routes[0]["route"]["retry_policy"] = {"num_retries": 1}
                elif variant == "extra-listener":
                    self.dump["configs"][0]["static_listeners"].append({"listener": deepcopy(self.listener)})
                else:
                    self.hosts["cluster_statuses"][1]["host_statuses"][0]["address"]["socket_address"]["address"] = "10.96.0.10"
                self.collect()

    def test_edge_change_after_admin_reads_refuses(self):
        self.campaign.identity.side_effect = [EDGE, (*EDGE[:2], 1)]
        with self.assertRaisesRegex(Refused, "E2E_RESERVED_TOPOLOGY_IDENTITY"):
            self.collect()

    def test_authority_restart_during_admin_reads_refuses(self):
        def restart(url):
            self.pods[0]["status"]["containerStatuses"][0]["restartCount"] = 1
            return self.admin(url)

        self.campaign.http.side_effect = restart
        with self.assertRaisesRegex(Refused, "^E2E_RESERVED_TOPOLOGY_IDENTITY$"):
            self.collect()
