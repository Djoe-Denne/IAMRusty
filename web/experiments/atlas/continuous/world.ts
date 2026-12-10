import { atlas, atlasGroups, type Place } from "../catalogue";
import { refreshAdditionDates } from "../places";
import { seed, tau, type V3 } from "../space";
import { edgeWeight, weightedSeats } from "./weighted-layout";
import { createSkyGroups, type SkyGroups } from "./sky-semantics";
import { semanticSky } from "./sky-layout";

export type WorldPlate = "strates" | "sillage";
// Distances between territories grow faster than the objects within them.
export const spread = { strates: 2, sillage: 5.5 } as const;
export type Pair = [number, number];
export interface Site {
  node: Place;
  land: Pair;
  landRadius: number;
  sky: V3;
  skyRadius: number;
  diskPhase: number;
}
type TerrainSite = Omit<Site, "sky" | "skyRadius">;
export interface World {
  dense: boolean;
  groups: SkyGroups;
  sites: readonly Site[];
  byId: ReadonlyMap<string, Site>;
  // x, z, inverse footprint radius, height. Also uploaded verbatim to WebGL.
  relief: Float32Array<ArrayBuffer>;
}

// This edition's composition is keyed by permanent IDs, never by display rank.
const homes: Readonly<Record<string, V3>> = {
  terre: [-1.83, .04, .30], systemes: [.12, .23, -1.02],
  arts: [1.90, -.12, .29], matieres: [-.30, -.28, 1.32],
};
const slots: Readonly<Record<string, number>> = {
  eaux: 0, sols: 1, canopes: 2, instruments: 0, calcul: 1, partitions: 0,
  archives: 1, fibres: 0, terres: 1, delta: 0, varech: 1, limon: 2,
  pore: 0, lichen: 1, "sous-bois": 0, veille: 0, chambre: 1, prisme: 2,
  silex: 0, "delta-codec": 1, marees: 0, pli: 1, grain: 0, seuil: 1,
  lisiere: 0, soufflet: 1, engobe: 0, alveole: 1,
};
const unit = (id: string, purpose: string) => seed(`${purpose}/${id}`) / 4294967296;

function locate(node: Place, parent?: Site): TerrainSite {
  const diskPhase = unit(node.id, "inclination") * tau;
  if (!parent) return { node, land: [0, 0], landRadius: 3.2 * spread.strates, diskPhase };
  const ordinal = Object.hasOwn(slots, node.id) ? slots[node.id] : undefined;
  const bearing = ordinal === undefined ? tau * unit(node.id, "bearing") : ordinal * 2.26 + 2.92;
  const weight = edgeWeight(parent.node.id, node.id), rest = 1.12 - .24 * weight;
  const angle = bearing + .63 * Math.sin(parent.diskPhase) + (weight - .5) * .32;
  if (node.kind === "domain") {
    const known = Object.hasOwn(homes, node.id) ? homes[node.id] : undefined;
    const [x, , z] = known ?? [2.4 * Math.cos(angle), 0, 1.4 * Math.sin(angle)];
    const scale = 1 + .06 * weight;
    return { node, land: [x * spread.strates * scale, z * spread.strates * scale], landRadius: 1.76, diskPhase };
  }
  const study = node.kind === "study";
  const radial = ordinal === undefined ? .46 + .27 * unit(node.id, "radius") : .60 + .055 * ordinal;
  const reach = parent.landRadius * radial * rest;
  const land: Pair = [parent.land[0] + reach * Math.cos(angle), parent.land[1] + .76 * reach * Math.sin(angle)];
  return { node, land, landRadius: study ? .62 : .17, diskPhase };
}

