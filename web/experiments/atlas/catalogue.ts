export type Kind = "atlas" | "domain" | "study" | "project";

export interface Place {
  id: string;
  name: string;
  kind: Kind;
  note: string;
  parent: Place | null;
  children: Place[];
  methods: Set<string>;
  projects: number;
  observations: number;
}

function place(id: string, name: string, kind: Kind, note: string, parent: Place | null): Place {
  const entry: Place = {
    id, name, kind, note, parent, children: [], methods: new Set(), projects: 0, observations: 0,
  };
  parent?.children.push(entry);
  return entry;
}

export const atlas = place("atlas", "Atlas", "atlas", "Quatre domaines, un fonds commun de méthodes.", null);
const earth = place("terre", "Terre vivante", "domain", "Prendre le pouls de milieux qui changent plus vite que nos cartes.", atlas);
const systems = place("systemes", "Systèmes ouverts", "domain", "Construire les instruments qui permettent aux autres de chercher.", atlas);
const arts = place("arts", "Arts d’écoute", "domain", "Donner une forme sensible à des phénomènes que l’œil ne perçoit pas.", atlas);
const matter = place("matieres", "Matières actives", "domain", "Observer ce qu’une matière peut faire avant de décider à quoi elle sert.", atlas);

const coast = place("eaux", "Eaux côtières", "study", "Entre l’estuaire et le large, écouter, mesurer et partager.", earth);
const soil = place("sols", "Sols habités", "study", "Lire la vie à quelques centimètres sous nos pieds.", earth);
const canopy = place("canopes", "Canopées", "study", "Mesurer la forêt depuis ses lisières.", earth);
const instruments = place("instruments", "Instruments libres", "study", "Publier des objets de mesure que chacun peut reconstruire.", systems);
const compute = place("calcul", "Calcul frugal", "study", "Faire davantage de science avec moins de calcul.", systems);
const scores = place("partitions", "Partitions situées", "study", "Écrire une partition à partir d’un lieu.", arts);
const archives = place("archives", "Archives sonores", "study", "Conserver les indices acoustiques d’un paysage.", arts);
const fibers = place("fibres", "Fibres et plis", "study", "Faire travailler la structure avant d’ajouter un mécanisme.", matter);
const ceramics = place("terres", "Terres cuites", "study", "Suivre les transformations lentes des argiles.", matter);

// Each count is a fictional number of published observations in the same 30-day window.
function project(parent: Place, id: string, name: string, note: string, observations: number, ...methods: string[]) {
  const sample = place(id, name, "project", note, parent);
  for (let ancestor: Place | null = sample; ancestor; ancestor = ancestor.parent) {
    ancestor.projects++;
    ancestor.observations += observations;
    for (const method of methods) ancestor.methods.add(method);
  }
}

project(coast, "delta", "Hydrophone Delta", "Une bouée ouverte écoute les passages de bateaux et les silences entre deux marées. Ses relevés sont annotés collectivement.", 19, "acoustique passive", "capteurs ouverts");
project(coast, "varech", "Herbier de varech", "Des transects photographiques suivent le retour du varech sur l’estran.", 6, "photogrammétrie", "séries temporelles");
project(coast, "limon", "Limon mobile", "Une sonde optique décrit le trajet des sédiments après la pluie.", 12, "turbidité", "capteurs ouverts");
project(soil, "pore", "Atlas du pore", "Des moulages et des coupes révèlent les passages invisibles dans la terre.", 8, "porosité", "microscopie");
project(soil, "lichen", "Lichen témoin", "Un herbier distribué suit les changements de couleur des lichens urbains.", 4, "colorimétrie", "séries temporelles");
project(canopy, "sous-bois", "Silences du sous-bois", "Un réseau d’écoute décrit les fenêtres de calme à la lisière des forêts.", 11, "acoustique passive", "séries temporelles");
project(instruments, "veille", "Veille de terrain", "Un enregistreur à réparer soi-même tient une saison loin du réseau.", 14, "capteurs ouverts", "basse consommation");
project(instruments, "chambre", "Chambre claire", "Une platine imprimable transforme un téléphone en microscope de terrain.", 7, "microscopie", "fabrication additive");
project(instruments, "prisme", "Prisme de poche", "Un spectromètre de poche mesure la couleur d’un échantillon humide.", 5, "colorimétrie", "capteurs ouverts");
project(compute, "silex", "Noyau Silex", "Un petit moteur archive des séries irrégulières sur une balise autonome.", 16, "compression", "basse consommation");
project(compute, "delta-codec", "Intervalle", "Un format ouvert compresse des suites de mesures sans perdre leurs silences.", 10, "compression", "séries temporelles");
project(scores, "marees", "Partition des marées", "Un ensemble instrumental rejoue les pauses d’un estuaire. La partition est dérivée d’enregistrements immergés.", 13, "acoustique passive", "notation graphique");
project(scores, "pli", "Pli chanté", "Des plis de papier transcrivent les inflexions d’une voix.", 3, "notation graphique", "pliage");
project(archives, "grain", "Grain mémoire", "Une archive libre conserve des timbres courts et leurs conditions de prise.", 7, "compression", "prise de son");
project(archives, "seuil", "Seuil d’aube", "Un carnet rassemble des minutes d’aube enregistrées depuis des fenêtres.", 9, "prise de son", "acoustique passive");
project(fibers, "lisiere", "Lisière souple", "Un tissage change d’ouverture avec l’humidité de l’air.", 15, "tissage", "porosité");
project(fibers, "soufflet", "Soufflet sec", "Des feuilles découpées se déploient sans moteur ni colle.", 4, "pliage", "fabrication additive");
project(ceramics, "engobe", "Engobe témoin", "Des plaques de terre gardent la trace des températures de cuisson.", 6, "colorimétrie", "microscopie");
project(ceramics, "alveole", "Alvéoles", "Une céramique poreuse filtre l’eau par sa seule géométrie.", 8, "porosité", "fabrication additive");

function flatten(node: Place): Place[] {
  return [node, ...node.children.flatMap(flatten)];
}
const all = flatten(atlas);
export const catalogue = new Map(all.map(node => [node.id, node]));
const leaves = all.filter(node => node.kind === "project");
export function lineage(node: Place): Place[] {
  return node.parent ? [...lineage(node.parent), node] : [node];
}
export function shared(a: Place, b: Place) {
  return Array.from(a.methods).filter(method => b.methods.has(method));
}
export function neighbours(node: Place) {
  const domain = node.parent?.parent;
  return leaves.filter(other => other !== node && other.parent?.parent !== domain)
    .map(other => ({ node: other, methods: shared(node, other) }))
    .filter(match => match.methods.length > 0)
    .sort((a, b) => b.methods.length - a.methods.length || a.node.name.localeCompare(b.node.name, "fr"));
}
export function destinations(node: Place): Place[] {
  return node.kind === "project" ? neighbours(node).slice(0, 3).map(match => match.node) : node.children;
}
