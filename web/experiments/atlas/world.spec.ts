import { expect, test } from "@playwright/test";
import { atlas, type Place } from "./catalogue";
import { chartAt, elevation, landmarkInRock, outline, sampleAxis } from "./continuous/geology";
import { frameSite, interpolatePose, worldCamera, zoomPose } from "./continuous/navigation";
import { screenPoint } from "./continuous/projection";
import { createWorld, type Site, type World } from "./continuous/world";

function find(world: World, id: string) {
  const place = world.byId.get(id);
  if (!place) throw new Error(`Unknown fixture: ${id}`);
  return place;
}
const coords = (s: Site) => [s.land, s.landRadius, s.sky, s.skyRadius, s.diskPhase];
// Chronological depth can change when a newer descendant is added; the
// permanent semantic address is XY. Strates and disk orientation stay fixed.
const address = (s: Site) => [s.land, s.sky.slice(0, 2), s.diskPhase];
function clone(node: Place, parent: Place | null = null): Place {
  const copy = { ...node, parent, methods: new Set(node.methods), children: [] as Place[] };
  copy.children = [...node.children].reverse().map(child => clone(child, copy));
  return copy;
}

test("each domain has its own territory on the slab and in the sky", () => {
  const domains = createWorld(atlas).sites.filter(site => site.node.kind === "domain");
  for (const [i, a] of domains.entries()) for (const b of domains.slice(i + 1)) {
    expect(Math.hypot(a.land[0] - b.land[0], a.land[1] - b.land[1])).toBeGreaterThan(a.landRadius + b.landRadius);
    expect(Math.hypot(a.sky[0] - b.sky[0], a.sky[1] - b.sky[1], a.sky[2] - b.sky[2])).toBeGreaterThan(a.skyRadius + b.skyRadius);
  }
});

test("a fixed catalogue has identical addresses, samples and disk orientations in any arrival order", () => {
  const a = createWorld(atlas), b = createWorld(clone(atlas));
  expect(a.sites).toHaveLength(33);
  expect(a.relief).toEqual(b.relief);
  for (const site of a.sites) {
    const other = find(b, site.node.id);
    expect(coords(site)).toEqual(coords(other));
    for (const tool of [0, .183, .7, 1]) expect(landmarkInRock(a, site, tool)).toEqual(landmarkInRock(b, other, tool));
    if (site.node.kind !== "project" || !site.node.parent) continue;
    const galaxy = find(a, site.node.parent.id);
    const distance = Math.hypot(site.sky[0] - galaxy.sky[0], site.sky[1] - galaxy.sky[1], site.sky[2] - galaxy.sky[2]);
    expect(distance + site.skyRadius).toBeLessThan(galaxy.skyRadius);
  }
});

test("observations preserve physical sizes and a project addition preserves existing addresses", () => {
  const baseline = createWorld(atlas), snapshot = clone(atlas), fresh = createWorld(snapshot);
  const delta = find(fresh, "delta").node;
  for (let ancestor: Place | null = delta; ancestor; ancestor = ancestor.parent) ancestor.observations++;
  const observed = createWorld(snapshot);
  expect(find(observed, "delta").node.observations).toBe(20);
  expect(observed.relief).toEqual(baseline.relief);
  for (const site of baseline.sites) expect(coords(find(observed, site.node.id))).toEqual(coords(site));
  const coast = find(fresh, "eaux").node;
  coast.children.unshift({ ...delta, id: "nouvelle-bouee", parent: coast, observations: 3 });
  for (let ancestor: Place | null = coast; ancestor; ancestor = ancestor.parent) { ancestor.projects++; ancestor.observations += 3; }
  const larger = createWorld(snapshot);
  for (const s of baseline.sites) expect(address(find(larger, s.node.id))).toEqual(address(s));
  expect(find(larger, "eaux").skyRadius).toBeGreaterThan(find(baseline, "eaux").skyRadius);
  for (const s of baseline.sites.filter(s => !["atlas", "terre", "eaux"].includes(s.node.id))) {
    expect(coords(find(larger, s.node.id)), `${s.node.id}: unrelated size and orientation guards`).toEqual(coords(s));
  }
  const addition = find(larger, "nouvelle-bouee");
  expect(elevation(larger, ...addition.land)).toBeGreaterThan(elevation(baseline, ...addition.land));
  for (const s of baseline.sites.filter(s => s.node.parent?.parent?.id === "arts")) {
    expect(elevation(larger, ...s.land)).toBe(elevation(baseline, ...s.land));
  }
});

