import source from "./oud-hive-atlas-500-projets.json";
import published from "./layout.json";
import { calendarDepth, median, siblingDepth } from "./depth";
import { diskAddress, diskFrame } from "./disk-frame";
import type { GraphRegion, GraphPoint, GraphScene, SystemPoint } from "./scene";

type RecordOfProject = (typeof source.projects)[number];
export interface Project extends SystemPoint {
  record: RecordOfProject;
  family: string;
  classification: number;
}
export interface Community extends GraphRegion {
  children: Community[];
  members: Project[];
  medianDate: number;
}
interface Address { x: number; y: number; community: string }

export const metricNames = [
  ["participants", "Participants"], ["activeParticipants30d", "Participants actifs sur 30 j"],
  ["messages", "Messages"], ["messages30d", "Messages sur 30 j"], ["stars", "Étoiles"], ["likes", "J’aime"],
  ["contributors", "Contributeurs"], ["views30d", "Vues sur 30 j"],
] as const satisfies readonly (readonly [keyof RecordOfProject["metrics"], string])[];

const byTitle = (a: GraphPoint, b: GraphPoint) => a.name.localeCompare(b.name, "fr") || a.id.localeCompare(b.id);
export const fold = (text: string) => text.normalize("NFD").replace(/[\u0300-\u036f]/g, "").toLowerCase();
const calendar = new Intl.DateTimeFormat("fr-FR", { dateStyle: "long", timeZone: "UTC" });
export const frenchDay = (day: string | number) => calendar.format(typeof day === "number" ? day : Date.parse(day));
const creationDate = (p: Project) => Date.parse(p.record.createdOn);

function mostFrequent<T extends string | number>(items: readonly T[]) {
  const counts = new Map<T, number>();
  for (const item of items) counts.set(item, (counts.get(item) ?? 0) + 1);
  return [...counts].sort((a, b) => b[1] - a[1] || String(a[0]).localeCompare(String(b[0]), "fr")).map(([id]) => id);
}
const galaxyParents: Readonly<Record<string, string>> = published.galaxyClusters;
const groupParents: Readonly<Record<string, string>> = published.communityGroups;

function communityPoint(id: string, members: Project[]): Community {
  const count = members.length;
  const x = members.reduce((sum, p) => sum + p.x, 0) / count, y = members.reduce((sum, p) => sum + p.y, 0) / count;
  let radius = 0;
  for (const p of members) radius = Math.max(radius, Math.hypot(p.x - x, p.y - y));
  // Editorial names describe the computed membership; they never assign it.
  const name = mostFrequent(members.map(p => p.family)).slice(0, 2).join(" · ");
  const parent = galaxyParents[id];
  if (!parent) throw new Error(`Galaxie sans amas : ${id}`);
  return { id, kind: "galaxy", parent, children: [], name, x, y, depth: [0, 0, 0],
    radius, count, members: members.sort(byTitle), medianDate: median(members.map(creationDate)) };
}

function placeGalaxies(cluster: Community) {
  const offset = siblingDepth(cluster.children.map(g => g.medianDate), cluster.medianDate, .32);
  for (const galaxy of cluster.children) {
    const z = cluster.depth[0], separation = offset(galaxy.medianDate);
    galaxy.depth = [z, separation, 0];
    const frame = diskFrame(galaxy.id);
    for (const p of galaxy.members) {
      const [, v] = diskAddress(frame, p.x - galaxy.x, p.y - galaxy.y);
      // Move only in world Z: face-on XY stays exactly as published. A unit
      // of local date height requires 1 / cos(inclination) units vertically.
      p.depth = [z + frame.across[2] * v, separation, calendarDepth(creationDate(p), galaxy.medianDate) / frame.normal[2]];
    }
  }
}

function placeDepths(groups: Community[]) {
  const dates = groups.map(g => g.medianDate), groupDepth = siblingDepth(dates, median(dates), .88);
  for (const group of groups) {
    const z = groupDepth(group.medianDate);
    group.depth = [z, 0, 0];
    const offset = siblingDepth(group.children.map(c => c.medianDate), group.medianDate, .52);
    for (const cluster of group.children) {
      cluster.depth = [z + offset(cluster.medianDate), 0, 0];
      placeGalaxies(cluster);
    }
  }
}

