import source from "./oud-hive-atlas-500-projets.json";
import published from "./layout.json";

const query = new URLSearchParams(typeof location === "undefined" ? "" : location.search);
export const fineMesh = query.get("essai") === "observatoire" && query.get("maillage") === "fin";

const originalPalette = [
  "#80bb91", "#83bbcf", "#c5a176", "#e7c56e", "#b8c878",
  "#e599a6", "#bb9cd6", "#8ba6e2", "#db9974", "#86c6bc",
];
type CategoryBranch = { id: string; label: string; colour: string; families: readonly string[] };
const branches: Readonly<Record<string, readonly CategoryBranch[]>> = {
  "terre-vivante": [
    { id: "eaux-littoraux", label: "Eaux et littoraux", colour: "#87cbbd", families: ["eaux-cotieres", "dunes", "mares", "poissons-migrateurs"] },
    { id: "biodiversite-terrestre", label: "Biodiversité terrestre", colour: "#94cf82", families: ["trames-nocturnes", "flore-friches"] },
  ],
  "climat-territoires": [
    { id: "risques-reliefs", label: "Risques et reliefs", colour: "#83a8e1", families: ["crues-rapides", "feux-paysages", "enneigement"] },
    { id: "microclimats-urbains", label: "Microclimats urbains", colour: "#8bcfe5", families: ["ilots-chaleur", "qualite-air"] },
  ],
  "ville-mobilites": [
    { id: "mobilites-actives", label: "Mobilités actives", colour: "#e5ba86", families: ["velo-quotidien", "trajets-scolaires"] },
    { id: "reseaux-logistique", label: "Réseaux et logistique", colour: "#d1a2bc", families: ["correspondances", "quais-accessibles", "livraisons"] },
  ],
  energie: [
    { id: "batiment-chaleur", label: "Bâtiment et chaleur", colour: "#ecad7c", families: ["chaleur-reseaux", "bati-sobre"] },
    { id: "electricite", label: "Production et usages électriques", colour: "#eed88c", families: ["solaire-toits", "bornes", "flexibilite"] },
  ],
  "agriculture-alimentation": [
    { id: "agroecologie", label: "Agroécologie", colour: "#aaca82", families: ["irrigation", "pollinisateurs", "semences"] },
    { id: "alimentation-proximite", label: "Alimentation de proximité", colour: "#dcad75", families: ["cantines", "collecte-fermiere"] },
  ],
  "sante-solidarites": [
    { id: "soins-prevention", label: "Soins et prévention", colour: "#efa3aa", families: ["acces-soins", "chaleur-sante"] },
    { id: "accompagnement", label: "Solidarités et accompagnement", colour: "#d08ad3", families: ["aidants", "demarches", "solidarite-alimentaire"] },
  ],
  "culture-transmission": [
    { id: "langues-memoires", label: "Langues et mémoires", colour: "#b891da", families: ["memoires-orales", "parlers"] },
    { id: "patrimoines-transmission", label: "Patrimoines et transmission", colour: "#c5b1ed", families: ["patrimoine-bati", "archives-accessibles", "mediation-sciences"] },
  ],
  "economie-circulaire": [
    { id: "reemploi-reparation", label: "Réemploi et réparation", colour: "#72c7b4", families: ["reemploi-materiaux", "reparation", "textiles"] },
    { id: "consigne-compost", label: "Consigne et compost", colour: "#b5d299", families: ["contenants", "compost"] },
  ],
};

const subdivisions = new Map(fineMesh
  ? Object.values(branches).flatMap(categories => categories.flatMap(branch => branch.families.map(id => [id, branch.id] as const)))
  : []);
export const meshCategories = source.categories.flatMap((category, index) => {
  const children = fineMesh ? branches[category.id] : undefined;
  return children ? children.map(({ id, label, colour }) => ({ id, label, colour }))
    : [{ ...category, colour: originalPalette[index] ?? "#a9b8bc" }];
});
export const meshFamilies = source.themes.map(family => ({
  ...family, categoryId: subdivisions.get(family.id) ?? family.categoryId, originalCategoryId: family.categoryId,
}));

