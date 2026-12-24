"""Publish permanent XY addresses from the undirected semantic graph, offline."""

import argparse
from collections import defaultdict
from hashlib import sha256
import json
import math
import os
from pathlib import Path
import random
from tempfile import NamedTemporaryFile

import igraph as ig
import networkx as nx
import numpy as np


HERE = Path(__file__).resolve().parent
SEED = 30017
FORMAT = "leiden-modularity-fa2-linlog-v1"
COUNTERS = {"participants", "activeParticipants30d", "messages", "messages30d",
            "stars", "likes", "contributors", "views30d"}


def graph_from(data):
    """Canonical iteration order, independent of presentation and activity."""
    ids = set()
    for row in data["projects"]:
        key = row["id"]
        if not isinstance(key, str) or not key or key in ids:
            raise ValueError(f"Invalid or duplicate project ID: {key}")
        ids.add(key)
        counters = row["metrics"]
        if counters.keys() != COUNTERS or any(type(n) is not int or n < 0 for n in counters.values()):
            raise ValueError(f"Invalid activity counters: {key}")
    links = {}
    for edge in data["semanticEdges"]:
        a, b = sorted((edge["source"], edge["target"]))
        weight = edge["weight"]
        if a not in ids or b not in ids or a == b or (a, b) in links:
            raise ValueError(f"Orphan, loop or duplicate edge: {a}, {b}")
        if type(weight) not in (int, float) or not 0 < weight <= 1:
            raise ValueError(f"Invalid semantic weight: {a}, {b}")
        links[a, b] = float(weight)
    graph = nx.Graph()
    graph.add_nodes_from(sorted(ids))
    graph.add_weighted_edges_from((a, b, weight) for (a, b), weight in sorted(links.items()))
    if not ids or not nx.is_connected(graph):
        raise ValueError("The semantic graph must be nonempty and connected")
    return graph


def graph_digest(graph):
    pairs = sorted((min(a, b), max(a, b), w) for a, b, w in graph.edges.data("weight"))
    core = json.dumps([sorted(graph), pairs], ensure_ascii=False, separators=(",", ":"), allow_nan=False)
    return sha256(core.encode("utf-8")).hexdigest()


def offset(key):
    bits = sha256(key.encode("utf-8")).digest()
    theta = math.tau * int.from_bytes(bits[:8], "big") / 2**64
    r = .25 + .75 * int.from_bytes(bits[8:16], "big") / 2**64
    return np.array([r * math.cos(theta), r * math.sin(theta)])


def communities(graph, prefix="amas-"):
    ids = list(graph)
    if len(ids) == 1:
        return {ids[0]: prefix + ids[0]}
    index = {key: i for i, key in enumerate(ids)}
    links = list(graph.edges.data("weight"))
    weighted = ig.Graph(n=len(ids), edges=[(index[a], index[b]) for a, b, _ in links], directed=False)
    ig.set_random_number_generator(random.Random(SEED))
    try:
        partition = weighted.community_leiden(objective_function="modularity", weights=[w for _, _, w in links],
                                              resolution=1.0, n_iterations=-1)
    finally:
        ig.set_random_number_generator(None)
    # Leiden's numeric labels are implementation details, not public addresses.
    membership = {}
    for group in partition:
        key = prefix + min(ids[j] for j in group)
        membership.update((ids[i], key) for i in group)
    return membership


def linlog(graph, initial, iterations):
    if len(graph) == 1:
        return {next(iter(graph)): np.zeros(2)}
    # NetworkX explicitly zeros the diagonal after computing log(1+d)/d.
    with np.errstate(divide="ignore", invalid="ignore"):
        xy = nx.forceatlas2_layout(graph, pos=initial, weight="weight", linlog=True, seed=SEED,
                                   max_iter=iterations, scaling_ratio=2.0, gravity=1.0)
    if not np.isfinite(list(xy.values())).all():
        raise ValueError("ForceAtlas2 produced a non-finite position")
    return xy


