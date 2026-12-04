import { catalogue, frenchDay, regionDepthValue, type Community, type Project } from "./catalogue";
import { depthOptions, type DepthMetric, type GalaxyLight } from "./depth";
import type { Passage } from "./discovery-data";
import { fragment } from "./journey";
import { categoryColors } from "./scene";
import { fineMesh } from "./territory-mesh";

type Open = (id: string) => void;
const decimal = new Intl.NumberFormat("fr-FR", { maximumFractionDigits: 1 });

function projectGroups(projects: readonly Project[]) {
  const families = new Map<string, Project[]>();
  for (const project of projects) {
    const members = families.get(project.family);
    if (members) members.push(project);
    else families.set(project.family, [project]);
  }
  return [...families].sort(([a], [b]) => a.localeCompare(b, "fr"));
}

export function ObservatoryDepth({ metric, light, onMetric, onLight }: {
  metric: DepthMetric;
  light: GalaxyLight;
  onMetric: (metric: DepthMetric) => void;
  onLight: (light: GalaxyLight) => void;
}) {
  const active = depthOptions.find(option => option.id === metric);
  return <section className="observatory-depth" aria-label="Lecture du relief">
    <label>Profondeur<select value={metric} onChange={event => {
      const option = depthOptions.find(choice => choice.id === event.target.value);
      if (option) onMetric(option.id);
    }}>{depthOptions.map(option => <option key={option.id} value={option.id}>{option.label}</option>)}</select></label>
    <p>{active?.near} au premier plan dans le cadrage de référence. {metric === "participants"
      ? "La région utilise la moyenne par projet." : "La région utilise une date médiane."}</p>
    <label>Éclat des galaxies<select value={light} onChange={event => {
      onLight(event.target.value === "etoiles" ? "etoiles" : "population");
    }}>
      <option value="population">Nombre de projets</option>
      <option value="etoiles">Étoiles reçues par les projets</option>
    </select></label>
  </section>;
}

export function ObservatoryDestinations({ here, open, metric }: { here: Community | undefined; open: Open; metric: DepthMetric }) {
  if (here?.kind === "galaxy") {
    return <section aria-label="Projets dans cette galaxie" className="observatory-destinations">
      <h2>Projets dans cette galaxie</h2>
      {projectGroups(here.members).map(([family, members]) => <details key={family} className="observatory-family">
        <summary>
          <span className="observatory-category" style={{ background: categoryColors[members[0]?.category ?? 0] }} />
          <span>{family}</span><small>{members.length}</small>
        </summary>
        <ul>{members.map(project => <li key={project.id}>
          <button onClick={() => { open(project.id); }}>{project.name}</button>
        </li>)}</ul>
      </details>)}
    </section>;
  }
  const regions = here ? here.children : catalogue.groups;
  const choices = (fineMesh && here?.kind === "group" ? regions.flatMap(region =>
    region.children.length === 1 ? region.children : [region]) : [...regions])
    .sort((a, b) => regionDepthValue(b, metric) - regionDepthValue(a, metric));
  return <section className="observatory-destinations" aria-label="Régions à explorer">
    <h2>{here?.kind === "group" ? fineMesh ? "Amas et galaxies" : "Amas dans ce groupement" :
      here ? "Galaxies dans cet amas" : "Régions à explorer"}</h2>
    <ul className="observatory-regions">{choices.map(region => <li key={region.id}>
      <button onClick={() => { open(region.id); }}>
        <span>{region.name}</span><small>{region.count} projets · {metric === "participants"
          ? `${decimal.format(regionDepthValue(region, metric))} actifs par projet`
          : frenchDay(regionDepthValue(region, metric))}</small><span aria-hidden="true">↗</span>
      </button>
    </li>)}</ul>
  </section>;
}

function ProjectLink({ project, open }: { project: Project; open: Open }) {
  return <a href={fragment(project.id)} onClick={event => {
    if (event.metaKey || event.ctrlKey || event.shiftKey || event.altKey) return;
    event.preventDefault();
    open(project.id);
  }}>{project.name}</a>;
}

export function ObservatoryPassages({ entries, here, active, onActive, open }: {
  entries: readonly Passage[];
  here?: string | undefined;
  active: string | null;
  onActive: (id: string | null) => void;
  open: Open;
}) {
  return <section className="observatory-destinations" aria-label="Passages entre régions">
    <h2>Passages entre régions</h2>
    {!entries.length && <p>Aucun passage documenté à cette échelle.</p>}
    <ul className="observatory-regions">{entries.map(passage => {
      const selected = passage.id === active;
      const other = here === passage.left.id ? passage.right : here === passage.right.id ? passage.left : undefined;
      return <li key={passage.id}>
        <button aria-expanded={selected} onClick={() => { onActive(selected ? null : passage.id); }}>
          <span>{other?.name ?? `${passage.left.name} ↔ ${passage.right.name}`}</span>
          <small>{passage.links.length} rapprochements</small><span aria-hidden="true">{selected ? "−" : "+"}</span>
        </button>
        {selected && <div className="observatory-evidence">
          {other && <button className="observatory-jump" onClick={() => { open(other.id); }}>Explorer cette région ↗</button>}
          <h3>Projets rapprochés</h3>
          <ul>{passage.links.slice(0, 3).map(link => <li key={`${link.left.id}/${link.right.id}`}>
            <ProjectLink project={link.left} open={open} /> <span aria-hidden="true">↔</span> <ProjectLink project={link.right} open={open} />
          </li>)}</ul>
          {passage.links.length > 3 && <details>
            <summary>Voir les autres rapprochements</summary>
            <ul>{passage.links.slice(3).map(link => <li key={`${link.left.id}/${link.right.id}`}>
              <ProjectLink project={link.left} open={open} /> <span aria-hidden="true">↔</span> <ProjectLink project={link.right} open={open} />
            </li>)}</ul>
          </details>}
        </div>}
      </li>;
    })}</ul>
  </section>;
}
