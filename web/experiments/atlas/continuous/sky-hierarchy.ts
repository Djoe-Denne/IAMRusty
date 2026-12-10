import { lineage, type Place } from "../catalogue";
import type { SkyGroups } from "./sky-semantics";

// An amas is a visit in Sillage. Its galaxies keep their catalogue parent,
// so the other instruments and published family addresses still refer to them.
export function skyChildren(node: Place, groups: SkyGroups): readonly Place[] {
  return groups.byDomain.get(node) ?? node.children;
}

export function skyLineage(node: Place, groups: SkyGroups): Place[] {
  return lineage(node).flatMap(place => {
    const cluster = groups.ofFamily.get(place);
    return cluster ? [cluster, place] : [place];
  });
}
