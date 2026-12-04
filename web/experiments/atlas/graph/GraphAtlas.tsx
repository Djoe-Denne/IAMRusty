import { useEffect, useLayoutEffect, useRef, useState, type RefObject } from "react";
import { catalogue, fold, frenchDay, metricNames, type Community, type Project } from "./catalogue";
import { fragment, useGraphJourney } from "./journey";
import { starCountPerProject, stellarPopulation } from "./population";
import { categoryColors, type GraphPose } from "./scene";
import { GraphViewer } from "./viewer";
import "./graph.css";
import "./marks.css";

const number = new Intl.NumberFormat("fr-FR");
const weight = new Intl.NumberFormat("fr-FR", { maximumFractionDigits: 3 });
type Open = (id: string | null, mode?: "scene" | "index") => void;
type Here = Project | Community | undefined;

function description(p: Project) {
  return `${catalogue.categories[p.category]?.label ?? ""} · ${p.family} · ${catalogue.classes[p.classification]?.label ?? ""}`;
}
const levels = { group: "Groupement d’amas", cluster: "Amas de galaxies", galaxy: "Galaxie", project: "Système stellaire" };
function contents(region: Community) {
  if (region.kind === "galaxy") return `${String(region.count)} projets`;
  const n = region.children.length;
  return `${String(n)} ${region.kind === "group" ? "amas" : n === 1 ? "galaxie" : "galaxies"}`;
}

function Address({ here, open, index }: { here: NonNullable<Here>; open: Open; index: boolean }) {
  const chain: NonNullable<Here>[] = [];
  for (let at: Here = here; at; ) {
    chain.unshift(at);
    const id: string | null = at.kind === "project" ? at.community : at.parent;
    at = id ? catalogue.byId.get(id) : undefined;
  }
  function link(id: string | null, text: string) {
    return <a href={fragment(id)} onClick={e => {
      if (e.metaKey || e.ctrlKey || e.shiftKey || e.altKey) return;
      e.preventDefault(); open(id, index ? "index" : "scene");
    }}>{text}</a>;
  }
  return <nav className="graph-address" aria-label="Adresse dans l’univers">
    {link(null, "Univers")}{chain.map(p => <span key={p.id}> › {p === here ?
      <span aria-current="page">{levels[p.kind]}</span> : link(p.id, `${levels[p.kind]} : ${p.name}`)}</span>)}</nav>;
}
const searchText = new Map(catalogue.projects.map(p => [p.id, fold(
  [p.name, description(p), p.record.studyArea, ...p.record.subjectTags, ...p.record.methodTags, ...p.record.focusTags].join(" "),
)]));

function Index({ here, open, search, initial, spatial }: {
  here: Here; open: Open; search: RefObject<HTMLInputElement | null>; initial: string; spatial: boolean;
}) {
  const [query, setQuery] = useState(initial);
  const words = fold(query).trim().split(/\s+/).filter(Boolean);
  const entries = words.length ? catalogue.projects.filter(p => words.every(w => searchText.get(p.id)?.includes(w)))
    : here && "members" in here ? here.kind === "galaxy" ? here.members : here.children : here ? [] : catalogue.groups;
  return <section className="graph-index" aria-label="Index du graphe">
    <label htmlFor="graph-search">Rechercher un projet</label>
    <input id="graph-search" type="search" ref={search} value={query} placeholder="Titre, famille, sujet, méthode…"
      onChange={event => { setQuery(event.target.value); }} />
    <p role="status">{words.length ? `${String(entries.length)} résultat${entries.length === 1 ? "" : "s"} dans tout le fonds`
      : here && "record" in here ? "La fiche et ses liens figurent ci-dessous." : here ? `${levels[here.kind]} · ${contents(here)}` : "Groupements d’amas à explorer"}</p>
    <ul className="graph-list">{entries.map(p => {
      if (!("members" in p)) return <li key={p.id}><button onClick={() => { open(p.id); }}>
        <span>{p.name}</span><small>{description(p)}</small></button></li>;
      const members = p.children.length !== 1 ? `Voir les ${contents(p)}` : p.kind === "group" ? "Voir l’amas" : "Voir la galaxie";
      return <li key={p.id} className="graph-community-row" data-region={p.id}>
        <button onClick={() => { open(p.id, spatial ? "scene" : "index"); }}>
          <span>{p.name}</span><small>{spatial ? "Situer sur la carte" : members}</small></button>
        {spatial && <button className="graph-members" aria-label={`${members} : ${p.name}`}
          onClick={() => { open(p.id, "index"); }}>{members}</button>}
      </li>;
    })}</ul>
  </section>;
}

