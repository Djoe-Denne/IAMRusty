import { refreshAdditionDates, validAddition, type Place } from "../places";

export interface SkyGroups {
  byDomain: ReadonlyMap<Place, readonly Place[]>;
  ofFamily: ReadonlyMap<Place, Place>;
}

interface Topic { name: string; subjects: readonly string[] }
const topic = (name: string, subjects: string): Topic => ({ name, subjects: subjects.split("|") });
// Editorial, offline taxonomy. The column within each topic is a subject, not
// the family's ordinal. The same subject stays together across all readings.
const skyTopics: Readonly<Record<string, readonly Topic[]>> = {
  terre: [
    topic("Eaux et rivages", "estuaires|lagunes|récifs|sources|eaux côtières"),
    topic("Sols et milieux humides", "tourbières|marais|sols habités"),
    topic("Prairies et lisières", "prairies|lisières|dunes"),
    topic("Forêts et canopées", "forêts|canopées"),
  ],
  systemes: [
    topic("Instruments et repères", "capteurs|balises|instruments libres"),
    topic("Machines et automatismes", "automates|machines|circuits"),
    topic("Calcul et modèles", "modèles|calcul frugal"),
    topic("Réseaux et signaux", "réseaux|horloges|signaux|fréquences"),
  ],
  arts: [
    topic("Voix et ensembles", "chœurs|voix"),
    topic("Timbres et résonances", "timbres|résonances|échos"),
    topic("Souffles et silences", "silences|souffles|archives sonores"),
    topic("Rythmes et espaces", "rythmes|salles|intervalles|partitions situées"),
  ],
  matieres: [
    topic("Terres et pigments", "argiles|pigments|terres cuites"),
    topic("Verres et métaux", "verres|métaux"),
    topic("Fibres et structures", "fibres|textiles|plis|fibres et plis"),
    topic("Encres et supports", "encres|résines|papiers"),
  ],
  energies: [
    topic("Vents et moulins", "vents|moulins"),
    topic("Eaux en mouvement", "courants|marées"),
    topic("Réseaux et échanges", "réseaux|échanges|apports"),
    topic("Réserves et usages", "réserves|usages|veilles"),
  ],
  territoires: [
    topic("Places et quartiers", "places|faubourgs|quartiers"),
    topic("Passages et sentiers", "passages|sentiers"),
    topic("Jardins et îlots", "jardins|îlots"),
    topic("Halles et berges", "halles|canaux|berges"),
  ],
  memoires: [
    topic("Récits et langues", "récits|langues"),
    topic("Ateliers et gestes", "ateliers|gestes"),
    topic("Lettres et archives", "lettres|albums|fonds"),
    topic("Fêtes et voyages", "fêtes|traces|voyages"),
  ],
  mobilites: [
    topic("Passages et franchissements", "traversées|seuils"),
    topic("Haltes et correspondances", "escales|haltes|gares"),
    topic("Chemins et itinéraires", "boucles|parcours|détours"),
    topic("Terrains et voies", "pentes|pistes"),
  ],
  climats: [
    topic("Brumes et nuages", "brumes|nuages"),
    topic("Pluies et rosées", "pluies|rosées|orages"),
    topic("Glaces et neiges", "glaces|neiges"),
    topic("Saisons et vents", "saisons|ombres|alizés"),
  ],
  lumieres: [
    topic("Reflets et couleurs", "reflets|couleurs"),
    topic("Spectres et prismes", "spectres|prismes"),
    topic("Halos et éclats", "halos|éclats|aurores"),
    topic("Ombres et horizons", "nocturnes|ombres|horizons"),
  ],
};

export const normalized = (text: string) => text.normalize("NFD").replace(/[\u0300-\u036f]/g, "").toLowerCase();

const themeCandidates = new Map(Object.entries(skyTopics).map(([domain, topics]) => [
  domain,
  topics.flatMap((entry, t) => entry.subjects.map((subject, s) => ({ topic: t, subject: s, word: normalized(subject) })))
    .sort((a, b) => b.word.length - a.word.length),
]));

export function familyTheme(family: Place): { topic: number; subject: number; known: boolean } {
  const name = normalized(family.name);
  // Longest match first: "fibres et plis" is not merely "plis".
  const candidates = themeCandidates.get(family.parent?.id ?? "") ?? [];
  const found = candidates.find(candidate => name === candidate.word || name.endsWith(` ${candidate.word}`));
  return found ? { topic: found.topic, subject: found.subject, known: true } : { topic: 3, subject: 4, known: false };
}

export function createSkyGroups(root: Place): SkyGroups {
  const byDomain = new Map<Place, readonly Place[]>(), ofFamily = new Map<Place, Place>();
  refreshAdditionDates(root);
  if (!root.large) return { byDomain, ofFamily };
  for (const domain of root.children) {
    const topics = skyTopics[domain.id];
    if (!topics) continue; // An unknown domain has no invented thematic claim.
    const groups: Place[] = topics.map((entry, slot) => ({
      id: `${domain.id}-amas-${String(slot + 1)}`, name: entry.name, kind: "cluster",
      note: `Recherches fictives autour de ces sujets : ${entry.subjects.join(", ")}.`,
      parent: domain, children: [], methods: new Set(), projects: 0, observations: 0, slot,
    }));
    let unknown = 0;
    for (const family of domain.children) {
      const theme = familyTheme(family), group = groups[theme.topic];
      if (!group) throw new Error(`Missing thematic group for ${family.id}`);
      if (!theme.known) unknown++;
      group.children.push(family); ofFamily.set(family, group);
      group.projects += family.projects; group.observations += family.observations;
      for (const method of family.methods) group.methods.add(method);
      if (validAddition(family.lastAddedOn) && (!group.lastAddedOn || group.lastAddedOn < family.lastAddedOn)) group.lastAddedOn = family.lastAddedOn;
    }
    const fallback = groups[3];
    if (unknown && fallback) fallback.note += ` ${String(unknown)} famille(s) sans thème reconnu, rangée(s) provisoirement ici.`;
    // Virtual children reference canonical families; parent pointers are untouched.
    for (const group of groups) group.children.sort((a, b) => a.id < b.id ? -1 : a.id > b.id ? 1 : 0);
    byDomain.set(domain, groups);
  }
  return { byDomain, ofFamily };
}
