import { atlas, catalogue, destinations, type Place } from "./catalogue";
import { isPlate, type Plate } from "./instruments";

export interface Route { plate: Plate; steps: Place[] }
export function parseRoute(fragment: string): Route {
  const [name, ...ids] = fragment.replace(/^#/, "").split("/", 50);
  const steps = [atlas];
  let node = atlas;
  for (const id of ids) {
    const child = catalogue.get(id);
    if (!child || !destinations(node).includes(child)) break;
    steps.push(child);
    node = child;
  }
  return { plate: isPlate(name) ? name : "sillage", steps };
}
export function fragmentFor(route: Route) {
  return `#${[route.plate, ...route.steps.slice(1).map(node => node.id)].join("/")}`;
}
