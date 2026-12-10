import { validAddition, type Place } from "../places";
import type { V3 } from "../space";
import { familyTheme, normalized, type SkyGroups } from "./sky-semantics";

type XY = readonly [number, number];
// Editorial coordinates: living landscapes on the left, instruments and
// fabrication on the right, cultural readings above, movement below.
// In particular Mobilités adjoins Territoires, not Systèmes; Systèmes adjoins
// Énergies and Matières. No data order or count contributes to these addresses.
const domains: Readonly<Record<string, XY>> = {
  terre: [-3.9, .8], systemes: [6.3, -.6], arts: [.2, 4.8], matieres: [3.2, 1.8],
  energies: [2.7, -2], territoires: [-5.7, -2.7], memoires: [-3.4, 4.5],
  mobilites: [-2, -3.6], climats: [-7.5, 4.5], lumieres: [6.4, 4.7],
};
// A single fixed scale preserves the editorial neighbourhoods while keeping
// the complete 2.35-radius domain envelopes disjoint in both editions.
const domainSpacing = 1.34;
const pockets: readonly XY[] = [[-1, .86], [.99, .93], [-.94, -.95], [1.06, -.88]];
function pocketFor(slot: number): XY {
  const pocket = pockets[slot];
  if (!pocket) throw new Error(`Unknown thematic pocket ${String(slot)}`);
  return pocket;
}
const readings = ["atlas", "releves", "carnets", "cycles", "portraits"];
// Fixed subject neighbourhoods form an uneven constellation, not columns.
// Each reading has a short asymmetric address around its subject, oriented
// differently for each neighbourhood. Identity, not population/order, selects
// these offsets. The fifth centre is reserved for authored/unknown subjects.
const subjectHomes: readonly XY[] = [[-.39, .28], [.35, .24], [.12, -.43], [-.60, -.43], [.68, -.40]];
const readingHomes: readonly XY[] = [[-.19, -.06], [.01, -.21], [.21, -.02], [.10, .19], [-.14, .18]];
const subjectAngles = [0, .38, -.27, .62, -.43] as const;
function familyAddress(subject: number, reading: number): XY {
  const centre = subjectHomes[subject], angle = subjectAngles[subject];
  if (!centre || angle === undefined) throw new Error(`Unknown subject address ${String(subject)}`);
  const local: XY = reading < 0 ? [.035, .04] : readingHomes[reading] ?? [.035, .04];
  return [centre[0] + local[0] * Math.cos(angle) - local[1] * Math.sin(angle),
    centre[1] + local[0] * Math.sin(angle) + local[1] * Math.cos(angle)];
}
const authored: Readonly<Record<string, XY>> = {
  // Authored studies sit on the interstitial axes of the generated role/site
  // lattice. Instrumental readings are left, image/material readings right,
  // and a third field reading above; no star obscures a generated neighbour.
  delta: [-.328, 0], varech: [.328, 0], limon: [0, .328],
  pore: [.328, 0], lichen: [-.328, 0], "sous-bois": [0, .328],
  veille: [-.328, 0], chambre: [.328, 0], prisme: [0, .328],
  silex: [-.328, 0], "delta-codec": [.328, 0],
  marees: [-.328, 0], pli: [.328, 0], grain: [-.328, 0], seuil: [.328, 0],
  lisiere: [-.328, 0], soufflet: [.328, 0], engobe: [-.328, 0], alveole: [.328, 0],
};
// These are roles and field settings, not ranks. Generated projects cover all
// 100 role/setting combinations once per family.
const objects = ["station", "sonde", "balise", "observatoire", "veille", "etude", "traverse", "carte", "cahier", "inventaire"];
const locations = ["du levant", "du ponant", "du nord", "du col", "du plateau", "des roches", "de la lande", "des saules", "des rives", "de l’ile"];
const methodAddresses: Readonly<Record<string, XY>> = {
  "capteurs ouverts": [-.4, .2], "basse consommation": [-.4, -.2], compression: [.3, -.3],
  microscopie: [-.2, .4], colorimétrie: [.2, .4], photogrammétrie: [.4, .2],
  "séries temporelles": [.2, -.4], "acoustique passive": [-.2, -.4],
  "notation graphique": [.4, -.2], "prise de son": [-.4, -.4], pliage: [.4, .4],
  tissage: [.3, .3], porosité: [-.3, .3], "fabrication additive": [-.3, -.3],
};

// Identity is used only for a tiny stable tie-breaking offset, never for a
// theme, campaign date, or semantic region. Encoding is not a PRNG/hash.
function tie(id: string): XY {
  const suffix = /(?:-p|-f)(\d+)$/.exec(id);
  let encoded = 0;
  for (const character of id.slice(-6)) encoded = encoded * 129 + (character.codePointAt(0) ?? 0);
  const serial = suffix?.[1];
  const address = serial ? Number(serial) : encoded;
  return [((address % 17) - 8) * .00012, ((Math.floor(address / 17) % 17) - 8) * .00012];
}

