import { catalogue, fold, type Community, type Project } from "./catalogue";
import type { Depth } from "./depth";

export type PassageRank = "coverage" | "count" | "weight" | "projects";

interface PassageLink { left: Project; right: Project; weight: number }
interface PassageAnchor { x: number; y: number; depth: Depth }

export interface Passage {
  id: string;
  left: Community;
  right: Community;
  links: readonly PassageLink[];
  weight: number;
  projects: number;
  coverage: number;
  leftAnchor: PassageAnchor;
  rightAnchor: PassageAnchor;
  width: number;
}

interface Address { group: Community; cluster: Community; galaxy: Community }
interface PassagePair { left: Community; right: Community; links: PassageLink[] }

const compareIds = (a: string, b: string) => a < b ? -1 : a > b ? 1 : 0;

function addLink(pairs: Map<string, PassagePair>, first: Community, second: Community, link: PassageLink) {
  const reverse = first.id > second.id;
  const [left, right] = reverse ? [second, first] : [first, second];
  const id = `${left.id}|${right.id}`;
  let pair = pairs.get(id);
  if (!pair) {
    pair = { left, right, links: [] };
    pairs.set(id, pair);
  }
  pair.links.push(reverse ? { left: link.right, right: link.left, weight: link.weight } : link);
}

function weightedAnchor(links: readonly PassageLink[], side: "left" | "right", weight: number): PassageAnchor {
  let x = 0, y = 0, plane = 0, galaxy = 0, date = 0;
  for (const link of links) {
    const point = link[side];
    x += link.weight * point.x;
    y += link.weight * point.y;
    plane += link.weight * point.depth[0];
    galaxy += link.weight * point.depth[1];
    date += link.weight * point.depth[2];
  }
  return { x: x / weight, y: y / weight, depth: [plane / weight, galaxy / weight, date / weight] };
}

function endpointSpread(links: readonly PassageLink[], left: PassageAnchor, right: PassageAnchor, weight: number) {
  const dx = right.x - left.x, dy = right.y - left.y;
  const length = Math.hypot(dx, dy);
  const squaredDistance = (point: Project, anchor: PassageAnchor) => {
    const x = point.x - anchor.x, y = point.y - anchor.y;
    return length ? ((x * dy - y * dx) / length) ** 2 : x * x + y * y;
  };
  let spread = 0;
  for (const link of links) {
    spread += link.weight * (squaredDistance(link.left, left) + squaredDistance(link.right, right));
  }
  // Pooled transverse RMS in catalogue XY units. A single link has no spread.
  return links.length === 1 ? 0 : Math.sqrt(spread / (2 * weight));
}

function passagesByScope() {
  const addresses = new Map<Project, Address>();
  for (const group of catalogue.groups) {
    for (const cluster of group.children) {
      for (const galaxy of cluster.children) {
        for (const project of galaxy.members) addresses.set(project, { group, cluster, galaxy });
      }
    }
  }

  const pairs = new Map<string, PassagePair>();
  for (const [project, from] of addresses) {
    const seen = new Set<string>();
    for (const { project: neighbour, weight } of catalogue.neighbours.get(project.id) ?? []) {
      // Adjacency is mirrored and sorted by descending weight.
      if (project.id >= neighbour.id || seen.has(neighbour.id)) continue;
      seen.add(neighbour.id);
      const to = addresses.get(neighbour);
      if (!to || from.galaxy === to.galaxy) continue;
      const link = { left: project, right: neighbour, weight };
      addLink(pairs, from.galaxy, to.galaxy, link);
      if (from.group !== to.group) addLink(pairs, from.group, to.group, link);
      else if (from.cluster !== to.cluster) addLink(pairs, from.cluster, to.cluster, link);
    }
  }

  const scopes = new Map<string | undefined, Passage[]>();
  for (const [id, { left, right, links }] of pairs) {
    const weight = links.reduce((sum, link) => sum + link.weight, 0);
    const projects = new Set(links.flatMap(link => [link.left.id, link.right.id])).size;
    const leftAnchor = weightedAnchor(links, "left", weight);
    const rightAnchor = weightedAnchor(links, "right", weight);
    const passage: Passage = {
      id, left, right, links, weight, projects, leftAnchor, rightAnchor,
      // Weighted support relative to region size, not a probability or a share of all possible edges.
      coverage: weight / Math.sqrt(left.count * right.count),
      width: endpointSpread(links, leftAnchor, rightAnchor, weight),
    };
    const places: (string | undefined)[] = left.kind === "galaxy" ? [left.id, right.id] : [];
    if (left.parent === right.parent) places.push(left.parent ?? undefined);
    for (const place of places) {
      const scoped = scopes.get(place);
      if (scoped) scoped.push(passage);
      else scopes.set(place, [passage]);
    }
  }
  return scopes;
}

const passages = passagesByScope();

export function passagesAt(here: Community | Project | undefined, rank: PassageRank): Passage[] {
  if (here?.kind === "project") return [];
  const score = (passage: Passage) => rank === "count" ? passage.links.length : passage[rank];
  return [...(passages.get(here?.id) ?? [])]
    .sort((a, b) => score(b) - score(a) || compareIds(a.id, b.id))
    .slice(0, 3);
}

