import { atlas, type Place } from "../catalogue";
import { seed, tau, type V3 } from "../space";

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
export interface World {
  dense: boolean;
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

function inDisk(parent: Site, r: number, angle: number, lift: number): V3 {
  const a = parent.diskPhase * .74, b = .16 + .64 * Math.sin(parent.diskPhase * 1.7);
  const x = r * Math.cos(angle), z = r * Math.sin(angle);
  const lateral = z * Math.cos(b) - lift * Math.sin(b);
  const scale = parent.skyRadius;
  return [parent.sky[0] + scale * (x * Math.cos(a) - lateral * Math.sin(a)),
    parent.sky[1] + scale * (lift * Math.cos(b) + z * Math.sin(b)),
    parent.sky[2] + scale * (x * Math.sin(a) + lateral * Math.cos(a))];
}

function locate(node: Place, parent?: Site): Site {
  const diskPhase = unit(node.id, "inclination") * tau;
  if (!parent) return { node, land: [0, 0], landRadius: 3.2 * spread.strates, sky: [0, 0, 0], skyRadius: 3.2 * spread.sillage, diskPhase };
  const ordinal = Object.hasOwn(slots, node.id) ? slots[node.id] : undefined;
  const bearing = ordinal === undefined ? tau * unit(node.id, "bearing") : ordinal * 2.26 + 2.92;
  const angle = bearing + .63 * Math.sin(parent.diskPhase);
  if (node.kind === "domain") {
    const known = Object.hasOwn(homes, node.id) ? homes[node.id] : undefined;
    const [x, y, z] = known ?? [2.4 * Math.cos(angle), .3 * Math.sin(diskPhase), 1.4 * Math.sin(angle)];
    const sky: V3 = [x * spread.sillage, y * spread.sillage, z * spread.sillage];
    return { node, sky, land: [x * spread.strates, z * spread.strates], landRadius: 1.76, skyRadius: 1.92, diskPhase };
  }
  const study = node.kind === "study";
  const radial = ordinal === undefined ? .46 + .27 * unit(node.id, "radius") : .60 + .055 * ordinal;
  const reach = parent.landRadius * radial;
  const land: Pair = [parent.land[0] + reach * Math.cos(angle), parent.land[1] + .76 * reach * Math.sin(angle)];
  const grain = unit(node.id, "arm-radius");
  const r = ordinal === undefined ? .27 + .58 * grain : .34 + .235 * ordinal + .04 * grain;
  const arm = (ordinal ?? seed(node.id)) % 2;
  const phi = parent.diskPhase + 4.8 * Math.sqrt(r + .04) + Math.PI * arm + .12 * Math.sin(diskPhase);
  const sky: V3 = study ? [parent.sky[0] + parent.skyRadius * .77 * Math.cos(angle),
    parent.sky[1] + parent.skyRadius * .23 * Math.sin(angle + diskPhase),
    parent.sky[2] + parent.skyRadius * .70 * Math.sin(angle)] : inDisk(parent, r, phi, .012 * Math.sin(phi));
  return { node, land, sky, landRadius: study ? .62 : .17, skyRadius: study ? .38 : .024, diskPhase };
}

// A permanent survey plan for the ten domains. Within each territory, the
// golden-angle seats fill a disk instead of stacking 50 or 100 items on a ring.
const surveyHomes: Pair[] = [
  [-3.40, .15], [0, -1.92], [3.40, .10], [-.37, 1.95], [-3.65, -1.93],
  [3.30, -1.92], [-1.18, .06], [1.12, -.15], [-3.12, 2.10], [2.86, 2.00],
];
function surveySite(node: Place, parent: Site): Site {
  const slot = node.slot ?? 0, diskPhase = unit(node.id, "inclination") * tau;
  if (node.kind === "domain") {
    const [x, z] = surveyHomes[slot] ?? [3.6 * Math.cos(diskPhase), 2 * Math.sin(diskPhase)];
    return { node, land: [x, z], landRadius: .92, sky: [x * 3.05, -z * 2.15, z * 2.4], skyRadius: 1.92, diskPhase };
  }
  const family = node.kind === "study", capacity = family ? 50 : 100;
  const r = .89 * Math.sqrt((slot + .5) / capacity), angle = slot * 2.39996323 + parent.diskPhase;
  const x = r * Math.cos(angle), z = r * Math.sin(angle);
  const land: Pair = [parent.land[0] + parent.landRadius * x, parent.land[1] + parent.landRadius * z];
  const sky: V3 = family ? [parent.sky[0] + parent.skyRadius * x,
    parent.sky[1] + parent.skyRadius * (.62 * z + .08 * Math.cos(diskPhase)),
    parent.sky[2] - parent.skyRadius * .78 * z] : inDisk(parent, r, angle, .018 * Math.sin(diskPhase));
  return { node, land, sky, diskPhase, landRadius: family ? .09 : .0065, skyRadius: family ? .15 : .0065 };
}

export function createWorld(root: Place): World {
  const dense = root.large === true;
  const sites: Site[] = [], byId = new Map<string, Site>(), coefficients: number[] = [];
  function visit(node: Place, parent?: Site) {
    const site = dense && parent ? surveySite(node, parent) : locate(node, parent);
    sites.push(site); byId.set(node.id, site);
    // In the large survey the 510 domain and family summits make the rock.
    // Projects are stations on that surface, not 50,000 overlapping mountains.
    if (parent && !(dense && node.kind === "project")) {
      const base = node.kind === "domain" ? (dense ? .59 : 1.24) : node.kind === "study" ? (dense ? .055 : .26) : .059;
      coefficients.push(...site.land, 1 / site.landRadius, base * (.94 + .12 * unit(node.id, "summit")));
    }
    // Canonical summation order also makes the numerical field independent of fetch order.
    const children = [...node.children].sort((a, b) => a.id < b.id ? -1 : a.id > b.id ? 1 : 0);
    for (const child of children) visit(child, site);
  }
  visit(root);
  return { dense, sites, byId, relief: new Float32Array(coefficients) };
}

let fixture: World | undefined;
export function atlasWorld(): World { return fixture ??= createWorld(atlas); }