test("actual projects enlarge a family disk and raise uncapped rock at fixed family and domain addresses", () => {
  const root = clone(atlas), baseline = createWorld(root);
  const family = find(baseline, "eaux").node, template = family.children[0];
  if (!template) throw new Error("Missing coast project fixture");
  // Deliberately leave cached aggregate counters unchanged: actual children,
  // not observation totals or a stale `projects` summary, are the measure.
  for (let i = 0; i < 12; i++) family.children.push({
    ...template, id: `buoy-${String(i)}`, parent: family, children: [], observations: 0,
  });
  const larger = createWorld(root);
  expect.soft(find(larger, "eaux").skyRadius, "physical disk grows with actual projects")
    .toBeGreaterThan(find(baseline, "eaux").skyRadius);
  for (const id of ["eaux", "terre"]) {
    const before = find(baseline, id), after = find(larger, id);
    expect(address(after), `${id}: population must not move its address`).toEqual(address(before));
    expect.soft(elevation(larger, ...before.land), `${id}: uncapped rock rises at the same xz`)
      .toBeGreaterThan(elevation(baseline, ...before.land));
  }
});

function peakContribution(world: World, site: Site) {
  const peaks: number[] = [];
  // Public CPU/GPU relief samples are x,z,inverse footprint,peak. Locate by
  // physical address, never by traversal order or a copied sizing formula.
  for (let i = 0; i < world.relief.length; i += 4) {
    const x = world.relief[i], z = world.relief[i + 1], height = world.relief[i + 3];
    if (x !== undefined && z !== undefined && height !== undefined
      && Math.abs(x - site.land[0]) < 1e-6 && Math.abs(z - site.land[1]) < 1e-6) peaks.push(height);
  }
  expect(peaks, `${site.node.id}: one terrain contribution at its address`).toHaveLength(1);
  const peak = peaks[0];
  if (peak === undefined) throw new Error(`Missing summit for ${site.node.id}`);
  return peak;
}

test("equal actual family populations have equal physical radius and peak contribution regardless of seed", () => {
  const world = createWorld(atlas), soil = find(world, "sols"), scores = find(world, "partitions");
  expect(soil.node.children).toHaveLength(2);
  expect(scores.node.children).toHaveLength(2);
  expect(soil.diskPhase).not.toBe(scores.diskPhase);
  expect(soil.land).not.toEqual(scores.land);
  expect(soil.skyRadius).toBe(scores.skyRadius);
  expect(peakContribution(world, soil)).toBeCloseTo(peakContribution(world, scores), 7);
  // Compare the actual uncut surface at every marked subject, not just the
  // coefficient texture: folds and neighbouring hills must not change rank.
  const subjects = world.sites.filter(s => s.node.kind === "study" || s.node.kind === "domain");
  for (const a of subjects) for (const b of subjects) {
    const h = elevation(world, ...a.land), k = elevation(world, ...b.land);
    if (a.node.projects > b.node.projects) expect(h).toBeGreaterThan(k);
    if (a.node.projects === b.node.projects) expect(h).toBeCloseTo(k, 6);
  }
});

test("the moving sampling grid has one footprint, no reversed cells and a shared tangent at its focus", () => {
  for (const focus of [-.90, -.37, 0, .227, .91]) for (const span of [.003, .023, .11, .38, 1.1]) {
    expect(sampleAxis(-1, focus, span)).toBeCloseTo(-1, 13);
    expect(sampleAxis(1, focus, span)).toBeCloseTo(1, 13);
    expect(sampleAxis(0, focus, span)).toBe(focus);
    let prior = -1;
    for (let i = 1; i <= 192; i++) {
      const sample = sampleAxis(-1 + 2 * i / 192, focus, span);
      expect(sample).toBeGreaterThan(prior); prior = sample;
    }
    const left = (focus - sampleAxis(-.0001, focus, span)) / .0001;
    const right = (sampleAxis(.0001, focus, span) - focus) / .0001;
    expect(Math.abs(left - right)).toBeLessThan(3e-8);
  }
  for (const u of [-.78, -.21, 0, .65]) for (const v of [-.8, .03, .7]) {
    const [x, z] = chartAt(...outline(u, v)); expect(x).toBeCloseTo(u, 5); expect(z).toBeCloseTo(v, 5);
  }
});

test("free zoom is reversible between semantic addresses; a cross-domain flight does not create an object", () => {
  const world = createWorld(atlas);
  for (const plate of ["sillage", "strates"] as const) {
    const from = frameSite(world, find(world, "delta"), plate, .37), to = frameSite(world, find(world, "marees"), plate, .37);
    const middle = interpolatePose(from, to, .49);
    expect(middle.target).not.toEqual(to.target);
    expect(interpolatePose(from, to, 0).target).toEqual(from.target);
    const address = from.target;
    let view = from;
    for (const amount of [-31, -42, -97, 97, 42, 31]) {
      view = zoomPose(view, amount, address, plate);
      const pin = screenPoint(address, worldCamera(view, 1.6, plate), 960, 600);
      expect(pin.x).toBeCloseTo(480, 7); expect(pin.y).toBeCloseTo(300, 7);
    }
    expect(view.distance).toBeCloseTo(from.distance, 13);
    expect(view.target).toEqual(from.target);
  }
});
