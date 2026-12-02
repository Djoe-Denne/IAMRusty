import { useEffect, useRef, useState } from "react";
import { atlas, catalogue, lineage, type Place } from "./catalogue";
import { isPlate, type Plate } from "./instruments";

export interface Route { plate: Plate; steps: Place[] }
export function parseRoute(fragment: string): Route {
  const [name, ...ids] = fragment.replace(/^#/, "").split("/", 5);
  const steps = [atlas];
  let node = atlas;
  for (const id of ids) {
    const child = catalogue.get(id);
    if (!child || child.parent !== node) break;
    steps.push(child);
    node = child;
  }
  return { plate: isPlate(name) ? name : "sillage", steps };
}
export function fragmentFor(route: Route) {
  return `#${[route.plate, ...route.steps.slice(1).map(node => node.id)].join("/")}`;
}

// The URL always names a place. A separate visit history remembers how the traveller
// reached it, including crossings to a different domain. No storage or API is used.
export function useJourney() {
  const [route, setRoute] = useState(() => parseRoute(location.hash));
  const visits = useRef<Route[]>([route]), cursor = useRef(0);
  const initialVisit = useRef({}), visitKeys = useRef<object[]>([initialVisit.current]);
  const outward = useRef(false), keepPlate = useRef<Plate | null>(null);
  useEffect(() => {
    function restore() {
      const current = parseRoute(location.hash);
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
      if (keepPlate.current) current.plate = keepPlate.current;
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

  function write(next: Route, push: boolean) {
    keepPlate.current = null;
    if (push) {
      visits.current.splice(cursor.current + 1);
      visitKeys.current.splice(cursor.current + 1, Infinity, {});
      cursor.current++;
      history.pushState({ atlasVisit: cursor.current }, "", fragmentFor(next));
    } else {
      if (visits.current[cursor.current]?.steps.at(-1) !== next.steps.at(-1)) visitKeys.current[cursor.current] = {};
      history.replaceState({ atlasVisit: cursor.current }, "", fragmentFor(next));
    }
    visits.current[cursor.current] = next;
    setRoute(next);
  }
  function go(node: Place) {
    outward.current = false;
    write({ plate: route.plate, steps: lineage(node) }, true);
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
    write({ ...route, plate }, false);
  }
  return { route, visit: visitKeys.current[cursor.current] ?? initialVisit.current, outward, go, back, compare };
}
