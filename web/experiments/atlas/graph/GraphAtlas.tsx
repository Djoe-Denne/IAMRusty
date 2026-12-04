import { useCallback, useEffect, useLayoutEffect, useMemo, useRef, useState, type RefObject } from "react";
import { catalogue, expandedCatalogue, fold, frenchDay, metricNames, sceneAtDepth, type Community, type Project } from "./catalogue";
import { fragment, useGraphJourney } from "./journey";
import { starCountPerProject, stellarPopulation } from "./population";
import { categoryColors, type GraphPose } from "./scene";
import { GraphViewer } from "./viewer";
import { CategoryIndex } from "./discovery-index";
import { passagesAt, recommendations, type PassageRank } from "./discovery-data";
import { DiscoveryControls, DiscoveryExamples, PassageList, PersonalPanel, RegionComposition } from "./discovery-panels";
import { personalDeparture, profiles, useDiscoveryPreferences } from "./discovery-preferences";
import type { WebVariant } from "./discovery-web";
import { depthOptions, type DepthMetric, type GalaxyLight } from "./depth";
import { ObservatoryDepth, ObservatoryDestinations, ObservatoryPassages } from "./observatory";
import { correspondingRegion, fineMesh } from "./territory-mesh";
import "./graph.css";
import "./marks.css";
import "./observatory.css";
import "./open-atlas.css";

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

function Index({ here, open, search, initial, spatial, byCategory }: {
  here: Here; open: Open; search: RefObject<HTMLInputElement | null>; initial: string; spatial: boolean; byCategory: boolean;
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
      : byCategory ? "La recherche reste globale." : here && "record" in here ? "La fiche et ses liens figurent ci-dessous."
        : here ? `${levels[here.kind]} · ${contents(here)}` : "Groupements d’amas à explorer"}</p>
    {!words.length && byCategory ? <CategoryIndex active={here?.kind === "project" ? here : undefined}
      open={id => { open(id, spatial ? "scene" : "index"); }} /> : <ul className="graph-list">{entries.map(p => {
      if (!("members" in p)) return <li key={p.id}><button onClick={() => { open(p.id); }}>
        <span>{p.name}</span><small>{description(p)}</small></button></li>;
      const members = p.children.length !== 1 ? `Voir les ${contents(p)}` : p.kind === "group" ? "Voir l’amas" : "Voir la galaxie";
      return <li key={p.id} className="graph-community-row" data-region={p.id}>
        <button onClick={() => { open(p.id, spatial ? "scene" : "index"); }}>
          <span>{p.name}</span><small>{spatial ? "Situer sur la carte" : members}</small></button>
        {spatial && <button className="graph-members" aria-label={`${members} : ${p.name}`}
          onClick={() => { open(p.id, "index"); }}>{members}</button>}
      </li>;
    })}</ul>}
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

function ProjectDetail({ project: p, open, discovery }: { project: Project; open: Open; discovery: boolean }) {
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
      }}>{project.name}<small>{catalogue.categories[project.category]?.label} · Poids : {weight.format(w)}
        {discovery && project.category !== p.category ? " · Autre catégorie" : ""}</small></a></li>)}</ul>
  </section>;
}

function GuidedChoices({ here, open, destinations }: { here: Here; open: Open; destinations: RefObject<HTMLHeadingElement | null> }) {
  if (here?.kind === "project") return null;
  const choices = !here ? catalogue.groups : here.kind === "galaxy" ? here.members : here.children;
  return <section className="discovery-panel" aria-label="Destinations à ce niveau">
    <h2 ref={destinations} tabIndex={-1}>Destinations à ce niveau</h2>
    {here?.kind === "galaxy" ? <details><summary>Voir les {here.members.length} projets nommés</summary>
      <ul className="graph-list">{choices.map(p => <li key={p.id}><button onClick={() => { open(p.id); }}>{p.name}</button></li>)}</ul>
    </details> : <ul className="graph-list">{choices.map(p => <li key={p.id}><button onClick={() => { open(p.id); }}>
      {p.name}<small>{levels[p.kind]}{"members" in p ? ` · ${contents(p)}` : ""}</small>
    </button></li>)}</ul>}
    {here?.kind === "group" && here.children.length === 1 && here.children[0]?.children.length === 1 &&
      <button onClick={() => { const galaxy = here.children[0]?.children[0]; if (galaxy) open(galaxy.id); }}>
        Aller directement à la seule galaxie
      </button>}
  </section>;
}