// Domain territories are independent from the number of neighbours. Keep
// gaps between groups rather than laying ten equal disks on a rectangular grid.
const surveyHomes: Pair[] = [
  [-3.65, -.26], [.34, -2.04], [3.65, .21], [-.72, 1.89], [-2.57, -1.94],
  [2.43, -1.55], [-1.24, -.10], [1.02, .38], [-3.49, 1.87], [2.29, 1.99],
];
function surveySite(node: Place, parent: Site, seat?: Pair): TerrainSite {
  const slot = node.slot ?? 0, diskPhase = edgeWeight(node.id, "inclination") * tau;
  if (node.kind === "domain") {
    const [x, z] = surveyHomes[slot] ?? [3.6 * Math.cos(diskPhase), 2 * Math.sin(diskPhase)];
    const rest = 1.065 - .13 * edgeWeight(parent.node.id, node.id);
    return { node, land: [x * rest, z * rest], landRadius: .92, diskPhase };
  }
  const family = node.kind === "study", [x, z] = seat ?? [0, 0];
  // Keep the domain's own summit clear of family stations. Distribute them
  // over the surrounding shoulders without piling them onto an inner ring.
  const r = Math.hypot(x, z);
  const scale = family && r > 0 ? Math.sqrt(.14 + .86 * r * r) / r : 1;
  const land: Pair = [parent.land[0] + parent.landRadius * scale * x, parent.land[1] + parent.landRadius * scale * z];
  return { node, land, diskPhase, landRadius: family ? .09 : .0065 };
}

export function createWorld(root: Place, groups?: SkyGroups): World {
  // An independently edited snapshot needs fresh maxima. The canonical
  // catalogue already computed them when it created its projects and groups.
  if (!groups) {
    refreshAdditionDates(root);
    groups = createSkyGroups(root);
  }
  const dense = root.large === true;
  const sites: Site[] = [], byId = new Map<string, Site>(), coefficients: number[] = [];
  const sky = semanticSky(root, groups);
  function visit(node: Place, parent?: Site, seat?: Pair) {
    const address = sky.get(node);
    if (!address) throw new Error(`Missing semantic address for ${node.id}`);
    const terrain = dense && parent ? surveySite(node, parent, seat) : locate(node, parent);
    const site: Site = { ...terrain, ...address };
    sites.push(site); byId.set(node.id, site);
    // In the large survey the 510 domain and family summits make the rock.
    // Projects are stations on that surface, not 50,000 overlapping mountains.
    if (parent && node.kind !== "project") {
      const count = node.kind === "domain" ? node.children.reduce((sum, family) => sum + family.children.length, 0) : node.children.length;
      const summit = .12 + (dense ? .12 : .52) * Math.log2(1 + count);
      // A family has a small station field on a broader shoulder. Overlapping
      // shoulders keep a dense survey walkable between measured summits.
      const footprint = dense ? (node.kind === "study" ? .33 : .40) : site.landRadius;
      coefficients.push(...site.land, 1 / footprint, summit);
    }
    if (!node.children.length) return;
    // Canonical summation order also makes the numerical field independent of fetch order.
    const children = [...node.children].sort((a, b) => a.id < b.id ? -1 : a.id > b.id ? 1 : 0);
    const seats = dense && parent ? weightedSeats(node) : undefined;
    for (const child of children) visit(child, site, seats?.get(child));
  }
  visit(root);
  // Strates above retains its original physical catalogue and coefficients.
  // Only Sillage receives semantic addresses, and virtual groups never create
  // geological summits or increase the canonical site inventory.
  for (const entries of groups.byDomain.values()) {
    for (const node of entries) {
      const address = sky.get(node);
      const parent = node.parent ? byId.get(node.parent.id) : undefined;
      if (!address || !parent) throw new Error(`Missing cluster address or parent for ${node.id}`);
      byId.set(node.id, { node, ...address, land: [...parent.land], landRadius: 0, diskPhase: 0 });
    }
  }
  return { dense, groups, sites, byId, relief: new Float32Array(coefficients) };
}

let fixture: World | undefined;
export function atlasWorld(): World { return fixture ??= createWorld(atlas, atlasGroups()); }