function aggregateRegions(children: Community[], kind: "group" | "cluster"): Community[] {
  const byParent = new Map<string, Community[]>();
  for (const child of children) {
    if (!child.parent) throw new Error(`Région sans parent : ${child.id}`);
    const siblings = byParent.get(child.parent);
    if (siblings) siblings.push(child); else byParent.set(child.parent, [child]);
  }
  return [...byParent].map(([id, regions]): Community => {
    const first = regions[0];
    if (!first) throw new Error(`Région vide : ${id}`);
    const members = regions.flatMap(r => r.members);
    // Keep the original three group anchors independent of the intervening partition.
    const galaxies = kind === "group" ? regions.flatMap(r => r.children) : regions;
    const x = galaxies.reduce((s, c) => s + c.x, 0) / galaxies.length;
    const y = galaxies.reduce((s, c) => s + c.y, 0) / galaxies.length;
    const radius = Math.max(...regions.map(c => Math.hypot(c.x - x, c.y - y) + c.radius));
    const parent = kind === "group" ? null : groupParents[first.id];
    if (parent === undefined) throw new Error(`Amas sans groupement : ${id}`);
    const name = mostFrequent(members.map(p => kind === "cluster" ? p.family :
      source.categories[p.category]?.label ?? p.family)).slice(0, 2).join(" · ");
    const medianDate = median(galaxies.map(c => c.medianDate));
    return { id, kind, parent, name, x, y, radius, count: members.length, members, children: regions.sort(byTitle),
      depth: [0, 0, 0], medianDate };
  }).sort(byTitle);
}

function loadCatalogue() {
  const addresses: Readonly<Record<string, Address>> = published.positions;
  const categories = source.categories, classes = source.classifications;
  const categoryIds = new Map(categories.map((c, i) => [c.id, i]));
  const classIds = new Map(classes.map((c, i) => [c.id, i]));
  const families = new Map(source.themes.map(t => [t.id, t]));
  const grouped = new Map<string, Project[]>();
  if (published.datasetId !== source.datasetId || Object.keys(addresses).length !== source.projects.length)
    throw new Error("Le placement ne correspond pas à ce fonds.");
  for (const record of source.projects) {
    const seat = addresses[record.id], category = categoryIds.get(record.categoryId), classification = classIds.get(record.classificationId);
    const family = families.get(record.themeId);
    if (!seat || !Number.isFinite(seat.x) || !Number.isFinite(seat.y) || category === undefined ||
        classification === undefined || !family || family.categoryId !== record.categoryId)
      throw new Error(`Projet sans adresse ou taxonomie valide : ${record.id}`);
    const p: Project = { id: record.id, name: record.title, kind: "project", record, ...seat, category, classification,
      stars: record.metrics.stars, family: family.label, depth: [0, 0, 0] };
    const group = grouped.get(seat.community);
    if (group) group.push(p); else grouped.set(seat.community, [p]);
  }
  const galaxies = [...grouped].map(([id, members]) => communityPoint(id, members)).sort(byTitle);
  const clusters = aggregateRegions(galaxies, "cluster"), groups = aggregateRegions(clusters, "group");
  placeDepths(groups);
  const datedProjects = new Map(galaxies.flatMap(group => group.members.map(p => [p.id, p] as const)));
  const projects = source.projects.map(({ id }) => {
    const project = datedProjects.get(id);
    if (!project) throw new Error(`Projet sans profondeur : ${id}`);
    return project;
  });
  const neighbours = new Map<string, { project: Project; weight: number }[]>();
  for (const p of projects) neighbours.set(p.id, []);
  let bridges = 0;
  for (const edge of source.semanticEdges) {
    const left = datedProjects.get(edge.source), right = datedProjects.get(edge.target);
    if (!left || !right) throw new Error("Lien sémantique sans projet.");
    if (left.category !== right.category) bridges++;
    neighbours.get(left.id)?.push({ project: right, weight: edge.weight });
    neighbours.get(right.id)?.push({ project: left, weight: edge.weight });
  }
  for (const group of neighbours.values()) group.sort((a, b) => b.weight - a.weight || byTitle(a.project, b.project));
  const byId = new Map<string, Project | Community>();
  for (const p of [...projects, ...galaxies, ...clusters, ...groups]) byId.set(p.id, p);
  const scene: GraphScene = { projects, galaxies, clusters, groups };
  const linkCount = source.semanticEdges.length;
  return { byId, scene, projects: [...projects].sort(byTitle), galaxies, clusters, groups, neighbours, categories, classes, families, bridges, linkCount };
}

export const catalogue = loadCatalogue();
