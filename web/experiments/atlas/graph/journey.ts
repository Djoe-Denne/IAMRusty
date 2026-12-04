import { useCallback, useLayoutEffect, useRef, useState, type RefObject } from "react";
import { catalogue } from "./catalogue";
import type { GraphPose } from "./scene";
import type { GraphViewer } from "./viewer";

interface Visit {
  id: string | null;
  index: boolean;
  query: string;
  y: number;
  pose: GraphPose | null;
}
const fresh = (id: string | null, mode: "scene" | "index" = "scene"): Visit =>
  ({ id, index: mode === "index", query: "", y: 0, pose: null });
export const fragment = (id: string | null) => id ? `#sillage/${encodeURIComponent(id)}` : "#sillage";
function readPlace() {
  const raw = location.hash.split("/")[1];
  if (!raw) return null;
  try {
    const id = decodeURIComponent(raw);
    return catalogue.byId.has(id) ? id : null;
  } catch { return null; }
}

export function useGraphJourney(viewer: RefObject<GraphViewer | null>, search: RefObject<HTMLInputElement | null>) {
  const [visit, setVisit] = useState(() => fresh(readPlace()));
  const current = useRef(visit), visits = useRef([visit]), slot = useRef(0);
  const remember = useCallback(() => {
    const v = current.current;
    visits.current[slot.current] = { ...v, y: window.scrollY, query: search.current?.value ?? v.query,
      pose: v.index ? v.pose : viewer.current?.capture() ?? v.pose };
  }, [search, viewer]);
  const display = useCallback((next: Visit, index: number) => {
    visits.current[index] = next; current.current = next; slot.current = index; setVisit(next);
  }, []);

  useLayoutEffect(() => {
    const restoration = history.scrollRestoration;
    history.scrollRestoration = "manual";
    history.replaceState({ graphVisit: 0 }, "", fragment(current.current.id));
    function restore() {
      const state: unknown = history.state;
      const index = typeof state === "object" && state !== null && "graphVisit" in state
        && typeof state.graphVisit === "number" && Number.isInteger(state.graphVisit) ? state.graphVisit : -1;
      const id = readPlace(), saved = visits.current[index];
      if (index === slot.current && id === current.current.id && location.hash === fragment(id)) return;
      remember();
      if (saved && saved.id === id) display(saved, index);
      else {
        visits.current = [];
        history.replaceState({ graphVisit: 0 }, "", fragment(id)); display(fresh(id), 0);
      }
    }
    window.addEventListener("popstate", restore); window.addEventListener("hashchange", restore);
    return () => {
      window.removeEventListener("popstate", restore); window.removeEventListener("hashchange", restore);
      history.scrollRestoration = restoration;
    };
  }, [display, remember]);

  const open = useCallback((id: string | null, mode: "scene" | "index" = "scene") => {
    if (id !== null && !catalogue.byId.has(id)) return;
    remember();
    const next = fresh(id, mode);
    if (id === current.current.id) { display(next, slot.current); return; }
    const index = slot.current + 1;
    visits.current.length = index;
    history.pushState({ graphVisit: index }, "", fragment(id));
    display(next, index);
  }, [display, remember]);
  const back = useCallback(() => {
    if (slot.current > 0) { history.back(); return; }
    const id = current.current.id, here = id ? catalogue.byId.get(id) : undefined;
    if (!here) return;
    const parent = here.kind === "project" ? here.community : here.parent;
    history.replaceState({ graphVisit: 0 }, "", fragment(parent));
    display(fresh(parent, current.current.index ? "index" : "scene"), 0);
  }, [display]);
  function returnToGalaxy() {
    const here = current.current.id ? catalogue.byId.get(current.current.id) : undefined;
    if (here?.kind !== "project") return;
    let index = slot.current - 1;
    for (; index >= 0; index--) {
      const visit = visits.current[index];
      if (visit?.id === here.community && !visit.index) break;
    }
    if (index >= 0) history.go(index - slot.current);
    else if (slot.current === 0) back();
    else open(here.community);
  }
  function toggleIndex() {
    remember();
    const saved = visits.current[slot.current];
    if (saved) display({ ...saved, index: !saved.index, y: 0 }, slot.current);
  }
  return { visit, open, back, returnToGalaxy, toggleIndex };
}
