export type Kind = "atlas" | "domain" | "cluster" | "study" | "project";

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
  // Fictional project addition, or the latest known descendant addition (UTC date).
  lastAddedOn?: string;
}

const authoredAdditions: Readonly<Record<string, string>> = {
  delta: "2025-03-12", varech: "2025-03-18", limon: "2025-03-04",
  pore: "2023-06-10", lichen: "2023-06-20", "sous-bois": "2024-10-11",
  veille: "2021-04-15", chambre: "2021-04-03", prisme: "2021-04-19",
  silex: "2024-04-06", "delta-codec": "2024-04-25",
  marees: "2024-07-14", pli: "2024-07-09", grain: "2025-01-02", seuil: "2025-01-16",
  lisiere: "2024-05-22", soufflet: "2024-05-08", engobe: "2025-02-17", alveole: "2025-02-07",
};

export function validAddition(value: string | undefined): value is string {
  if (!value || !/^\d{4}-\d{2}-\d{2}$/.test(value)) return false;
  const time = Date.parse(`${value}T00:00:00Z`);
  return Number.isFinite(time) && new Date(time).toISOString().slice(0, 10) === value;
}

export function refreshAdditionDates(node: Place): string | undefined {
  const validity = new Map<string, boolean>();
  function visit(entry: Place): string | undefined {
    if (entry.kind === "project") {
      const date = entry.lastAddedOn;
      if (!date) return undefined;
      let valid = validity.get(date);
      if (valid === undefined) { valid = validAddition(date); validity.set(date, valid); }
      return valid ? date : undefined;
    }
    let latest: string | undefined;
    for (const child of entry.children) {
      const date = visit(child);
      if (date && (!latest || latest < date)) latest = date;
    }
    if (latest) entry.lastAddedOn = latest;
    else delete entry.lastAddedOn;
    return latest;
  }
  return visit(node);
}

export function place(id: string, name: string, kind: Kind, note: string, parent: Place | null): Place {
  const entry: Place = { id, name, kind, note, parent, children: [], methods: new Set(), projects: 0, observations: 0 };
  if (parent) { entry.slot = parent.children.length; parent.children.push(entry); }
  return entry;
}

// Each count is a fictional number of published observations in the same 30-day window.
export function project(parent: Place, id: string, name: string, note: string, observations: number, ...methods: string[]) {
  const sample = place(id, name, "project", note, parent);
  const date = authoredAdditions[id];
  if (date) sample.lastAddedOn = date;
  for (let ancestor: Place | null = sample; ancestor; ancestor = ancestor.parent) {
    ancestor.projects++;
    ancestor.observations += observations;
    for (const method of methods) ancestor.methods.add(method);
    if (date && (!ancestor.lastAddedOn || ancestor.lastAddedOn < date)) ancestor.lastAddedOn = date;
  }
  return sample;
}
