import source from "./oud-hive-atlas-500-projets.json";
import published from "./layout.json";
import { calendarDepth, median, type Depth } from "./depth";
import type { GraphCluster, GraphPoint, GraphScene } from "./scene";

type RecordOfProject = (typeof source.projects)[number];
export interface Project extends GraphPoint {
  record: RecordOfProject;
  family: string;
  community: string;
}
export interface Community extends GraphCluster {
  members: Project[];
  medianDay: string;
}
interface Address { x: number; y: number; community: string }
type UndatedProject = Omit<Project, "depth">;

export const metricNames = [
  ["participants", "Participants"], ["activeParticipants30d", "Participants actifs sur 30 j"],
  ["messages", "Messages"], ["messages30d", "Messages sur 30 j"], ["stars", "Étoiles"], ["likes", "J’aime"],
  ["contributors", "Contributeurs"], ["views30d", "Vues sur 30 j"],
] as const satisfies readonly (readonly [keyof RecordOfProject["metrics"], string])[];

const byTitle = (a: GraphPoint, b: GraphPoint) => a.name.localeCompare(b.name, "fr") || a.id.localeCompare(b.id);
export const fold = (text: string) => text.normalize("NFD").replace(/[\u0300-\u036f]/g, "").toLowerCase();
const calendar = new Intl.DateTimeFormat("fr-FR", { dateStyle: "long", timeZone: "UTC" });
export const frenchDay = (day: string) => calendar.format(Date.parse(`${day}T00:00:00Z`));
const creationDate = (p: UndatedProject) => Date.parse(p.record.createdOn);

function mostFrequent<T extends string | number>(items: readonly T[]) {
  const counts = new Map<T, number>();
  for (const item of items) counts.set(item, (counts.get(item) ?? 0) + 1);
  return [...counts].sort((a, b) => b[1] - a[1] || String(a[0]).localeCompare(String(b[0]), "fr")).map(([id]) => id);
}
function communityPoint(id: string, members: Project[], depth: Depth, middle: number): Community {
  const count = members.length;
  const x = members.reduce((sum, p) => sum + p.x, 0) / count, y = members.reduce((sum, p) => sum + p.y, 0) / count;
  let radius = 0;
  for (const p of members) radius = Math.max(radius, Math.hypot(p.x - x, p.y - y));
  // Editorial names describe the computed membership; they never assign it.
  const name = mostFrequent(members.map(p => p.family)).slice(0, 2).join(" · ");
  return { id, name, x, y, depth, shape: 0, category: mostFrequent(members.map(p => p.category))[0] ?? 0,
    stars: 0, radius, count, members: members.sort(byTitle), medianDay: new Date(middle).toISOString().slice(0, 10) };
}

function dateCommunities(grouped: ReadonlyMap<string, UndatedProject[]>) {
  const parents: Readonly<Record<string, string>> = published.communityGroups;
  const datesByGroup = new Map<string, number[]>();
  const rows = [...grouped].map(([id, members]) => {
    const parent = parents[id];
    if (!parent) throw new Error(`Amas sans groupe : ${id}`);
    const middle = median(members.map(creationDate));
    const siblings = datesByGroup.get(parent);
    if (siblings) siblings.push(middle); else datesByGroup.set(parent, [middle]);
    return { id, members, parent, middle };
  });
  const groupDates = new Map([...datesByGroup].map(([id, dates]) => [id, median(dates)]));
  const epoch = median([...groupDates.values()]);
  return rows.map(({ id, members, parent, middle }) => {
    const groupDate = groupDates.get(parent) ?? middle;
    const plane = calendarDepth(groupDate, epoch), offset = calendarDepth(middle, groupDate);
    const dated = members.map((p): Project => ({ ...p, depth: [plane, offset, calendarDepth(creationDate(p), middle)] }));
    return communityPoint(id, dated, [plane, offset, 0], middle);
  });
}

function loadCatalogue() {
  const addresses: Readonly<Record<string, Address>> = published.positions;
  const categories = source.categories, classes = source.classifications;
  const categoryIds = new Map(categories.map((c, i) => [c.id, i]));
  const classIds = new Map(classes.map((c, i) => [c.id, i]));
  const families = new Map(source.themes.map(t => [t.id, t]));
  const grouped = new Map<string, UndatedProject[]>();
  if (published.datasetId !== source.datasetId || Object.keys(addresses).length !== source.projects.length)
    throw new Error("Le placement ne correspond pas à ce fonds.");
  for (const record of source.projects) {
    const seat = addresses[record.id], category = categoryIds.get(record.categoryId), shape = classIds.get(record.classificationId);
    const family = families.get(record.themeId);
    if (!seat || !Number.isFinite(seat.x) || !Number.isFinite(seat.y) || category === undefined ||
        shape === undefined || !family || family.categoryId !== record.categoryId)
      throw new Error(`Projet sans adresse ou taxonomie valide : ${record.id}`);
    const p = { id: record.id, name: record.title, record, ...seat, category, shape, stars: record.metrics.stars, family: family.label };
    const group = grouped.get(seat.community);
    if (group) group.push(p); else grouped.set(seat.community, [p]);
  }
  const clusters = dateCommunities(grouped).sort(byTitle);
  const datedProjects = new Map(clusters.flatMap(group => group.members.map(p => [p.id, p] as const)));
  const projects = source.projects.map(({ id }) => {
    const project = datedProjects.get(id);
    if (!project) throw new Error(`Projet sans profondeur : ${id}`);
    return project;
  });
  const nodes = new Map(projects.map((p, i) => [p.id, i]));
  const neighbours = new Map<string, { project: Project; weight: number }[]>();
  for (const p of projects) neighbours.set(p.id, []);
  let bridges = 0;
  const edges = source.semanticEdges.map(edge => {
    const a = nodes.get(edge.source), b = nodes.get(edge.target);
    const left = a !== undefined ? projects[a] : undefined, right = b !== undefined ? projects[b] : undefined;
    if (a === undefined || b === undefined || !left || !right) throw new Error("Lien sémantique sans projet.");
    if (left.category !== right.category) bridges++;
    neighbours.get(left.id)?.push({ project: right, weight: edge.weight });
    neighbours.get(right.id)?.push({ project: left, weight: edge.weight });
    return { source: a, target: b, weight: edge.weight };
  });
  for (const group of neighbours.values()) group.sort((a, b) => b.weight - a.weight || byTitle(a.project, b.project));
  const byId = new Map<string, Project | Community>();
  for (const p of [...projects, ...clusters]) byId.set(p.id, p);
  const scene: GraphScene = { projects, clusters, edges };
  return { byId, scene, projects: [...projects].sort(byTitle), clusters, neighbours, categories, classes, families, bridges };
}

export const catalogue = loadCatalogue();