def fit(xy, radius):
    points = np.array(list(xy.values()))
    middle = (points.max(axis=0) + points.min(axis=0)) / 2
    extent = max(np.ptp(points, axis=0)) / 2
    return {key: (point - middle) * radius / (extent or 1) for key, point in xy.items()}


def aggregate(graph, membership):
    coarse = nx.Graph()
    coarse.add_nodes_from(sorted(set(membership.values())))
    weights = defaultdict(float)
    for a, b, weight in graph.edges.data("weight"):
        left, right = sorted((membership[a], membership[b]))
        if left != right:
            weights[left, right] += weight
    coarse.add_weighted_edges_from((a, b, w) for (a, b), w in sorted(weights.items()))
    return coarse


def galaxy_clusters(graph, membership, groups, saved):
    """Partition the galaxy graph within each published parent, never across parents."""
    if saved is not None:
        if saved.keys() != groups.keys() or not all(isinstance(c, str) and c.startswith("archipel-")
                                                    for c in saved.values()):
            raise ValueError("Invalid saved galaxy clusters")
        for cluster in set(saved.values()):
            if len({groups[g] for g in groups if saved[g] == cluster}) != 1:
                raise ValueError("A galaxy cluster crosses its parent group")
        return saved
    coarse = aggregate(graph, membership)
    clusters = {}
    for parent in sorted(set(groups.values())):
        children = sorted(g for g in groups if groups[g] == parent)
        subgraph = nx.Graph()
        subgraph.add_nodes_from(children)
        subgraph.add_weighted_edges_from(sorted((min(a, b), max(a, b), w)
                                                for a, b, w in coarse.subgraph(children).edges.data("weight")))
        clusters.update(communities(subgraph, prefix="archipel-"))
    return clusters


def placement(graph):
    membership = communities(graph)
    coarse = aggregate(graph, membership)
    centres = fit(linlog(coarse, {c: offset(c) for c in coarse}, 180), 18 * math.sqrt(len(graph)))
    initial = {key: centres[membership[key]] + 4 * offset(key) for key in graph}
    xy = fit(linlog(graph, initial, 350), .94)
    return {key: address(xy[key], membership[key]) for key in graph}


def address(point, community):
    return {"x": round(float(point[0]), 8), "y": round(float(point[1]), 8), "community": community}


def settle_new_points(graph, result, anchors):
    """Local LinLog attraction and short-range repulsion; published vertices are fixed."""
    for _ in range(12):
        wave = {}
        for key, (centre, radius, spread) in anchors.items():
            point = np.array([result[key]["x"], result[key]["y"]])
            neighbours = graph[key]
            points = np.array([[result[n]["x"], result[n]["y"]] for n in neighbours])
            weight = np.array([neighbours[n]["weight"] for n in neighbours])
            delta = (points - point) / max(spread, radius)
            distance = np.maximum(.001, np.linalg.norm(delta, axis=1))
            force = ((weight * np.log1p(distance) - .02 / distance) / distance) @ delta
            step = .1 * radius * force / max(1.0, np.linalg.norm(force))
            displacement = point + step - centre
            confined = centre + displacement / max(1.0, np.linalg.norm(displacement) / radius)
            wave[key] = address(confined, result[key]["community"])
        result.update(wave)