function Legend() {
  return <details className="graph-legend"><summary>Lire la toile et les étoiles</summary>
    <p>Les intersections lumineuses de la toile situent les groupements d’amas. Un amas contient des galaxies.
      Les filaments sont de la matière diffuse. Dans une galaxie, chaque système cliquable correspond à un projet.</p>
    <p>Les bras comptent {number.format(starCountPerProject)} étoiles de lumière par projet, jusqu’à un million par galaxie.
      Plus une galaxie rassemble de projets, plus elle brille, même une fois ce plafond atteint.</p>
    <p>Dans une galaxie, la teinte du repère indique la catégorie du projet. Sa lumière tient compte des étoiles reçues,
      sur une échelle logarithmique plafonnée à 256. Le type de livrable se lit dans la fiche et dans l’Index.</p>
    <ul>{catalogue.categories.map((c, i) => <li key={c.id}><b style={{ color: categoryColors[i] }} aria-hidden>●</b> {c.label}</li>)}</ul>
    <p>Les galaxies rassemblent les projets proches par leurs sujets, méthodes et angles de travail. La distance sur le plan
      est une approximation de ces proximités. Les liens pondérés se retrouvent dans les fiches des projets.</p>
    <p>De face, on retrouve la carte des sujets. De profil, les groupements et leurs amas s’espacent selon leurs dates médianes.
      Chaque galaxie a sa propre inclinaison. Une fois la galaxie ouverte, la vue de profil suit sa tranche :
      les projets les plus récents sont à droite.</p>
    <p>Dans un système, l’étoile centrale représente le projet. Les trois orbites en dessinent le plan ;
      elles ne dénombrent ni observations ni projets reliés.</p>
  </details>;
}

function ProjectDetail({ project: p, open }: { project: Project; open: Open }) {
  const r = p.record;
  return <section className="graph-detail" aria-label="Fiche du projet">
    <dl className="graph-taxonomy"><div><dt>Catégorie</dt><dd>{catalogue.categories[p.category]?.label}</dd></div>
      <div><dt>Famille</dt><dd>{p.family}</dd></div><div><dt>Classification</dt><dd>{catalogue.classes[p.classification]?.label}</dd></div></dl>
    <p>{r.description}</p>
    <p>{r.studyArea} · Création : <time dateTime={r.createdOn}>{frenchDay(r.createdOn)}</time>
      {" · "}Dernière activité : <time dateTime={r.lastActivityOn}>{frenchDay(r.lastActivityOn)}</time></p>
    <p className="methods">{[...r.subjectTags, ...r.methodTags, ...r.focusTags].join(" · ")}</p>
    <details><summary>Activité du projet</summary><dl className="graph-metrics">{metricNames.map(([id, label]) =>
      <div key={id}><dt>{label}</dt><dd>{number.format(r.metrics[id])}</dd></div>)}</dl></details>
    <h2>Projets reliés</h2>
    <ul className="graph-list">{catalogue.neighbours.get(p.id)?.map(({ project, weight: w }) =>
      <li key={project.id}><a href={fragment(project.id)} onClick={e => {
        if (e.metaKey || e.ctrlKey || e.shiftKey || e.altKey) return;
        e.preventDefault(); open(project.id);
      }}>{project.name}<small>{catalogue.categories[project.category]?.label} · Poids : {weight.format(w)}</small></a></li>)}</ul>
  </section>;
}

