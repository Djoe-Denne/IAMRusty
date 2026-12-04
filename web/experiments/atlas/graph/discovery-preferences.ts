import { useState } from "react";
import { catalogue } from "./catalogue";
import { interests, recommendations } from "./discovery-data";

export type Profile = "commun" | "mobilites" | "cartographie" | "personnel";
type PersonalProfile = Exclude<Profile, "commun">;
type Preferences = { themes: string[]; saved: string[]; home: string | null };
type PersonalViews = Record<PersonalProfile, Preferences>;
const storage = "sillage.discovery.v1";
const knownThemes = new Set(interests.map(theme => theme.id));

export const profiles: readonly { id: Profile; name: string }[] = [
  { id: "commun", name: "Vue commune" },
  { id: "mobilites", name: "Je suis les mobilités" },
  { id: "cartographie", name: "Je cherche des méthodes de cartographie" },
  { id: "personnel", name: "Mes thèmes" },
];

function defaults(): PersonalViews {
  return {
    mobilites: { themes: ["mobilites"], saved: [], home: null },
    cartographie: { themes: ["cartographie"], saved: [], home: null },
    personnel: { themes: [], saved: [], home: null },
  };
}

function record(value: unknown): Record<string, unknown> {
  return typeof value === "object" && value !== null ? Object.fromEntries(Object.entries(value)) : {};
}

function ids(value: unknown, valid: (id: string) => boolean): string[] {
  if (!Array.isArray(value)) return [];
  return [...new Set(value.filter((id): id is string => typeof id === "string" && valid(id)))];
}

function initialProfile(): Profile {
  const requested = new URLSearchParams(location.search).get("univers");
  if (requested === "commun" || requested === "mobilites" || requested === "cartographie" || requested === "personnel")
    return requested;
  return "commun";
}

function loadViews(): PersonalViews {
  const views = defaults();
  try {
    const stored = localStorage.getItem(storage);
    if (!stored) return views;
    const raw = record(JSON.parse(stored));
    for (const id of ["mobilites", "cartographie", "personnel"] as const) {
      if (!raw[id]) continue;
      const { home, themes, saved } = record(raw[id]);
      const region = typeof home === "string" ? catalogue.byId.get(home) : undefined;
      views[id] = {
        themes: ids(themes, theme => knownThemes.has(theme)),
        saved: ids(saved, project => catalogue.byId.get(project)?.kind === "project"),
        home: region && region.kind !== "project" ? region.id : null,
      };
    }
  } catch { /* Local preferences are optional, including when storage is disabled. */ }
  return views;
}

export function useDiscoveryPreferences(enabled: boolean) {
  const [profile, setProfile] = useState<Profile>(() => enabled ? initialProfile() : "commun");
  const [views, setViews] = useState(() => enabled ? loadViews() : defaults());
  function update(change: (current: Preferences) => Preferences) {
    if (profile === "commun") return;
    const next = { ...views, [profile]: change(views[profile]) };
    setViews(next);
    try { localStorage.setItem(storage, JSON.stringify(next)); }
    catch { /* This session still works without browser storage. */ }
  }
  return { profile, setProfile, current: profile === "commun" ? null : views[profile], update };
}

export function personalDeparture(current: Preferences | null): string | null {
  if (!current) return null;
  return current.home ?? recommendations(undefined, current.themes)[0]?.project.community ?? null;
}