function additionDepth(node: Place) {
  // Fixed, UTC epoch and scale: adding a newer project moves only the affected
  // aggregate depths. Unknown is a separate back plane, never "today".
  return validAddition(node.lastAddedOn)
    ? (Date.parse(`${node.lastAddedOn}T00:00:00Z`) - Date.UTC(2020, 0, 1)) / 86_400_000 / 365.25 * .7 - 2
    : -3;
}

function projectAddress(node: Place, titleSeats: Map<string, XY>): XY {
  const known = authored[node.id];
  if (known) return known;
  // The generated family code changes, but the same 100 role/setting titles
  // recur throughout the edition. Only those recognized seats can be reused.
  const separator = node.name.lastIndexOf(" ·");
  const stem = separator < 0 ? "" : node.name.slice(0, separator);
  const previous = titleSeats.get(stem);
  if (previous) return previous;
  const name = normalized(node.name);
  const role = objects.findIndex(object => name.startsWith(`${object} `));
  const setting = locations.findIndex(location => name.includes(` ${location} ·`));
  if (role >= 0 && setting >= 0) {
    // A square-to-disk map preserves the two thematic axes without corners
    // escaping the galaxy. Fixed coordinates, even if a neighbour is removed.
    const x = (role - 4.5) / 5, y = (setting - 4.5) / 5;
    const xy: XY = [.82 * x * Math.sqrt(1 - y * y / 2), .82 * y * Math.sqrt(1 - x * x / 2)];
    if (stem) titleSeats.set(stem, xy);
    return xy;
  }
  const methods = [...node.methods].sort().map(method => methodAddresses[method]).filter((entry): entry is XY => !!entry);
  const offset = tie(node.id);
  if (!methods.length) return offset; // Neutral: no invented semantic evidence.
  return [methods.reduce((n, p) => n + p[0], 0) / methods.length + offset[0],
    methods.reduce((n, p) => n + p[1], 0) / methods.length + offset[1]];
}

export interface SkyAddress { sky: V3; skyRadius: number }
export function semanticSky(root: Place, groups: SkyGroups): ReadonlyMap<Place, SkyAddress> {
  const result = new Map<Place, SkyAddress>();
  const dense = root.large === true;
  const depths = new Map<string, number>();
  const titleSeats = new Map<string, XY>();
  const depthFor = (node: Place) => {
    const date = node.lastAddedOn;
    if (!date) return -3;
    let depth = depths.get(date);
    if (depth === undefined) { depth = additionDepth(node); depths.set(date, depth); }
    return depth;
  };
  const add = (node: Place, xy: XY, skyRadius: number) => {
    const address: SkyAddress = { sky: [xy[0], xy[1], depthFor(node)], skyRadius };
    result.set(node, address); return address;
  };
  add(root, [0, 0], 11);
  for (const domain of root.children) {
    const editorial = domains[domain.id] ?? [0, 0];
    const home: XY = [editorial[0] * domainSpacing, editorial[1] * domainSpacing];
    add(domain, home, 2.35);
    for (const group of groups.byDomain.get(domain) ?? []) {
      const pocket = pocketFor(group.slot ?? 0);
      add(group, [home[0] + pocket[0], home[1] + pocket[1]], 1.12);
    }
    for (const family of domain.children) {
      const theme = familyTheme(family), pocket = pocketFor(theme.topic);
      const name = normalized(family.name);
      const reading = readings.findIndex(prefix => name.startsWith(`${prefix} `));
      const local = familyAddress(theme.subject, reading);
      const neutral = theme.known ? [0, 0] : tie(family.id);
      const xy: XY = [home[0] + pocket[0] + local[0] + neutral[0], home[1] + pocket[1] + local[1] + neutral[1]];
      // Star addresses use a fixed local unit, not this population-dependent
      // envelope: a new project can enlarge a disk without moving its peers.
      const unit = dense ? .10 : .38;
      // Visible area represents population alone. Time span belongs to camera
      // fitting, never to the count-encoding face-on galaxy disk.
      const radius = dense ? .11 * Math.sqrt((family.children.length + 4) / 104)
        : .22 * Math.sqrt((family.children.length + 2) / 5);
      add(family, xy, radius);
      for (const node of family.children) {
        const local = projectAddress(node, titleSeats);
        add(node, [xy[0] + unit * local[0], xy[1] + unit * local[1]], dense ? .0025 : .016);
      }
    }
  }
  return result;
}
