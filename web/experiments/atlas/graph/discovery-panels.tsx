import { useId, useMemo, type RefObject } from "react";
import { catalogue, type Community, type Project } from "./catalogue";
import { composition, interests, recommendations, relatedExamples, type Passage, type PassageRank } from "./discovery-data";
import { personalDeparture, profiles, type Profile, type useDiscoveryPreferences } from "./discovery-preferences";
import type { WebVariant } from "./discovery-web";
import { fragment } from "./journey";
import { categoryColors } from "./scene";

type Open = (id: string) => void;
type PersonalView = ReturnType<typeof useDiscoveryPreferences>;
const decimal = new Intl.NumberFormat("fr-FR", { maximumFractionDigits: 3 });
const ranking = [
  { id: "coverage", label: "Poids / taille des régions" },
  { id: "count", label: "Nombre de liens" },
  { id: "weight", label: "Poids cumulé" },
  { id: "projects", label: "Nombre de projets distincts" },
] as const satisfies readonly { id: PassageRank; label: string }[];

function ProjectLink({ project, open }: { project: Project; open: Open }) {
  return <a href={fragment(project.id)} onClick={event => {
    if (event.metaKey || event.ctrlKey || event.shiftKey || event.altKey) return;
    event.preventDefault();
    open(project.id);
  }}>{project.name}</a>;
}

export function DiscoveryControls({ guided, web, seed, profile, readByCategory, onGuided, onWeb, onSeed, onProfile, onReading }: {
  guided: boolean;
  web: WebVariant;
  seed: number;
  profile: Profile;
  readByCategory: boolean;
  onGuided: (guided: boolean) => void;
  onWeb: (variant: WebVariant) => void;
  onSeed: (seed: number) => void;
  onProfile: (profile: Profile) => void;
  onReading: (category: boolean) => void;
}) {
  return <section className="discovery-controls" aria-label="Comparer les parcours et les toiles">
    <label>Navigation<select value={guided ? "guidee" : "combinee"}
      onChange={event => { onGuided(event.target.value === "guidee"); }}>
      <option value="combinee">Combinée</option><option value="guidee">Guidée</option>
    </select></label>
    <label>Toile<select value={web} onChange={event => {
      const variant = event.target.value;
      if (variant === "a" || variant === "b" || variant === "c") onWeb(variant);
    }}>
      <option value="a">A · Toile rose</option><option value="b">B · Densité</option><option value="c">C · Densité et passages</option>
    </select></label>
    <label>Mon univers<select value={profile} onChange={event => {
      const next = profiles.find(option => option.id === event.target.value);
      if (next) onProfile(next.id);
    }}>{profiles.map(option => <option key={option.id} value={option.id}>{option.name}</option>)}</select></label>
    <label>Lecture de l’Index<select value={readByCategory ? "categories" : "proximites"}
      onChange={event => { onReading(event.target.value === "categories"); }}>
      <option value="proximites">Par proximités</option><option value="categories">Par catégories</option>
    </select></label>
    {web !== "a" && <button onClick={() => { onSeed((seed + 1) % 8); }}>Varier le grain ({seed})</button>}
  </section>;
}

export function PersonalPanel({ personal, here, open }: { personal: PersonalView; here: Project | Community | undefined; open: Open }) {
  const { current, profile, update } = personal;
  const project = here?.kind === "project" ? here : undefined;
  const candidates = useMemo(() => recommendations(project, current?.themes ?? []), [project, current]);
  if (!current) return null;
  const departure = personalDeparture(current);
  const home = departure ? catalogue.byId.get(departure) : undefined;
  const saved = current.saved.flatMap(id => {
    const stored = catalogue.byId.get(id);
    return stored?.kind === "project" ? [stored] : [];
  });
  const region = project ? catalogue.byId.get(project.community) : here;

  return <section className="discovery-panel" aria-label="Préférences de Mon univers">
    <h2>{profiles.find(option => option.id === profile)?.name}</h2>
    <fieldset><legend>Thèmes suivis</legend>
      {interests.map(interest => <label key={interest.id}><input type="checkbox" checked={current.themes.includes(interest.id)}
        onChange={event => {
          const checked = event.target.checked;
          update(state => ({ ...state, themes: checked ? [...state.themes, interest.id] : state.themes.filter(id => id !== interest.id) }));
        }} /> {interest.label}</label>)}
    </fieldset>
    <div className="discovery-actions">
      {project && <button aria-pressed={current.saved.includes(project.id)} onClick={() => {
        update(state => ({ ...state, saved: state.saved.includes(project.id)
          ? state.saved.filter(id => id !== project.id) : [...state.saved, project.id] }));
      }}>{current.saved.includes(project.id) ? "Retirer des projets enregistrés" : "Enregistrer ce projet"}</button>}
      {region && <button aria-pressed={current.home === region.id}
        onClick={() => { update(state => ({ ...state, home: region.id })); }}>Prendre cette région comme départ</button>}
      {home && <button onClick={() => { open(home.id); }}>Revenir à ma région : {home.name}</button>}
      <button onClick={() => { personal.setProfile("commun"); }}>Revenir à la vue commune</button>
    </div>
    {home && !current.home && <p>Région proposée à partir du premier projet recommandé.</p>}
    <h3>Projets proposés</h3>
    {candidates.length ? <ul className="graph-list">{candidates.map(({ project: candidate, reasons }) => <li key={candidate.id}>
      <ProjectLink project={candidate} open={open} /><small>{reasons.join(" · ")}</small></li>)}</ul> :
      <p>Suivez un thème pour obtenir des propositions. L’Index cherche toujours dans les 500 projets.</p>}
    <details><summary>Projets enregistrés ({saved.length})</summary>
      {saved.length ? <ul className="graph-list">{saved.map(p => <li key={p.id}><ProjectLink project={p} open={open} /></li>)}</ul> :
        <p>Les projets que vous enregistrez seront disponibles ici.</p>}
    </details>
  </section>;
}