export function GraphAtlas() {
  const viewer = useRef<GraphViewer | null>(null), canvas = useRef<HTMLCanvasElement>(null);
  const labels = useRef<HTMLDivElement>(null), heading = useRef<HTMLHeadingElement>(null), search = useRef<HTMLInputElement>(null);
  const interrupted = useRef<{ hash: string; pose: GraphPose } | null>(null);
  const { visit, open, back, toggleIndex } = useGraphJourney(viewer, search);
  const [gpu, setGpu] = useState(true), [revision, setRevision] = useState(0);
  const index = visit.index || !gpu;
  const here = visit.id ? catalogue.byId.get(visit.id) : undefined;
  const system = here?.kind === "project";
  const returnButton = <button disabled={!here} onClick={back}>← Retour <kbd>Échap</kbd></button>;
  useLayoutEffect(() => {
    const surface = canvas.current, layer = labels.current;
    if (!surface || !layer) return;
    let active: GraphViewer | undefined;
    try { active = new GraphViewer(surface, layer, catalogue.scene, open); viewer.current = active; setGpu(true); }
    catch (error) { console.warn("Sillage : index textuel actif.", error instanceof Error ? error.message : "WebGL 2 indisponible."); setGpu(false); }
    function lost(event: Event) {
      event.preventDefault();
      if (active && viewer.current === active) {
        // The Index can navigate while the hidden renderer still holds the previous place.
        interrupted.current = surface?.parentElement?.hidden ? null : { hash: location.hash, pose: active.capture() };
        active.dispose(); active = undefined; viewer.current = null;
      }
      setGpu(false);
    }
    function restored() { setRevision(r => r + 1); }
    surface.addEventListener("webglcontextlost", lost); surface.addEventListener("webglcontextrestored", restored);
    return () => {
      surface.removeEventListener("webglcontextlost", lost); surface.removeEventListener("webglcontextrestored", restored);
      active?.dispose(); viewer.current = null;
    };
  }, [open, revision]);
  useLayoutEffect(() => {
    const engine = viewer.current;
    if (engine && !index) {
      const pose = interrupted.current?.hash === location.hash ? interrupted.current.pose : visit.pose;
      interrupted.current = null;
      try { engine.visit(visit.id, pose); }
      catch (error) {
        console.warn("Sillage : index textuel actif.", error);
        engine.dispose(); viewer.current = null; setGpu(false);
      }
    }
    heading.current?.focus({ preventScroll: true });
    window.scrollTo(0, visit.y);
  }, [visit, index, revision]);
  useEffect(() => {
    function escape(e: KeyboardEvent) {
      if (e.key === "Escape" && !e.defaultPrevented && visit.id) { e.preventDefault(); back(); }
    }
    window.addEventListener("keydown", escape); return () => { window.removeEventListener("keydown", escape); };
  }, [back, visit.id]);
  return <main className="studio graph-atlas" data-plate="sillage" data-catalogue="graphe" data-mode={index ? "index" : "scene"}>
    <header className="mast"><span className="imprint">oodhive / laboratoire</span>
      <span className="edition">Atlas des passages · Sillage</span>
      <button className="index-toggle" aria-pressed={index} disabled={!gpu} onClick={toggleIndex}>
        {index ? gpu ? "Vue spatiale" : "Index textuel" : "Index"}</button></header>
    <div className="graph-heading">{here ? <Address here={here} open={open} index={index} /> : <p className="kicker">Univers / Oud Hive</p>}
      <h1 ref={heading} tabIndex={-1}>{here?.name ?? "Carte des proximités"}</h1>
      <p>{!here ? `${String(catalogue.groups.length)} groupements · ${String(catalogue.clusters.length)} amas · ${String(catalogue.galaxies.length)} galaxies · ${number.format(catalogue.projects.length)} systèmes`
        : "members" in here ? here.kind === "galaxy" ? `${contents(here)} · ${number.format(stellarPopulation(here.count))} étoiles de lumière · Date médiane de création : ${frenchDay(here.medianDate)}` : `${contents(here)} · ${String(here.count)} systèmes`
        : description(here)}</p></div>
    <section className="graph-stage" aria-label={system ? `Système stellaire : ${here.name}` : "Carte de Sillage"}
      aria-describedby={system ? "system-description" : undefined} hidden={index} tabIndex={0} onKeyDown={e => {
      if (e.target !== e.currentTarget || e.ctrlKey || e.altKey || e.metaKey) return;
      const engine = viewer.current;
      if (["+", "=", "-"].includes(e.key)) { e.preventDefault(); engine?.magnify(e.key === "-" ? .5 : 2); }
      const directions: Record<string, [number, number]> = { ArrowLeft: [40, 0], ArrowRight: [-40, 0], ArrowUp: [0, 40], ArrowDown: [0, -40] };
      const delta = directions[e.key];
      if (delta) {
        e.preventDefault();
        if (system && !e.shiftKey) engine?.orbit(...delta); else engine?.pan(...delta);
      }
    }}>
      {system && <span id="system-description" className="sr-only">Une étoile entourée de trois orbites représente ce projet.
        Flèches : tourner autour de l’étoile. Plus et moins : zoomer. Échap : revenir.</span>}
      <canvas ref={canvas} aria-hidden="true" /><div className="graph-labels" ref={labels} aria-label="Repères de la carte" />
      <output data-graph-magnification aria-label="Grossissement" />
    </section>
    {index ? <Index key={visit.id ?? "atlas"} here={here} open={open} search={search} initial={visit.query} spatial={gpu} /> :
      <div className="graph-tools" role="group" aria-label={system ? "Commandes du système" : "Commandes de la carte"}>
        <button aria-label="Éloigner le point de vue" onClick={() => { viewer.current?.magnify(.5); }}>−</button>
        <button aria-label="Rapprocher le point de vue" onClick={() => { viewer.current?.magnify(2); }}>+</button>
        {system ? <>
          <button onClick={() => { viewer.current?.orient("oblique"); }}>Vue du système</button>
          <button onClick={() => { viewer.current?.orient("face"); }}>Plan des orbites</button>
          {returnButton}
        </> : <>
          <button onClick={() => { viewer.current?.orient("face"); }}>De face : sujets</button>
          <button onClick={() => { viewer.current?.orient("profile"); }}>De profil : dates</button>
        </>}
        <span>{system ? "Glisser : orbiter · Maj + glisser : déplacer · Molette : zoom" :
          "Molette : zoom · Glisser : déplacer · Maj + glisser : orbiter"}</span>
      </div>}
    <section className="graph-reading">
      {here && "record" in here ? <ProjectDetail project={here} open={open} /> : <>
        <p>Suivez les nœuds lumineux de la toile jusqu’aux galaxies. Le fin halo d’une étoile s’éclaire au survol ou au clavier ; activez-la pour ouvrir son projet.
          L’Index permet aussi de rejoindre un projet par son titre.</p>
        <p className="graph-aside">{String(catalogue.categories.length)} catégories · {String(catalogue.families.size)} familles éditoriales
          {" · "}{String(catalogue.classes.length)} types de livrables · {number.format(catalogue.bridges)} liens entre catégories</p>
      </>}
      <Legend />
    </section>
    <footer className="colophon">{(!system || index) && returnButton}
      <span>Autres fonds de Sillage : <a className="edition-link" href="?continu#sillage">19 projets</a>
        {" · "}<a className="edition-link" href="?continu&fonds=grand#sillage">{number.format(50_000)} projets</a></span></footer>
  </main>;
}