export function composition(projects: readonly Project[]): { category: number; count: number }[] {
  const counts = new Map<number, number>();
  for (const { category } of projects) counts.set(category, (counts.get(category) ?? 0) + 1);
  return [...counts].map(([category, count]) => ({ category, count }))
    .sort((a, b) => b.count - a.count || a.category - b.category);
}

interface InterestDefinition { id: string; label: string; tags: readonly string[]; themeIds?: readonly string[] }

const interestDefinitions: readonly InterestDefinition[] = [
  { id: "mobilites", label: "Mobilités", tags: ["velo", "trafic"],
    themeIds: ["velo-quotidien", "trajets-scolaires", "correspondances", "quais-accessibles", "livraisons"] },
  { id: "cartographie", label: "Cartographie", tags: ["cartographie"], themeIds: ["cartes-offline", "aidants"] },
  { id: "accessibilite", label: "Accessibilité", tags: ["accessibilite"], themeIds: ["quais-accessibles", "accessibilite-web"] },
  { id: "donnees-ouvertes", label: "Données ouvertes", tags: ["donnees ouvertes", "formats ouverts"],
    themeIds: ["metadonnees"] },
  { id: "science-participative", label: "Science participative", tags: ["science participative"] },
];

export const interests = interestDefinitions.map(({ id, label }) => ({ id, label }));

const formatWeight = new Intl.NumberFormat("fr-FR", { maximumFractionDigits: 5 });
const semanticLink = (weight: number) => `Lien sémantique du fonds (${formatWeight.format(weight)})`;
const classification = (project: Project) => catalogue.classes[project.classification]?.label ?? project.record.classificationId;

function interestReasons(project: Project, chosen: readonly InterestDefinition[]): string[] {
  const { subjectTags, methodTags, focusTags, themeId } = project.record;
  const tags = [...subjectTags, ...methodTags, ...focusTags];
  return chosen.flatMap(interest => {
    const tag = tags.find(value => interest.tags.includes(fold(value)));
    if (tag) return [`${interest.label} : étiquette « ${tag} ».`];
    if (interest.themeIds?.includes(themeId)) return [`${interest.label} : famille « ${project.family} ».`];
    return [];
  });
}

export function recommendations(here: Project | undefined, selected: readonly string[]): { project: Project; reasons: string[] }[] {
  const chosen = interestDefinitions.filter(interest => selected.includes(interest.id));
  if (!chosen.length) return [];
  const neighbours = new Map((here ? catalogue.neighbours.get(here.id) ?? [] : [])
    .map(({ project, weight }) => [project.id, weight] as const));
  const candidates = catalogue.projects.flatMap(project => {
    if (project.id === here?.id) return [];
    const reasons = interestReasons(project, chosen);
    if (!reasons.length) return [];
    const weight = neighbours.get(project.id);
    const distinctClass = here !== undefined && here.classification !== project.classification;
    const matches = reasons.length;
    if (here && weight !== undefined) reasons.push(`${semanticLink(weight)} avec « ${here.name} ».`);
    if (distinctClass) reasons.push(`Autre type de livrable : ${classification(project)}.`);
    return [{ project, reasons, weight: weight ?? 0, distinctClass, matches }];
  });
  return candidates.sort((a, b) => b.matches - a.matches || b.weight - a.weight
    || Number(b.distinctClass) - Number(a.distinctClass) || compareIds(a.project.id, b.project.id))
    .slice(0, 6)
    .map(({ project, reasons }) => ({ project, reasons }));
}

const lyonDataset = "oh-velo-quotidien-jeu-de-donnees-04";
const exampleIds = [
  "oh-velo-quotidien-outil-03", // Bordeaux
  "oh-velo-quotidien-outil-02", // Angers
  lyonDataset,
  "oh-aidants-protocole-04", // Bassin minier du Pas-de-Calais
];

export function relatedExamples(here: Project): { project: Project; reason: string }[] {
  const neighbours = catalogue.neighbours.get(here.id) ?? [];
  if (!exampleIds.includes(here.id)) {
    return neighbours.slice(0, 3).map(({ project, weight }) => ({
      project, reason: `${semanticLink(weight)}. Type de livrable : ${classification(project)}.`,
    }));
  }
  return exampleIds.flatMap(id => {
    if (id === here.id) return [];
    const project = catalogue.byId.get(id);
    if (project?.kind !== "project") return [];
    const weight = neighbours.find(neighbour => neighbour.project.id === id)?.weight;
    const relation = weight === undefined ? "Rapprochement éditorial" : semanticLink(weight);
    const sharedTags = project.record.subjectTags.filter(tag => here.record.subjectTags.includes(tag));
    const common = project.record.themeId === here.record.themeId
      ? ` Famille commune : « ${project.family} ».`
      : ` Étiquettes communes : ${sharedTags.map(tag => `« ${tag} »`).join(", ")}.`;
    const reuse = id === lyonDataset
      ? " La notice mentionne les formats ouverts ; la réutilisation pour ce projet reste une hypothèse éditoriale."
      : "";
    return [{ project, reason: `${relation}.${common} Type de livrable : ${classification(project)}.${reuse}` }];
  });
}
