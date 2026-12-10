export const plates = {
  sillage: {
    number: "I", title: "Sillage", medium: "Cartographie de densité",
    sentence: "Dérivez entre les amas. Un fil lumineux relie deux structures qui partagent une méthode.",
    gesture: "Glisser pour orbiter", enter: "Plonger", rubric: "Champ profond",
    legend: "Étendue : nombre de projets. Vitesse orbitale : observations par projet. Filaments : méthodes communes.",
  },
  strates: {
    number: "II", title: "Strates", medium: "Lithographie de terrain",
    sentence: "Abaissez le plan de coupe. Sous les sommets, la matière livre une autre lecture du terrain.",
    gesture: "Glisser verticalement pour couper", enter: "Sonder", rubric: "Coupe géologique",
    legend: "Le nombre de projets élargit chaque sommet. Les courbes relient les points de même hauteur. Coupez un sommet sélectionné pour prélever une entrée : la profondeur parcourt ses enfants, dans l’ordre du catalogue.",
  },
  contrepoint: {
    number: "III", title: "Contrepoint", medium: "Métier de résonance",
    sentence: "Balayez la portée. Une voix se détache du tissu et conduit à la discipline qui la fait vibrer.",
    gesture: "Glisser verticalement pour accorder", enter: "Isoler la voix", rubric: "Portée tissée",
    legend: "Chaque voix aboutit à un repère. Plus elle réunit de projets, plus elle porte de fils. Un liseré vert suit la voix choisie à travers les croisements. Sa pulsation suit les observations par projet.",
  },
} as const;
export type Plate = keyof typeof plates;
export const plateIds: readonly Plate[] = ["sillage", "strates", "contrepoint"];
export function isPlate(value: string | undefined): value is Plate {
  return value === "sillage" || value === "strates" || value === "contrepoint";
}
