import { atlas, type Place } from "../catalogue";
import { seed, tau, type V3 } from "../space";
import { edgeWeight, weightedSeats } from "./weighted-layout";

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

function inDisk(parent: Site, r: number, angle: number, lift: number, scale: number): V3 {
  const a = parent.diskPhase * .74, b = .16 + .64 * Math.sin(parent.diskPhase * 1.7);
  const x = r * Math.cos(angle), z = r * Math.sin(angle);
  const lateral = z * Math.cos(b) - lift * Math.sin(b);
  return [parent.sky[0] + scale * (x * Math.cos(a) - lateral * Math.sin(a)),
    parent.sky[1] + scale * (lift * Math.cos(b) + z * Math.sin(b)),
    parent.sky[2] + scale * (x * Math.sin(a) + lateral * Math.cos(a))];
}

function locate(node: Place, parent?: Site): Site {
  const diskPhase = unit(node.id, "inclination") * tau;
  if (!parent) return { node, land: [0, 0], landRadius: 3.2 * spread.strates, sky: [0, 0, 0], skyRadius: 3.2 * spread.sillage, diskPhase };
  const ordinal = Object.hasOwn(slots, node.id) ? slots[node.id] : undefined;
  const bearing = ordinal === undefined ? tau * unit(node.id, "bearing") : ordinal * 2.26 + 2.92;
  const weight = edgeWeight(parent.node.id, node.id), rest = 1.12 - .24 * weight;
  const angle = bearing + .63 * Math.sin(parent.diskPhase) + (weight - .5) * .32;
  if (node.kind === "domain") {
    const known = Object.hasOwn(homes, node.id) ? homes[node.id] : undefined;
    const [x, y, z] = known ?? [2.4 * Math.cos(angle), .3 * Math.sin(diskPhase), 1.4 * Math.sin(angle)];
    const scale = 1 + .06 * weight;
    const sky: V3 = [x * spread.sillage * scale, y * spread.sillage, z * spread.sillage * scale];
    return { node, sky, land: [x * spread.strates * scale, z * spread.strates * scale], landRadius: 1.76, skyRadius: 1.92, diskPhase };
  }
  const study = node.kind === "study";
  const radial = ordinal === undefined ? .46 + .27 * unit(node.id, "radius") : .60 + .055 * ordinal;
  const reach = parent.landRadius * radial * rest;
  const land: Pair = [parent.land[0] + reach * Math.cos(angle), parent.land[1] + .76 * reach * Math.sin(angle)];
  const grain = unit(node.id, "arm-radius");
  const r = ordinal === undefined ? .27 + .58 * grain : .34 + .235 * ordinal + .04 * grain;
  const arm = (ordinal ?? seed(node.id)) % 2;
  const phi = parent.diskPhase + 4.8 * Math.sqrt(r + .04) + Math.PI * arm + .12 * Math.sin(diskPhase);
  const sky: V3 = study ? [parent.sky[0] + parent.skyRadius * .77 * rest * Math.cos(angle),
    parent.sky[1] + parent.skyRadius * .23 * Math.sin(angle + diskPhase),
    parent.sky[2] + parent.skyRadius * .70 * rest * Math.sin(angle)] : inDisk(parent, r * rest, phi, .012 * Math.sin(phi), .38);
  return { node, land, sky, landRadius: study ? .62 : .17, skyRadius: study ? .26 * Math.sqrt(.5 + node.children.length) : .024, diskPhase };
}

// Domain territories are independent from the number of neighbours. Keep
// gaps between groups rather than laying ten equal disks on a rectangular grid.
const surveyHomes: Pair[] = [
  [-3.65, -.26], [.34, -2.04], [3.65, .21], [-.72, 1.89], [-2.57, -1.94],
  [2.43, -1.55], [-1.24, -.10], [1.02, .38], [-3.49, 1.87], [2.29, 1.99],
];
// The initial survey's stars have permanent seats; subsequent additions can
// enlarge the luminous disk without changing those seats.
const surveyDisk = .15;
function surveySite(node: Place, parent: Site, seat?: Pair): Site {
  const slot = node.slot ?? 0, diskPhase = edgeWeight(node.id, "inclination") * tau;
  if (node.kind === "domain") {
    const [x, z] = surveyHomes[slot] ?? [3.6 * Math.cos(diskPhase), 2 * Math.sin(diskPhase)];
    const rest = 1.065 - .13 * edgeWeight(parent.node.id, node.id);
    return { node, land: [x * rest, z * rest], landRadius: .92,
      sky: [x * 3.05 * rest, -z * 2.15 * rest, z * 2.4 * rest], skyRadius: 1.92, diskPhase };
  }
  const family = node.kind === "study", [x, z] = seat ?? [0, 0];
  // Keep the domain's own summit clear of family stations. Distribute them
  // over the surrounding shoulders without piling them onto an inner ring.
  const r = Math.hypot(x, z);
  const scale = family && r > 0 ? Math.sqrt(.14 + .86 * r * r) / r : 1;
  const land: Pair = [parent.land[0] + parent.landRadius * scale * x, parent.land[1] + parent.landRadius * scale * z];
  const sky: V3 = family ? [parent.sky[0] + parent.skyRadius * x,
    parent.sky[1] + parent.skyRadius * (.62 * z + .08 * Math.cos(diskPhase)),
    parent.sky[2] - parent.skyRadius * .78 * z] : inDisk(parent, r, Math.atan2(z, x),
      .013 * Math.sin(diskPhase), surveyDisk);
  return { node, land, sky, diskPhase, landRadius: family ? .09 : .0065,
    skyRadius: family ? surveyDisk * Math.sqrt((5 + node.children.length) / 105) : .0065 };
}

export function createWorld(root: Place): World {
  const dense = root.large === true;
  const sites: Site[] = [], byId = new Map<string, Site>(), coefficients: number[] = [];
  function visit(node: Place, parent?: Site, seat?: Pair) {
    const site = dense && parent ? surveySite(node, parent, seat) : locate(node, parent);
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
  return { dense, sites, byId, relief: new Float32Array(coefficients) };
}

let fixture: World | undefined;
export function atlasWorld(): World { return fixture ??= createWorld(atlas); }