export function RegionComposition({ region }: { region: Community }) {
  return <section className="discovery-panel" aria-label="Composition de la région">
    <h2>Composition de la région</h2>
    <ul className="discovery-composition">
      {composition(region.members).map(({ category, count }) => <li key={category}>
        <span aria-hidden="true" style={{ color: categoryColors[category] }}>●</span>
        {" "}{catalogue.categories[category]?.label} · {count} {count === 1 ? "projet" : "projets"}</li>)}
    </ul>
  </section>;
}

export function DiscoveryExamples({ project, open }: { project: Project; open: Open }) {
  const examples = relatedExamples(project);
  if (!examples.length) return null;
  return <section className="discovery-panel" aria-label="Pistes à examiner">
    <h2>Pistes à examiner</h2><ul className="graph-list">{examples.map(({ project: candidate, reason }) =>
      <li key={candidate.id}><ProjectLink project={candidate} open={open} /><small>{reason}</small></li>)}</ul>
  </section>;
}

export function PassageList({ entries, rank, active, onRank, onActive, navigate, legend, detail }: {
  entries: readonly Passage[];
  rank: PassageRank;
  active: string | null;
  onRank: (rank: PassageRank) => void;
  onActive: (id: string | null) => void;
  navigate: Open;
  legend: string;
  detail: RefObject<HTMLHeadingElement | null>;
}) {
  const heading = useId();
  const chosen = entries.find(entry => entry.id === active);
  return <section className="discovery-panel" aria-label="Passages documentés">
    <h2>Passages documentés</h2>
    <p>{legend} Seules les nappes numérotées renvoient à des liens documentés ; le reste représente une densité.</p>
    <label>Classer les passages<select value={rank} onChange={event => {
      const next = ranking.find(item => item.id === event.target.value);
      if (next) onRank(next.id);
    }}>{ranking.map(item => <option key={item.id} value={item.id}>{item.label}</option>)}</select></label>
    {!entries.length && <p>Aucun passage documenté à cette échelle.</p>}
    <ol className="discovery-passages">
      {entries.map((passage, index) => <li key={passage.id}><button aria-expanded={passage.id === active}
        onClick={() => { onActive(passage.id === active ? null : passage.id); }}>
        <b>{index + 1}. {passage.left.name} ↔ {passage.right.name}</b>
        <small>{passage.links.length} liens · Poids cumulé {decimal.format(passage.weight)} · {passage.projects} projets distincts ·
          {" "}Score normalisé {decimal.format(passage.coverage)}</small>
      </button></li>)}
    </ol>
    {chosen && <div className="discovery-passage-detail" aria-labelledby={heading} data-passage={chosen.id}>
      <h3 id={heading} ref={detail} tabIndex={-1}>Liens à l’appui : {chosen.left.name} ↔ {chosen.right.name}</h3>
      <ul>{chosen.links.map(link => <li key={`${link.left.id}/${link.right.id}`}>
        <ProjectLink project={link.left} open={navigate} /> ↔ <ProjectLink project={link.right} open={navigate} />
        {" · "}Poids {decimal.format(link.weight)}
      </li>)}</ul>
    </div>}
  </section>;
}
