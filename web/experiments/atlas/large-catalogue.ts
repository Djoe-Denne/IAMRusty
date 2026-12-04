import { place, project, refreshAdditionDates, type Place } from "./places";

// Five readings of ten subjects give each domain fifty families. Authored
// families and projects occupy the first seats, including the Delta passage.
const themes = [
  ["terre", "Terre vivante", "des estuaires|des tourbières|des prairies|des lagunes|des lisières|des récifs|des sources|des dunes|des marais|des forêts"],
  ["systemes", "Systèmes ouverts", "des capteurs|des balises|des automates|des réseaux|des horloges|des machines|des modèles|des signaux|des fréquences|des circuits"],
  ["arts", "Arts d’écoute", "des échos|des timbres|des chœurs|des silences|des souffles|des voix|des résonances|des rythmes|des salles|des intervalles"],
  ["matieres", "Matières actives", "des argiles|des encres|des verres|des fibres|des pigments|des résines|des métaux|des textiles|des papiers|des plis"],
  ["energies", "Énergies locales", "des vents|des courants|des moulins|des réseaux|des marées|des réserves|des usages|des apports|des veilles|des échanges"],
  ["territoires", "Territoires habités", "des places|des passages|des faubourgs|des jardins|des halles|des canaux|des quartiers|des sentiers|des berges|des îlots"],
  ["memoires", "Mémoires collectives", "des récits|des ateliers|des gestes|des fêtes|des lettres|des albums|des fonds|des langues|des traces|des voyages"],
  ["mobilites", "Mobilités douces", "des traversées|des escales|des haltes|des boucles|des pentes|des seuils|des gares|des pistes|des parcours|des détours"],
  ["climats", "Climats sensibles", "des brumes|des pluies|des glaces|des saisons|des ombres|des nuages|des neiges|des orages|des rosées|des alizés"],
  ["lumieres", "Lumières et images", "des reflets|des spectres|des halos|des prismes|des éclats|des couleurs|des nocturnes|des ombres|des horizons|des aurores"],
] as const;
const readings = ["Atlas", "Relevés", "Carnets", "Cycles", "Portraits"];
const objects = ["Station", "Sonde", "Carte", "Cahier", "Observatoire", "Balise", "Veille", "Étude", "Traverse", "Inventaire"];
const locations = ["du Levant", "des Saules", "du Ponant", "de la Lande", "des Roches", "de l’Île", "du Col", "des Rives", "du Plateau", "du Nord"];
const methods = ["cartographie", "séries temporelles", "photogrammétrie", "capteurs ouverts", "colorimétrie",
  "acoustique passive", "photographie", "enquête de terrain", "dessin d’observation", "mesure optique"];
const number = (n: number) => String(n).padStart(2, "0");
// Explicit fictional campaign starts, not a clock, hash, or display ordering.
// The five readings are successive campaigns, subjects start thirty days apart,
// and ten field settings enter on successive days in ten overlapping waves.
const campaignStarts: Readonly<Record<string, string>> = {
  terre: "2024-01-01", systemes: "2022-01-01", arts: "2023-02-01",
  matieres: "2023-06-01", energies: "2021-03-01", territoires: "2024-04-01",
  memoires: "2020-05-01", mobilites: "2025-01-01", climats: "2024-07-01", lumieres: "2022-09-01",
};
function campaignAdditions(domain: string, family: number, cache: Map<number, string>, authoredStart?: string) {
  const campaignStart = authoredStart ?? campaignStarts[domain];
  if (!campaignStart) throw new Error(`Missing fictional campaign start for ${domain}`);
  const start = Date.parse(`${campaignStart}T00:00:00Z`);
  const campaign = authoredStart ? 0 : Math.floor(family / 10) * 60 + family % 10 * 30;
  return Array.from({ length: 100 }, (_, entry) => {
    const days = campaign + Math.floor(entry / 10) * 2 + entry % 10;
    const timestamp = start + days * 86_400_000;
    let date = cache.get(timestamp);
    if (!date) { date = new Date(timestamp).toISOString().slice(0, 10); cache.set(timestamp, date); }
    return date;
  });
}
function word(words: readonly string[], index: number) {
  const value = words[index % words.length];
  if (!value) throw new Error("Missing word in the Atlas fixture");
  return value;
}

export function expandCatalogue(root: Place) {
  if (root.large) return;
  const dates = new Map<number, string>();
  for (const [d, [id, name, list]] of themes.entries()) {
    const domain = root.children.find(child => child.id === id)
      ?? place(id, name, "domain", `Cinquante familles pour explorer ${name.toLocaleLowerCase("fr")}.`, root);
    domain.slot = d;
    const subjects = list.split("|");
    for (let f = 0; f < 50; f++) {
      const familyName = `${word(readings, Math.floor(f / 10))} ${word(subjects, f)}`;
      const family = domain.children[f] ?? place(`${id}-f${number(f + 1)}`, familyName, "study",
        `Cent projets fictifs composent cette série de ${domain.name}.`, domain);
      family.slot ??= f;
      const code = `${String.fromCharCode(65 + d)}${number(f + 1)}`;
      // Complete an authored family's existing fictional field campaign,
      // rather than fabricating a years-long cloud around its original stars.
      const authoredDate = family.children.map(entry => entry.lastAddedOn).filter((date): date is string => !!date).sort()[0];
      const authoredStart = authoredDate ? `${authoredDate.slice(0, 7)}-01` : undefined;
      const additions = campaignAdditions(id, f, dates, authoredStart);
      for (let p = 0; p < 100; p++) {
        const existing = family.children[p];
        if (existing) { existing.slot ??= p; continue; }
        const title = `${word(objects, Math.floor(p / 10) + f)} ${word(locations, p + d)} · ${code}`;
        const m = (p + f + 3 * d) % methods.length;
        const a = word(methods, m), b = word(methods, m + 1 + f % 7);
        const note = `${family.name} : cette équipe fictive associe ${a} et ${b} pour sa campagne de terrain.`;
        const entry = project(family, `${family.id}-p${number(p + 1)}`, title, note, 1 + (p * 11 + f * 7 + d * 3) % 29, a, b);
        entry.slot = p;
        const addition = additions[p];
        if (!addition) throw new Error("Missing fictional project addition");
        entry.lastAddedOn = addition;
      }
    }
  }
  root.note = "Dix domaines, cinq cents familles et cinquante mille projets fictifs à explorer.";
  root.large = true;
  // One bottom-up pass, not an ancestor rescan for each of the 50,000 leaves.
  refreshAdditionDates(root);
}

// Offer one actual shared-method project per other domain. Start at the
// corresponding station in each domain, rather than sorting 50,000 leaves.
export function largePassages(node: Place, root: Place) {
  const source = node.parent?.parent, exits: Place[] = [];
  if (!source) return exits;
  const methodsInUse = Array.from(node.methods);
  for (let hop = 1; hop < root.children.length && exits.length < 3; hop++) {
    const domain: Place | undefined = root.children[((source.slot ?? 0) + hop) % root.children.length];
    if (!domain || domain === source) continue;
    for (let f = 0; f < domain.children.length; f++) {
      const family = domain.children[((node.parent?.slot ?? 0) + f) % domain.children.length];
      if (!family) continue;
      let found: Place | undefined;
      for (let p = 0; p < family.children.length; p++) {
        const other = family.children[((node.slot ?? 0) + p) % family.children.length];
        if (other && methodsInUse.some(method => other.methods.has(method))) { found = other; break; }
      }
      if (found) { exits.push(found); break; }
    }
  }
  return exits;
}