function discoveryQuery() {
  const params = new URLSearchParams(location.search);
  const observatory = params.get("essai") === "observatoire";
  const openAtlas = observatory && params.get("interface") === "ouverte";
  const enabled = observatory || params.get("essai") === "sillage";
  const web = params.get("toile");
  const light: GalaxyLight = observatory && params.get("eclat") === "etoiles" ? "etoiles" : "population";
  return {
    enabled, observatory, openAtlas, guided: enabled && params.get("navigation") === "guidee",
    web: enabled && (web === "a" || web === "b" || web === "c") ? web : (observatory ? "c" : "a") as WebVariant,
    depth: (observatory ? depthOptions.find(option => option.id === params.get("profondeur"))?.id : undefined) ?? "creation",
    light,
    continuous: observatory && (params.get("nuages") === "continus" || (openAtlas && !params.has("nuages"))),
    category: enabled && params.get("lecture") === "categories",
    startPersonal: enabled && params.get("depart") === "personnel",
  };
}

export function GraphAtlas() {
  const [experiment] = useState(discoveryQuery);
  const viewer = useRef<GraphViewer | null>(null), canvas = useRef<HTMLCanvasElement>(null);
  const labels = useRef<HTMLDivElement>(null), heading = useRef<HTMLHeadingElement>(null), search = useRef<HTMLInputElement>(null);
  const passageDetail = useRef<HTMLHeadingElement>(null), focusPassage = useRef(false);
  const destinations = useRef<HTMLHeadingElement>(null);
  const exploreButton = useRef<HTMLButtonElement>(null), settingsButton = useRef<HTMLButtonElement>(null);
  const panelClose = useRef<HTMLButtonElement>(null), searchButton = useRef<HTMLButtonElement>(null);
  const returnToSearch = useRef(false);
  const interrupted = useRef<{ hash: string; pose: GraphPose } | null>(null);
  const personalStarted = useRef(false);
  const { visit, open, back, returnToGalaxy, toggleIndex } = useGraphJourney(viewer, search);
  const [gpu, setGpu] = useState(true), [revision, setRevision] = useState(0);
  const [guided, setGuided] = useState(experiment.guided), [web, setWeb] = useState<WebVariant>(experiment.web);
  const [depth, setDepth] = useState<DepthMetric>(experiment.depth);
  const [light, setLight] = useState<GalaxyLight>(experiment.light);
  const [continuous, setContinuous] = useState(experiment.continuous);
  const [seed, setSeed] = useState(0), [order, setOrder] = useState<PassageRank>("coverage");
  const [category, setCategory] = useState(experiment.category);
  const [panel, setPanel] = useState<"explorer" | "passages" | "personnel">("explorer");
  const [drawer, setDrawer] = useState<"explore" | "settings" | null>(null);
  const [selectedPassage, selectPassage] = useState<{ place: string | null; id: string } | null>(null);
  const personal = useDiscoveryPreferences(experiment.enabled);
  const index = visit.index || !gpu;
  const here = visit.id ? catalogue.byId.get(visit.id) : undefined;
  const system = here?.kind === "project";
  const free = !guided || system;
  const followed = useMemo(() => {
    const ids = new Set<string>();
    for (const { project } of recommendations(undefined, personal.current?.themes ?? [])) {
      ids.add(project.id);
      let at = catalogue.byId.get(project.community);
      while (at && at.kind !== "project") {
        ids.add(at.id);
        at = at.parent ? catalogue.byId.get(at.parent) : undefined;
      }
    }
    return ids;
  }, [personal.current]);
  const passages = useMemo(() => web === "c" ? passagesAt(here, order) : [], [here, order, web]);
  const activePassage = selectedPassage?.place === visit.id ? selectedPassage.id : null;
  const visiblePassages = useMemo(() => experiment.observatory
    ? passages.filter(passage => panel === "passages" && passage.id === activePassage &&
      (!experiment.openAtlas || drawer === "explore"))
    : passages, [activePassage, drawer, experiment.observatory, experiment.openAtlas, panel, passages]);
  const returnButton = <button disabled={!here} onClick={back}>← Retour <kbd>Échap</kbd></button>;
  const closeDrawer = useCallback(() => {
    if (drawer === "explore") exploreButton.current?.focus();
    if (drawer === "settings") settingsButton.current?.focus();
    setDrawer(null);
  }, [drawer]);
  useLayoutEffect(() => {
    const surface = canvas.current, layer = labels.current;
    if (!surface || !layer) return;
    let active: GraphViewer | undefined;
    try { active = new GraphViewer(surface, layer, sceneAtDepth(depth), open, depth); viewer.current = active; setGpu(true); }
    catch (error) { console.warn("Sillage : index textuel actif.", error instanceof Error ? error.message : "WebGL 2 indisponible."); setGpu(false); }
    function lost(event: Event) {
      event.preventDefault();
      if (active && viewer.current === active) {
        // The Index can navigate while the hidden renderer still holds the previous place.
        interrupted.current = surface?.parentElement?.hidden || surface?.parentElement?.inert
          ? null : { hash: location.hash, pose: active.capture() };
        active.dispose(); active = undefined; viewer.current = null;
      }
      setGpu(false);
    }
    function restored() { setRevision(r => r + 1); }
    surface.addEventListener("webglcontextlost", lost); surface.addEventListener("webglcontextrestored", restored);
    return () => {
      surface.removeEventListener("webglcontextlost", lost); surface.removeEventListener("webglcontextrestored", restored);
      if (active && viewer.current === active && !surface.parentElement?.hidden && !surface.parentElement?.inert)
        interrupted.current = { hash: location.hash, pose: active.capture() };
      active?.dispose(); viewer.current = null;
    };
  }, [depth, open, revision]);
  useLayoutEffect(() => { viewer.current?.setGuided(guided); }, [depth, guided, revision]);
  useLayoutEffect(() => { viewer.current?.setGalaxyLight(light); }, [depth, light, revision]);
  useLayoutEffect(() => { if (experiment.enabled) viewer.current?.setFollowed(followed); }, [depth, experiment.enabled, followed, revision]);
  useLayoutEffect(() => {
    try { viewer.current?.setWeb(web, visiblePassages, seed, experiment.enabled, experiment.observatory, continuous, experiment.openAtlas); }
    catch (error) {
      console.warn("Sillage : index textuel actif.", error);
      viewer.current?.dispose(); viewer.current = null; setGpu(false);
    }
  }, [continuous, depth, experiment.enabled, experiment.observatory, experiment.openAtlas, revision, seed, visiblePassages, web]);
  useLayoutEffect(() => {
    if (focusPassage.current && passageDetail.current) {
      focusPassage.current = false;
      passageDetail.current.focus();
    }
  }, [selectedPassage]);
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
  }, [visit, index, revision, depth]);
  useLayoutEffect(() => {
    if (experiment.openAtlas && index) search.current?.focus({ preventScroll: true });
    else if (returnToSearch.current) {
      returnToSearch.current = false;
      searchButton.current?.focus({ preventScroll: true });
    } else heading.current?.focus({ preventScroll: true });
    window.scrollTo(0, visit.y);
  }, [experiment.openAtlas, visit, index, revision]);
  useLayoutEffect(() => { if (drawer) panelClose.current?.focus({ preventScroll: true }); }, [drawer]);
  useEffect(() => {
    function escape(e: KeyboardEvent) {
      if (e.key !== "Escape" || e.defaultPrevented) return;
      if (experiment.openAtlas && drawer) { e.preventDefault(); closeDrawer(); }
      else if (experiment.openAtlas && index && gpu) {
        e.preventDefault(); returnToSearch.current = true; toggleIndex();
      }
      else if (visit.id) { e.preventDefault(); back(); }
    }
    window.addEventListener("keydown", escape); return () => { window.removeEventListener("keydown", escape); };
  }, [back, closeDrawer, drawer, experiment.openAtlas, gpu, index, toggleIndex, visit.id]);
  useEffect(() => {
    if (personalStarted.current || !experiment.startPersonal) return;
    personalStarted.current = true;
    const departure = !visit.id && personalDeparture(personal.current);
    if (departure) open(departure);
  }, [experiment.startPersonal, open, personal.current, visit.id]);
  useEffect(() => {
    if (!experiment.enabled) return;
    const url = new URL(location.href);
    url.searchParams.set("navigation", guided ? "guidee" : "combinee");
    url.searchParams.set("toile", web);
    url.searchParams.set("lecture", category ? "categories" : "proximites");
    url.searchParams.set("univers", personal.profile);
    if (experiment.observatory) {
      url.searchParams.set("profondeur", depth);
      url.searchParams.set("eclat", light);
      url.searchParams.set("nuages", continuous ? "continus" : "noyaux");
    }
    if (url.href !== location.href) history.replaceState(history.state, "", url);
  }, [category, continuous, depth, experiment.enabled, experiment.observatory, guided, light, personal.profile, visit, web]);
  const controls = <DiscoveryControls guided={guided} web={web} seed={seed} profile={personal.profile} readByCategory={category}
    onGuided={setGuided} onWeb={variant => {
      setWeb(variant);
      if (variant !== "c" && panel === "passages") setPanel("explorer");
    }} onSeed={setSeed} onProfile={personal.setProfile}
    onReading={byCategory => { setCategory(byCategory); if (!index) { setDrawer(null); toggleIndex(); } }} />;
  const count = here && "members" in here ? here.count : catalogue.projects.length;
  const compareCatalogue = (size: "500" | "2000") => {
    const url = new URL(location.href);
    url.searchParams.set("charge", size);
    url.searchParams.set("nuages", continuous ? "continus" : "noyaux");
    url.searchParams.set("navigation", guided ? "guidee" : "combinee");
    return url.search + url.hash;
  };
  const compareMesh = (fine: boolean) => {
    const url = new URL(location.href);
    url.searchParams.set("maillage", fine ? "fin" : "large");
    url.searchParams.set("nuages", continuous ? "continus" : "noyaux");
    if (fine !== fineMesh && here && (here.kind === "group" || here.kind === "cluster")) {
      url.hash = fragment(correspondingRegion(here.id, fine));
    }
    return url.search + url.hash;
  };
  const material = <div className="observatory-material">
    {web !== "a" && <label>Nuages<select value={continuous ? "continus" : "noyaux"} onChange={event => {
      setContinuous(event.target.value === "continus");
    }}><option value="noyaux">Noyaux diffus</option><option value="continus">Volume continu</option></select></label>}
    <nav aria-label="Taille du fonds d’essai">
      <a aria-current={!expandedCatalogue ? "true" : undefined} href={compareCatalogue("500")}>500 projets</a>
      <a aria-current={expandedCatalogue ? "true" : undefined} href={compareCatalogue("2000")}>{number.format(2000)} projets simulés</a>
    </nav>
    <nav aria-label="Maillage des territoires">
      <a aria-current={!fineMesh ? "true" : undefined} href={compareMesh(false)}>3 groupements</a>
      <a aria-current={fineMesh ? "true" : undefined} href={compareMesh(true)}>6 groupements</a>
    </nav>
  </div>;
  const depthControls = <ObservatoryDepth metric={depth} light={light} onMetric={setDepth} onLight={setLight} />;
  const openDestination: Open = (id, mode) => { if (experiment.openAtlas) setDrawer(null); open(id, mode); };
  return <main className="studio graph-atlas" data-plate="sillage" data-catalogue="graphe" data-mode={index ? "index" : "scene"}
    data-observatory={experiment.observatory ? "" : undefined}
    data-open-atlas={experiment.openAtlas ? "" : undefined}
    data-experiment={experiment.enabled ? "sillage" : undefined} data-navigation={experiment.enabled ? guided ? "guidee" : "combinee" : undefined}
    data-toile={experiment.enabled ? web : undefined}>
    <header className="mast"><span className="imprint">{experiment.openAtlas ? "Sillage" : experiment.observatory ? "oodhive" : "oodhive / laboratoire"}</span>
      {!experiment.openAtlas && <span className="edition">{experiment.observatory ? "Sillage" : "Atlas des passages · Sillage"}</span>}
      <div className={experiment.openAtlas ? "atlas-actions" : undefined}>
        {experiment.openAtlas && !index && <button ref={exploreButton} aria-expanded={drawer === "explore"}
          onClick={() => { setDrawer(drawer === "explore" ? null : "explore"); }}>
          {system ? "Fiche du projet" : "Explorer"}</button>}
        <button ref={searchButton} className="index-toggle" aria-pressed={index} disabled={!gpu}
          onClick={() => { setDrawer(null); returnToSearch.current = index; toggleIndex(); }}>
          {index ? gpu ? "Vue spatiale" : "Index textuel" : experiment.openAtlas ? "Rechercher" :
            experiment.observatory ? "Rechercher un projet" : "Index"}</button>
        {experiment.openAtlas && <button ref={settingsButton} className="atlas-settings-trigger" aria-expanded={drawer === "settings"}
          aria-label="Réglages de la carte" onClick={() => { setDrawer(drawer === "settings" ? null : "settings"); }}>
          Réglages</button>}
      </div></header>
    <div className="graph-heading" data-root={!here ? "" : undefined}>{here ? <Address here={here} open={open} index={index} /> :
      !experiment.observatory && <p className="kicker">Univers / Oud Hive</p>}
      <h1 ref={heading} tabIndex={-1}>{here?.name ?? "Carte des proximités"}</h1>
      {experiment.enabled && !experiment.observatory &&
        <p className="discovery-visit">Visite : {here ? levels[here.kind] : "Univers"}. Le grossissement indique le cadrage.</p>}
      {experiment.enabled && !experiment.observatory && !index && !system && <button className="discovery-skip" onClick={() => { destinations.current?.focus(); }}>
        Voir les destinations nommées
      </button>}
      {!experiment.openAtlas && <p>{experiment.observatory && !system ?
        `${number.format(count)} projets${expandedCatalogue && !here ? " · Simulation" : ""}${fineMesh && !here
          ? ` · ${number.format(catalogue.groups.length)} groupements · ${number.format(catalogue.categories.length)} catégories` : ""}` :
        !here ? `${String(catalogue.groups.length)} groupements · ${String(catalogue.clusters.length)} amas · ${String(catalogue.galaxies.length)} galaxies · ${number.format(catalogue.projects.length)} systèmes`
        : "members" in here ? here.kind === "galaxy" ? `${contents(here)} · ${number.format(stellarPopulation(here.count))} étoiles de lumière · Date médiane de création : ${frenchDay(here.medianDate)}` : `${contents(here)} · ${String(here.count)} systèmes`
        : description(here)}</p>}</div>
    <section className="graph-stage" aria-label={system ? `Système stellaire : ${here.name}` : "Carte de Sillage"}
      aria-describedby={system ? "system-description" : undefined} hidden={index && !experiment.openAtlas}
      inert={experiment.openAtlas && index} tabIndex={0} data-manual={guided ? "false" : "true"} onKeyDown={e => {
      if (e.target !== e.currentTarget || e.ctrlKey || e.altKey || e.metaKey) return;
      const engine = viewer.current;
      if (free && ["+", "=", "-"].includes(e.key)) { e.preventDefault(); engine?.magnify(e.key === "-" ? .5 : 2); }
      const directions: Record<string, [number, number]> = { ArrowLeft: [40, 0], ArrowRight: [-40, 0], ArrowUp: [0, 40], ArrowDown: [0, -40] };
      const delta = directions[e.key];
      if (delta && (free || experiment.observatory)) {
        e.preventDefault();
        if ((system || experiment.observatory) && (!e.shiftKey || !free)) engine?.orbit(...delta); else engine?.pan(...delta);
      }
    }}>
      {system && <span id="system-description" className="sr-only">Une étoile entourée de trois orbites représente ce projet.
        Flèches : tourner autour de l’étoile. Plus et moins : zoomer. Échap : revenir.</span>}
      <canvas ref={canvas} aria-hidden="true" /><div className="graph-labels" ref={labels} aria-label="Repères de la carte" />
      {!experiment.observatory && web === "c" && !system && passages.map((passage, i) => <button key={passage.id} type="button" className="discovery-map-passage"
        data-web-passage={passage.id} hidden aria-label={`Passage ${String(i + 1)} : ${passage.left.name} vers ${passage.right.name}`}
        onClick={() => { focusPassage.current = true; selectPassage({ place: visit.id, id: passage.id }); }}>{i + 1}</button>)}
      <output data-graph-magnification aria-label="Grossissement" />
    </section>
    {index ? <Index key={visit.id ?? "atlas"} here={here} open={open} search={search} initial={visit.query} spatial={gpu} byCategory={category} /> :
      <div className="graph-tools" role="group" aria-label={system ? "Commandes du système" : "Commandes de la carte"}>
        {free && <><button aria-label="Éloigner le point de vue" onClick={() => { viewer.current?.magnify(.5); }}>−</button>
          <button aria-label="Rapprocher le point de vue" onClick={() => { viewer.current?.magnify(2); }}>+</button></>}
        {system ? <>
          <button onClick={() => { viewer.current?.orient("oblique"); }}>Vue du système</button>
          <button onClick={() => { viewer.current?.orient("face"); }}>Plan des orbites</button>
          {returnButton}
          {experiment.enabled && <button onClick={returnToGalaxy}>Revenir à la galaxie</button>}
        </> : <>
          {experiment.observatory && <>
            <button onClick={() => { viewer.current?.orient("relief"); }}>{experiment.openAtlas ? "Relief" : "Relief 3D"}</button>
            {(!experiment.openAtlas || guided) && <>
              <button aria-label="Tourner la carte à gauche" onClick={() => { viewer.current?.orbit(-50, 0); }}>↶</button>
              <button aria-label="Tourner la carte à droite" onClick={() => { viewer.current?.orbit(50, 0); }}>↷</button>
            </>}
          </>}
          <button aria-label="De face : sujets" onClick={() => { viewer.current?.orient("face"); }}>
            {experiment.observatory ? "Sujets" : "De face : sujets"}</button>
          <button aria-label={experiment.observatory ? "Voir le relief de profil" : "De profil : dates"}
            onClick={() => { viewer.current?.orient("profile"); }}>
            {experiment.observatory ? "Profil" : "De profil : dates"}</button>
          {experiment.observatory && here && returnButton}
        </>}
        <span>{experiment.observatory && !system ? guided ? "Flèches : tourner la carte" : "Glisser : orbiter · Maj + glisser : déplacer · Molette : zoom" :
          guided ? system ? "Plus et moins : cadrer le système · Molette : faire défiler la page" :
          "Ouvrez un repère nommé, ou utilisez l’Index et le fil d’Ariane." : system ? "Glisser : orbiter · Maj + glisser : déplacer · Molette : zoom" :
          "Molette : zoom · Glisser : déplacer · Maj + glisser : orbiter"}</span>
      </div>}
    {experiment.enabled && !experiment.observatory && controls}
    <section className="graph-reading" hidden={experiment.openAtlas && drawer !== "explore"}
      aria-label={experiment.openAtlas ? system ? "Fiche et projets reliés" : "Explorer Sillage" : undefined}>
      {experiment.openAtlas && drawer === "explore" && <div className="atlas-drawer-header">
        <p>{system ? "Projet" : "Explorer"}</p><button ref={panelClose} aria-label="Fermer le panneau" onClick={closeDrawer}>×</button>
      </div>}
      {experiment.observatory && (!index || !gpu) && !system && <div className="observatory-rail">
        <div className="observatory-rail-switch" role="group" aria-label="Explorer la carte">
          <button aria-pressed={panel === "explorer"} onClick={() => { setPanel("explorer"); }}>Explorer</button>
          {web === "c" && <button aria-pressed={panel === "passages"} onClick={() => { setPanel("passages"); }}>
            Passages <small>{passages.length}</small></button>}
          <button aria-pressed={panel === "personnel"} onClick={() => { setPanel("personnel"); }}>Mon univers</button>
        </div>
        {(panel === "explorer" || (panel === "passages" && web !== "c")) && <>
          {!experiment.openAtlas && <>{material}{depthControls}</>}
          <ObservatoryDestinations here={here} open={openDestination} metric={depth} />
          {here && <details className="observatory-composition"><summary>Composition de la région</summary>
            <RegionComposition region={here} /></details>}
        </>}
        {panel === "passages" && web === "c" && <ObservatoryPassages entries={passages} here={here?.id}
          active={activePassage} onActive={id => { selectPassage(id ? { place: visit.id, id } : null); }} open={openDestination} />}
        {panel === "personnel" && <>
          <label className="observatory-profile">Profil
            <select value={personal.profile} onChange={event => {
              const profile = profiles.find(option => option.id === event.target.value);
              if (profile) personal.setProfile(profile.id);
            }}>{profiles.map(profile => <option key={profile.id} value={profile.id}>{profile.name}</option>)}</select>
          </label>
          <PersonalPanel personal={personal} here={here} open={openDestination} />
        </>}
      </div>}
      {experiment.observatory && system && <PersonalPanel personal={personal} here={here} open={open} />}
      {experiment.enabled && !experiment.observatory && <>
        {!index && !system && <GuidedChoices here={here} open={open} destinations={destinations} />}
        <PersonalPanel personal={personal} here={here} open={open} />
        {system ? <DiscoveryExamples project={here} open={open} /> : <>
          <p>En vue Dates : de gauche (plus ancien) à droite (plus récent). Cet écart ne mesure pas une proximité de sujets.</p>
          {here && <RegionComposition region={here} />}
          {web === "b" && <p>La toile représente des concentrations de projets. Un voisinage de nuages ne prouve aucun lien.</p>}
          {web === "c" && <PassageList entries={passages} rank={order} active={activePassage} onRank={next => { setOrder(next); selectPassage(null); }}
            onActive={id => { selectPassage(id ? { place: visit.id, id } : null); }} navigate={open} detail={passageDetail}
            legend={here?.kind === "galaxy" ? "Les nappes s’amorcent aux projets qui documentent un passage vers une autre galaxie." :
              "Les nappes joignent les projets reliés de deux régions."} />}
        </>}
      </>}
      {here && "record" in here ? <ProjectDetail project={here} open={openDestination} discovery={experiment.enabled} /> : !experiment.observatory && <>
        <p>Suivez les nœuds lumineux de la toile jusqu’aux galaxies. Le fin halo d’une étoile s’éclaire au survol ou au clavier ; activez-la pour ouvrir son projet.
          L’Index permet aussi de rejoindre un projet par son titre.</p>
        <p className="graph-aside">{String(catalogue.categories.length)} catégories · {String(catalogue.families.size)} familles éditoriales
          {" · "}{String(catalogue.classes.length)} types de livrables · {number.format(catalogue.bridges)} liens entre catégories</p>
      </>}
      {!experiment.observatory && <Legend />}
    </section>
    {experiment.openAtlas && drawer === "settings" && <section className="atlas-settings" aria-label="Réglages">
      <div className="atlas-drawer-header"><p>Réglages</p><button ref={panelClose} aria-label="Fermer le panneau" onClick={closeDrawer}>×</button></div>
      <div className="atlas-settings-body">{material}{depthControls}
        <details><summary>Options de la carte</summary>{controls}</details>
      </div>
    </section>}
    {experiment.observatory && !experiment.openAtlas && <details className="observatory-settings"><summary>Options de la carte</summary>{controls}</details>}
    {!experiment.openAtlas && <footer className="colophon">{(!system || index) && (!experiment.observatory || index) && returnButton}
      <span>Autres fonds de Sillage : <a className="edition-link" href="?continu#sillage">19 projets</a>
        {" · "}<a className="edition-link" href="?continu&fonds=grand#sillage">{number.format(50_000)} projets</a></span></footer>}
  </main>;
}
