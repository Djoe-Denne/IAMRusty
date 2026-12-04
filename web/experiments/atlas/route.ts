import { useEffect, useRef, useState } from "react";
import { atlas, atlasGroups, largeEdition, lineage, type Place } from "./catalogue";
import { skyLineage } from "./continuous/sky-hierarchy";
import { isPlate, type Plate } from "./instruments";

export interface Route { plate: Plate; steps: Place[] }
function routeTo(plate: Plate, node: Place): Route {
  if (plate === "sillage" && largeEdition) return { plate, steps: skyLineage(node, atlasGroups()) };
  return { plate, steps: lineage(node.kind === "cluster" ? node.parent ?? atlas : node) };
}
export function parseRoute(fragment: string): Route {
  const [name, ...ids] = fragment.replace(/^#/, "").split("/", 5);
  const plate = isPlate(name) ? name : "sillage";
  let node = atlas;
  for (const id of ids) {
    const child = node.children.find(candidate => candidate.id === id)
      ?? (plate === "sillage" && largeEdition ? atlasGroups().byDomain.get(node)?.find(group => group.id === id) : undefined);
    if (!child) break;
    node = child;
  }
  return routeTo(plate, node);
}
export function fragmentFor(route: Route) {
  // The new cluster has its own address. Existing links to a family or
  // project keep their form; parsing reconstructs the full visible path.
  const last = route.steps.at(-1);
  const ids = route.steps.slice(1).filter(node => node.kind !== "cluster" || node === last).map(node => node.id);
  return `#${[route.plate, ...ids].join("/")}`;
}

// Other instruments have no sky-cluster stop. Show its domain there, and
// recover that particular cluster when switching back in the same visit.
function forInstrument(current: Route, plate: Plate, key: object, remembered: WeakMap<object, Place>) {
  const here = current.steps.at(-1) ?? atlas;
  if (here.kind === "cluster") remembered.set(key, here);
  const cluster = remembered.get(key);
  return routeTo(plate, plate === "sillage" && cluster?.parent === here ? cluster : here);
}

// The URL always names a place. A separate visit history remembers how the traveller
// reached it, including crossings to a different domain. No storage or API is used.
export function useJourney() {
  const [route, setRoute] = useState(() => parseRoute(location.hash));
  const visits = useRef<Route[]>([route]), cursor = useRef(0);
  const initialVisit = useRef({}), visitKeys = useRef<object[]>([initialVisit.current]);
  const clusterStops = useRef(new WeakMap<object, Place>());
  const outward = useRef(false), keepPlate = useRef<Plate | null>(null);
  useEffect(() => {
    function restore() {
      let current = parseRoute(location.hash);
      const state: unknown = history.state;
      const slot = typeof state === "object" && state !== null && "atlasVisit" in state
        && typeof state.atlasVisit === "number" && Number.isInteger(state.atlasVisit) ? state.atlasVisit : -1;
      const known = visits.current[slot];
      if (known && known.steps.at(-1) === current.steps.at(-1)) {
        outward.current = slot < cursor.current;
        cursor.current = slot;
      } else {
        outward.current = false;
        visits.current = [current]; visitKeys.current = [{}]; cursor.current = 0;
      }
      if (keepPlate.current) {
        const key = visitKeys.current[cursor.current] ?? initialVisit.current;
        current = forInstrument(current, keepPlate.current, key, clusterStops.current);
      }
      keepPlate.current = null;
      visits.current[cursor.current] = current;
      history.replaceState({ atlasVisit: cursor.current }, "", fragmentFor(current));
      setRoute(current);
    }
    history.replaceState({ atlasVisit: 0 }, "", fragmentFor(visits.current[0] ?? { plate: "sillage", steps: [atlas] }));
    // Hash-only navigations (including manually edited fragments) fire popstate in Chromium.
    // Hashchange also covers agents embedding this page with a fragment-only navigator.
    function fragmentChanged() {
      if (fragmentFor(visits.current[cursor.current] ?? { plate: "sillage", steps: [atlas] }) !== location.hash) restore();
    }
    window.addEventListener("popstate", restore);
    window.addEventListener("hashchange", fragmentChanged);
    return () => { window.removeEventListener("popstate", restore); window.removeEventListener("hashchange", fragmentChanged); };
  }, []);

  function write(next: Route, push: boolean, sameVisit = false) {
    keepPlate.current = null;
    if (push) {
      visits.current.splice(cursor.current + 1);
      visitKeys.current.splice(cursor.current + 1, Infinity, {});
      cursor.current++;
      history.pushState({ atlasVisit: cursor.current }, "", fragmentFor(next));
    } else {
      if (!sameVisit && visits.current[cursor.current]?.steps.at(-1) !== next.steps.at(-1)) visitKeys.current[cursor.current] = {};
      history.replaceState({ atlasVisit: cursor.current }, "", fragmentFor(next));
    }
    visits.current[cursor.current] = next;
    setRoute(next);
  }
  function go(node: Place) {
    outward.current = false;
    write(routeTo(route.plate, node), true);
  }
  function back() {
    if (cursor.current > 0) {
      if (keepPlate.current) return;
      keepPlate.current = route.plate; history.back();
    } else if (route.steps.length > 1) {
      outward.current = true;
      write({ ...route, steps: route.steps.slice(0, -1) }, false);
    }
  }
  function compare(plate: Plate) {
    if (plate === route.plate) return;
    outward.current = false;
    const key = visitKeys.current[cursor.current] ?? initialVisit.current;
    write(forInstrument(route, plate, key, clusterStops.current), false, true);
  }
  return { route, visit: visitKeys.current[cursor.current] ?? initialVisit.current, outward, go, back, compare };
}