const namedRegions = {
  "archipel-amas-oh-acces-soins-etude-03": { id: "groupe-services-quotidiens", name: "Mobilités, énergie et soins" },
  "archipel-amas-oh-accessibilite-web-jeu-de-donnees-01": { id: "groupe-savoirs-services", name: "Accès aux savoirs et aux services" },
  "archipel-amas-oh-acoustique-ouverte-etude-02": { id: "groupe-eaux-versants", name: "Eaux, littoraux et versants" },
  "archipel-amas-oh-cantines-etude-01": { id: "groupe-alimentation-reemploi", name: "Alimentation et réemploi" },
  "archipel-amas-oh-capteurs-citoyens-jeu-de-donnees-02": { id: "groupe-observations-risques", name: "Observations et risques locaux" },
  "archipel-amas-oh-compost-etude-03": { id: "groupe-biodiversite-proximite", name: "Biodiversité de proximité" },
} as const satisfies Readonly<Record<string, { id: string; name: string }>>;
const named = new Map(Object.entries(namedRegions));
const oldClusters: Readonly<Record<string, string>> = published.galaxyClusters;

const pairId = (a: string, b: string) => a < b ? `${a}/${b}` : `${b}/${a}`;
function refineHierarchy() {
  const positions: Readonly<Record<string, { community: string }>> = published.positions;
  const weights = new Map<string, number>();
  const galaxiesIn = new Map<string, string[]>();
  for (const [galaxy, cluster] of Object.entries(oldClusters)) {
    const members = galaxiesIn.get(cluster) ?? [];
    members.push(galaxy);
    galaxiesIn.set(cluster, members);
  }
  for (const edge of source.semanticEdges) {
    const a = positions[edge.source]?.community, b = positions[edge.target]?.community;
    if (!a || !b || a === b || oldClusters[a] !== oldClusters[b]) continue;
    const key = pairId(a, b);
    weights.set(key, (weights.get(key) ?? 0) + edge.weight);
  }
  const galaxyParents: Record<string, string> = {}, clusterParents: Record<string, string> = {};
  const names = new Map<string, string>();
  const coarsePlaces = new Map<string, string>();
  for (const [cluster, galaxies] of galaxiesIn) {
    const group = named.get(cluster) ?? { id: `groupe-${cluster}`, name: "" };
    if (group.name) names.set(group.id, group.name);
    coarsePlaces.set(group.id, cluster);
    const pairs = galaxies.flatMap((a, i) => galaxies.slice(i + 1).map(b => ({ a, b, weight: weights.get(pairId(a, b)) ?? 0 })));
    pairs.sort((a, b) => b.weight - a.weight || pairId(a.a, a.b).localeCompare(pairId(b.a, b.b)));
    const free = new Set(galaxies);
    function assign(assigned: readonly string[]) {
      const newCluster = `amas-fin-${assigned[0] ?? cluster}`;
      clusterParents[newCluster] = group.id;
      coarsePlaces.set(newCluster, cluster);
      for (const galaxy of assigned) {
        galaxyParents[galaxy] = newCluster;
        free.delete(galaxy);
      }
    }
    for (const { a, b, weight } of pairs) if (weight > 0 && free.has(a) && free.has(b)) assign([a, b].sort());
    for (const galaxy of free) assign([galaxy]);
  }
  return { galaxyParents, clusterParents, names, coarsePlaces };
}
const fine = fineMesh ? refineHierarchy() : null;
export const mesh = fine ?? { galaxyParents: oldClusters, clusterParents: null, names: new Map<string, string>() };

export function correspondingRegion(id: string, toFine: boolean) {
  return toFine ? named.get(id)?.id ?? null : fine?.coarsePlaces.get(id) ?? null;
}
