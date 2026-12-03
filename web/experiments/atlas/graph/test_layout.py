"""Reproduce the published layout and exercise updates without a browser."""

import copy
import json
import math
import unittest

import networkx as nx

from build_layout import HERE, aggregate, graph_from, layout


class GraphLayoutTests(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        cls.data = json.loads((HERE / "oud-hive-atlas-500-projets.json").read_bytes())
        cls.saved = json.loads((HERE / "layout.json").read_bytes())

    def test_published_partition_and_real_edges(self):
        graph = graph_from(self.data)
        projects = {p["id"]: p for p in self.data["projects"]}
        self.assertEqual((len(graph), len(graph.edges)), (500, 2641))
        self.assertEqual(sum(projects[a]["categoryId"] != projects[b]["categoryId"] for a, b in graph.edges), 545)
        self.assertEqual(set(graph), self.saved["positions"].keys())
        groups = {}
        for key, seat in self.saved["positions"].items():
            groups.setdefault(seat["community"], []).append(key)
        self.assertGreater(len(groups), 1)
        self.assertNotEqual(len(groups), 51)
        for group in groups.values():
            self.assertTrue(nx.is_connected(graph.subgraph(group)))
        parents = self.saved["communityGroups"]
        self.assertEqual(parents.keys(), groups.keys())
        self.assertGreater(len(set(parents.values())), 1)
        self.assertLess(len(set(parents.values())), len(groups))
        coarse = aggregate(graph, {key: p["community"] for key, p in self.saved["positions"].items()})
        for parent in set(parents.values()):
            self.assertTrue(nx.is_connected(coarse.subgraph(c for c in groups if parents[c] == parent)))
        clusters = self.saved["galaxyClusters"]
        self.assertEqual(clusters.keys(), groups.keys())
        self.assertEqual((len(set(parents.values())), len(set(clusters.values())), len(groups)), (3, 6, 16))
        for cluster in set(clusters.values()):
            galaxies = [c for c in groups if clusters[c] == cluster]
            self.assertEqual(len({parents[c] for c in galaxies}), 1)
            self.assertTrue(nx.is_connected(coarse.subgraph(galaxies)))

    def test_existing_edition_adds_only_the_cluster_memberships(self):
        legacy = dict(self.saved)
        del legacy["galaxyClusters"]
        self.assertEqual(layout(self.data, legacy), self.saved)
        changed = copy.deepcopy(self.saved)
        a = "amas-oh-acces-soins-etude-03"
        b = "amas-oh-acoustique-ouverte-etude-02"
        changed["galaxyClusters"][a] = changed["galaxyClusters"][b]
        with self.assertRaisesRegex(ValueError, "crosses its parent group"):
            layout(self.data, changed)

    def test_full_rebuild_ignores_order_and_all_activity(self):
        changed = copy.deepcopy(self.data)
        changed["projects"].reverse()
        for n, p in enumerate(changed["projects"]):
            p["metrics"] = dict.fromkeys(p["metrics"], n + 100)
            p["lastActivityOn"] = changed["metadata"]["snapshotOn"]
        changed["semanticEdges"].reverse()
        for edge in changed["semanticEdges"]:
            edge["source"], edge["target"] = edge["target"], edge["source"]
        self.assertEqual(layout(changed), self.saved)

    def test_addition_uses_weighted_neighbours_and_keeps_all_published_addresses(self):
        changed = copy.deepcopy(self.data)
        a = "oh-hydrophone-delta"
        b = self.data["projects"][0]["id"]
        key = "oh-new-project"
        changed["projects"].append(dict(changed["projects"][0], id=key))
        changed["semanticEdges"].extend([{"source": key, "target": a, "weight": .9},
                                         {"source": b, "target": key, "weight": .1}])
        placed = layout(changed, self.saved)
        self.assertEqual(layout(changed, placed), placed)
        old = self.saved["positions"]
        seats = placed["positions"]
        self.assertEqual({k: seats[k] for k in old}, old)
        self.assertEqual(placed["communityGroups"], self.saved["communityGroups"])
        self.assertEqual(placed["galaxyClusters"], self.saved["galaxyClusters"])
        self.assertEqual(seats[key]["community"], old[a]["community"])
        barycentre = [.9 * old[a][d] + .1 * old[b][d] for d in ("x", "y")]
        self.assertLess(math.dist([seats[key]["x"], seats[key]["y"]], barycentre), .00801)

    def test_invalid_snapshots_are_rejected(self):
        def duplicate(d):
            d["projects"].append(d["projects"][0])

        for change in (duplicate, lambda d: d["semanticEdges"][0].update(target="missing"),
                       lambda d: d["semanticEdges"][0].update(weight=float("nan")),
                       lambda d: d["projects"][0]["metrics"].update(stars=-1)):
            with self.subTest(change=change):
                data = copy.deepcopy(self.data)
                change(data)
                with self.assertRaises(ValueError):
                    layout(data, self.saved)


if __name__ == "__main__":
    unittest.main()