def insert_projects(graph, previous):
    saved = previous["positions"]
    if not saved or not saved.keys() <= set(graph):
        raise ValueError("Existing projects were removed; a new edition requires --rebuild")
    if len(saved) == len(graph) and previous["semanticDigest"] != graph_digest(graph):
        raise ValueError("Existing semantic edges changed; choose --rebuild to republish the map")
    for key, seat in saved.items():
        if not isinstance(seat["community"], str) or not seat["community"].startswith("amas-") or not all(
                type(seat[k]) in (int, float) and math.isfinite(seat[k]) for k in ("x", "y")):
            raise ValueError(f"Invalid saved address: {key}")
    result = dict(saved)
    anchors = {}
    todo = set(graph) - result.keys()
    while todo:
        # A wave only sees previously placed neighbours. A chain of additions
        # therefore grows out from the existing map, regardless of input order.
        wave = {}
        for key in sorted(todo):
            neighbours = [n for n in graph[key] if n in result]
            if not neighbours:
                continue
            weights = np.array([graph[key][n]["weight"] for n in neighbours])
            points = np.array([[result[n]["x"], result[n]["y"]] for n in neighbours])
            centre = np.average(points, weights=weights, axis=0)
            votes = defaultdict(float)
            for n, weight in zip(neighbours, weights):
                votes[result[n]["community"]] += weight
            group = min(votes, key=lambda g: (-votes[g], g))
            # Separate coincident arrivals within their own neighbourhood.
            # All previously published points, including the anchors, stay fixed.
            spread = np.average(np.linalg.norm(points - centre, axis=1), weights=weights)
            radius = min(.008, max(.0005, .04 * spread))
            anchors[key] = (centre, radius, spread)
            local = centre + offset(key) * (.25 * radius)
            wave[key] = address(local, group)
        if not wave:
            raise ValueError("No path from new projects to a published neighbour")
        result.update(wave)
        todo.difference_update(wave)
    if anchors:
        settle_new_points(graph, result, anchors)
    return result


def layout(data, previous=None):
    graph = graph_from(data)
    if previous is not None and (previous["format"] != FORMAT or previous["datasetId"] != data["datasetId"]):
        raise ValueError("Incompatible previous edition")
    seats = placement(graph) if previous is None else insert_projects(graph, previous)
    membership = {key: seat["community"] for key, seat in seats.items()}
    groups = previous.get("communityGroups") if previous else None
    if groups is None:
        groups = communities(aggregate(graph, membership), prefix="groupe-")
    elif groups.keys() != set(membership.values()) or not all(
            isinstance(key, str) and key.startswith("groupe-") for key in groups.values()):
        raise ValueError("Invalid group of communities in the previous edition")
    clusters = galaxy_clusters(graph, membership, groups, previous.get("galaxyClusters") if previous else None)
    return {"format": FORMAT, "datasetId": data["datasetId"], "semanticDigest": graph_digest(graph),
            "communityGroups": dict(sorted(groups.items())),
            "galaxyClusters": dict(sorted(clusters.items())),
            "positions": dict(sorted(seats.items()))}


def main():
    args = argparse.ArgumentParser(description=__doc__)
    args.add_argument("source", type=Path, nargs="?", default=HERE / "oud-hive-atlas-500-projets.json")
    args.add_argument("-o", "--output", type=Path, default=HERE / "layout.json")
    mode = args.add_mutually_exclusive_group()
    mode.add_argument("--previous", type=Path, help="Extend this layout instead of the existing output")
    mode.add_argument("--rebuild", action="store_true", help="Compute a new global edition from scratch")
    options = args.parse_args()
    if options.output.resolve() == options.source.resolve():
        args.error("The output must not overwrite the source dataset")
    prior = options.previous or (options.output if options.output.exists() and not options.rebuild else None)
    result = layout(json.loads(options.source.read_bytes()), json.loads(prior.read_bytes()) if prior else None)
    content = json.dumps(result, indent=2, ensure_ascii=False, allow_nan=False) + "\n"
    tmp = NamedTemporaryFile(dir=options.output.parent, delete=False)
    temp = Path(tmp.name)
    try:
        with tmp:
            tmp.write(content.encode("utf-8"))
        os.replace(temp, options.output)
    finally:
        temp.unlink(missing_ok=True)
    print(f"{len(result['positions'])} project addresses, "
          f"{len({s['community'] for s in result['positions'].values()})} communities: {options.output}")


if __name__ == "__main__":
    main()
