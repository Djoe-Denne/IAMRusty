export type Kind = "atlas" | "domain" | "study" | "project";

export interface Place {
  id: string;
  name: string;
  kind: Kind;
  note: string;
  parent: Place | null;
  children: Place[];
  methods: Set<string>;
  projects: number;
  observations: number;
  large?: true;
  // An edition assigns the seat once; reordering the index cannot move it.
  slot?: number;
}

export function place(id: string, name: string, kind: Kind, note: string, parent: Place | null): Place {
  const entry: Place = { id, name, kind, note, parent, children: [], methods: new Set(), projects: 0, observations: 0 };
  if (parent) { entry.slot = parent.children.length; parent.children.push(entry); }
  return entry;
}

// Each count is a fictional number of published observations in the same 30-day window.
export function project(parent: Place, id: string, name: string, note: string, observations: number, ...methods: string[]) {
  const sample = place(id, name, "project", note, parent);
  for (let ancestor: Place | null = sample; ancestor; ancestor = ancestor.parent) {
    ancestor.projects++;
    ancestor.observations += observations;
    for (const method of methods) ancestor.methods.add(method);
  }
  return sample;
}
