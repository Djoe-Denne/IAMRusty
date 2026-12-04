import { useCallback, useEffect, useLayoutEffect, useMemo, useRef, useState, type PointerEvent } from "react";
import { createRoot } from "react-dom/client";
import { atlas, atlasGroups, destinations, largeEdition, shared, type Place } from "./catalogue";
import { WorldViewer } from "./continuous/viewer";
import type { Bookmarks } from "./continuous/navigation";
import { skyChildren } from "./continuous/sky-hierarchy";
import { plates, plateIds } from "./instruments";
import { Observatory } from "./observatory";
import { fragmentFor, useJourney } from "./route";
import { clamp, cutReading, fieldFor, type View } from "./space";
import "./studio.css";

const kindNames = { atlas: "Collection", domain: "Domaine", cluster: "Amas", study: "Famille", project: "Projet" };
const fmt = (n: number) => String(n).padStart(2, "0");
const numberFormat = new Intl.NumberFormat("fr-FR");
const countProjects = (n: number) => `${numberFormat.format(n)} projet${n === 1 ? "" : "s"}`;
const calendar = new Intl.DateTimeFormat("fr-FR", { dateStyle: "long", timeZone: "UTC" });
function additionDate(node: Place) {
  const day = node.lastAddedOn;
  if (!day) return "date inconnue";
  const instant = Date.parse(`${day}T00:00:00Z`);
  return Number.isFinite(instant) ? calendar.format(instant) : "date inconnue";
}
function contentsOf(node: Place, sky: boolean) {
  if (node.kind === "study") return `${countProjects(node.projects)} dans « ${node.name} »`;
  if (sky && node.kind === "cluster") return `${String(node.children.length)} galaxies · ${countProjects(node.projects)}`;
  if (sky && node.kind === "domain" && atlasGroups().byDomain.has(node)) {
    return `${String(skyChildren(node, atlasGroups()).length)} amas · ${String(node.children.length)} galaxies · ${countProjects(node.projects)}`;
  }
  const count = node.children.length, kind = node.kind === "atlas" ? "domaine" : "famille";
  return `${String(count)} ${kind}${count === 1 ? "" : "s"} à explorer · ${countProjects(node.projects)} au total`;
}
const motionPreference = window.matchMedia("(prefers-reduced-motion: reduce)");
const continuousEdition = largeEdition || new URLSearchParams(location.search).has("continu");
const worldReading = {
  strates: "Plus un sujet rassemble de projets, plus son sommet est haut. Ouvrez un domaine pour comparer ses familles.",
  sillage: "Les sujets proches se côtoient sur la carte. Une galaxie représente une famille, une étoile un projet.",
};
const leafKeys = {
  sillage: "Un éclat ambré sur l’orbite témoin pour chaque observation publiée en trente jours. Leur espacement ne représente pas des dates.",
  strates: "Le terrain est devenu une carotte. Sur sa tranche, une incision correspond à une observation publiée en trente jours.",
  contrepoint: "Les voix se referment en un timbre. Chaque faisceau de cinq fils correspond à une observation ; le nombre de méthodes infléchit la torsion.",
};

function Studio() {
  const { route, visit, outward, go, back, compare } = useJourney();
  const [marked, setMarked] = useState<string | null>(null);
  const [tool, setTool] = useState(0);
  const [motion, setMotion] = useState(!motionPreference.matches);
  const [gpu, setGpu] = useState(true);
  const [index, setIndex] = useState(false);
  const [revision, setRevision] = useState(0);
  const canvas = useRef<HTMLCanvasElement>(null), layer = useRef<HTMLDivElement>(null);
  const stage = useRef<HTMLElement>(null);
  const engine = useRef<Observatory | WorldViewer | null>(null);
  const bookmarks = useRef<Bookmarks>(new WeakMap()), visitMarks = useRef(new WeakMap<object, string>());
  const sketchViews = useRef(new Map<string, View>()), register = useRef<HTMLElement | null>(null);
  const revealIndexHeading = useRef(false);
  const bindRegister = useCallback((node: HTMLElement | null) => {
    if (!node && register.current?.contains(document.activeElement)) stage.current?.focus({ preventScroll: true });
    register.current = node;
  }, []);
  const enterFromCanvas = useRef<(id: string) => void>(() => {});
  const previous = useRef(route), memory = useRef(new Map<string, string>());
  const pointer = useRef<{ id: number; x: number; y: number; lastX: number; lastY: number; startTool: number; dragged: boolean } | null>(null);
  const here = route.steps.at(-1) ?? atlas;
  const plate = route.plate, instrument = plates[plate], leaf = here.kind === "project";
  const worldPlate = continuousEdition && plate !== "contrepoint" ? plate : null;
  const field = useMemo(() => worldPlate ? null : fieldFor(here, plate), [here, plate, worldPlate]);
  const sky = worldPlate === "sillage";
  const marks = useMemo(() => {
    if (sky) return skyChildren(here, atlasGroups());
    return worldPlate ? here.children : field?.anchors.map(a => a.node) ?? [];
  }, [field, here, sky, worldPlate]);
  const choices = useMemo(() => sky && !leaf ? marks : destinations(here), [here, marks, sky, leaf]);
  const selected = choices.find(node => node.id === marked);
  const asIndex = index || !gpu;
  const cut = !asIndex && field && plate === "strates" && !leaf ? cutReading(field, tool, selected) : null;
  const bridge = plate === "sillage" && selected && !leaf && !(worldPlate && (here === atlas || selected.kind === "cluster")) ? choices.filter(node => node !== selected)
    .map(node => ({ node, methods: shared(node, selected) })).filter(pair => pair.methods.length > 0)
    .sort((a, b) => b.methods.length - a.methods.length)[0] : undefined;

  useEffect(() => {
    const preference = () => { setMotion(!motionPreference.matches); };
    motionPreference.addEventListener("change", preference);
    return () => { motionPreference.removeEventListener("change", preference); };
  }, []);

  const failGraphics = useCallback((error: unknown) => {
    console.warn("Atlas : index textuel actif.", error instanceof Error ? error.message : "Contexte perdu.");
    if (document.activeElement?.closest(".marks, .apparatus, .index-toggle")) stage.current?.focus({ preventScroll: true });
    engine.current?.dispose();
    engine.current = null;
    setGpu(false);
  }, []);
  useLayoutEffect(() => {
    const surface = canvas.current;
    if (!surface) return;
    try { engine.current = worldPlate ? new WorldViewer(surface, worldPlate, bookmarks.current, id => { enterFromCanvas.current(id); }, setTool)
      : new Observatory(surface, sketchViews.current); setGpu(true); }
    catch (error) { failGraphics(error); }
    const lost = (event: Event) => { event.preventDefault(); failGraphics(null); };
    const restored = () => { setRevision(n => n + 1); };
    surface.addEventListener("webglcontextlost", lost);
    surface.addEventListener("webglcontextrestored", restored);
    return () => {
      surface.removeEventListener("webglcontextlost", lost);
      surface.removeEventListener("webglcontextrestored", restored);
      engine.current?.dispose(); engine.current = null;
    };
  }, [revision, failGraphics, worldPlate]);
  useLayoutEffect(() => {
    engine.current?.configure(!asIndex, motion);
  }, [asIndex, motion, revision, worldPlate]);
  useLayoutEffect(() => {
    const old = previous.current;
    const changed = old.steps.at(-1) !== here;
    const savedMark = worldPlate ? visitMarks.current.get(visit) : memory.current.get(here.id);
    const nextMark = choices.find(node => node.id === savedMark)?.id ?? null;
    setMarked(nextMark);
    try {
      if (!asIndex && layer.current && engine.current) {
        if (engine.current instanceof WorldViewer) engine.current.mountPlace(here, visit, layer.current, changed);
        else if (field) engine.current.mount(field, outward.current, layer.current, changed);
        engine.current.select(nextMark);
        if (plate === "contrepoint" && !leaf && nextMark) {
          const voice = choices.findIndex(node => node.id === nextMark);
          const last = Math.max(1, choices.length - 1);
          if (voice >= 0 && Math.round(engine.current.tool * last) !== voice) engine.current.setTool(voice / last);
        }
        setTool(engine.current.tool);
      }
    } catch (error) { failGraphics(error); }
    previous.current = route;
    if (changed && asIndex && revealIndexHeading.current) {
      const title = register.current?.querySelector("h2");
      title?.focus({ preventScroll: true }); title?.scrollIntoView({ block: "start" });
    } else if (changed) stage.current?.focus({ preventScroll: true });
    revealIndexHeading.current = false;
  }, [asIndex, field, here, route, visit, revision, failGraphics, outward, choices, leaf, plate, worldPlate]);
  function mark(node: Place) {
    memory.current.set(here.id, node.id);
    if (worldPlate) visitMarks.current.set(visit, node.id);
    setMarked(node.id);
    if (!asIndex) engine.current?.select(node.id);
    if (plate === "contrepoint" && !leaf) {
      const position = choices.indexOf(node) / Math.max(1, choices.length - 1);
      if (!asIndex) engine.current?.setTool(position);
      setTool(position);
    }
  }
  function enter(node: Place) {
    revealIndexHeading.current = asIndex;
    mark(node);
    go(node);
  }
  useLayoutEffect(() => {
    enterFromCanvas.current = id => { const child = marks.find(node => node.id === id); if (child) enter(child); };
  });
  function selectOrEnter(node: Place) {
    if (marked === node.id) enter(node);
    else mark(node);
  }
  function adjust(value: number) {
    const next = clamp(value);
    if (plate === "contrepoint" && !leaf) {
      const node = choices[Math.round(next * (choices.length - 1))];
      if (node) { setMarked(node.id); memory.current.set(here.id, node.id); engine.current?.select(node.id); }
    }
    setTool(next); engine.current?.setTool(next);
  }
  function pointerDown(event: PointerEvent<HTMLCanvasElement>) {
    if (event.button !== 0 || !event.isPrimary) return;
    event.currentTarget.setPointerCapture(event.pointerId);
    pointer.current = { id: event.pointerId, x: event.clientX, y: event.clientY,
      lastX: event.clientX, lastY: event.clientY, startTool: tool, dragged: false };
  }
  function pointerMove(event: PointerEvent<HTMLCanvasElement>) {
    const p = pointer.current;
    if (!p || p.id !== event.pointerId) return;
    if (Math.hypot(event.clientX - p.x, event.clientY - p.y) > 4) p.dragged = true;
    if (p.dragged) {
      if (plate === "sillage") engine.current?.orbit(event.clientX - p.lastX, event.clientY - p.lastY);
      else adjust(p.startTool + (event.clientY - p.y) / Math.max(160, event.currentTarget.clientHeight * 0.62));
    }
    p.lastX = event.clientX; p.lastY = event.clientY;
  }
  function pointerUp(event: PointerEvent<HTMLCanvasElement>) {
    const p = pointer.current;
    if (!p || p.id !== event.pointerId) return;
    pointer.current = null;
    if (p.dragged || leaf) return;
    const rect = event.currentTarget.getBoundingClientRect();
    const id = engine.current?.pick(event.clientX - rect.left, event.clientY - rect.top);
    const node = choices.find(n => n.id === id);
    if (node) selectOrEnter(node);
  }
  useEffect(() => {
    const surface = canvas.current;
    if (!surface || plate !== "sillage" || asIndex || worldPlate) return;
    const wheel = (event: WheelEvent) => {
      if (event.ctrlKey || event.metaKey) return;
      event.preventDefault(); engine.current?.zoom(event.deltaY);
    };
    surface.addEventListener("wheel", wheel, { passive: false });
    return () => { surface.removeEventListener("wheel", wheel); };
  }, [plate, asIndex, worldPlate]);

  const mapPath = route.steps;
  const note = leaf ? here.note : (selected?.note ?? (here === atlas ? (worldPlate ? worldReading[worldPlate] : instrument.sentence) : here.note));
  const otherEdition = `${largeEdition ? "?continu" : "?continu&fonds=grand"}${fragmentFor(route)}`;
  const datedPlace = leaf ? here : selected ?? here;
  function orientSky(view: "face" | "profile") {
    if (engine.current instanceof WorldViewer) engine.current.orientSky(view);
  }
  useEffect(() => {
    // On a reloaded deep link focus starts on the document, outside the stage.
    const escape = (event: KeyboardEvent) => {
      if (event.key === "Escape" && route.steps.length > 1 && !event.defaultPrevented) { event.preventDefault(); back(); }
    };
    document.addEventListener("keydown", escape);
    return () => { document.removeEventListener("keydown", escape); };
  }, [back, route.steps.length]);
  function focusChoices() {
    const selector = asIndex ? ".index-entries button" : "button[data-mark]";
    const buttons = stage.current?.querySelectorAll<HTMLButtonElement>(selector);
    const first = buttons && Array.from(buttons).find(button => getComputedStyle(button).visibility === "visible");
    (first ?? stage.current)?.focus();
  }
  function indexEntries() {
    return <ol className="index-entries">{choices.map((node, i) => <li key={node.id}>
      <button onClick={() => { enter(node); }}>
        <span className="folio">{fmt(i + 1)}</span><span>{node.name}<small>{leaf ? `En commun : ${shared(here, node).join(", ")}`
          : node.kind === "cluster" ? contentsOf(node, sky) : `${kindNames[node.kind]} · ${countProjects(node.projects)}`}
          {sky && <> · Dernier ajout : <time dateTime={node.lastAddedOn}>{additionDate(node)}</time></>}</small></span><i aria-hidden>↗</i>
      </button></li>)}</ol>;
  }
  return <main className="studio" data-plate={plate} data-catalogue={largeEdition ? "grand" : undefined} data-world={worldPlate ? "continuous" : undefined}
    data-level={worldPlate ? here.kind : undefined} data-mode={asIndex ? "index" : "scene"}>
    <header className="mast">
      <div className="imprint"><svg viewBox="0 0 42 27" aria-hidden="true"><path d="M2 17C2 4 17 2 22 11S34 25 39 13C43 0 27 1 21 13S4 29 2 17Z" /></svg>
        <span>oodhive<span className="imprint-sep"> / </span><span className="lab-name">laboratoire</span></span></div>
      <nav className="plate-switch" aria-label="Comparer les instruments">{plateIds.map(id =>
        <button key={id} aria-pressed={id === plate} onClick={() => { compare(id); }}><i>{plates[id].number}</i> {plates[id].title}</button>)}</nav>
      <button className="index-toggle" aria-pressed={asIndex} onClick={() => { setIndex(!index); }} disabled={!gpu}>
        <span aria-hidden>{asIndex ? "◉" : "☷"}</span> {asIndex ? (gpu ? "Vue spatiale" : "Index textuel") : "Index"}
      </button>
    </header>
    <section className="stage" ref={stage} tabIndex={0} aria-label={`${instrument.title} : ${here.name}`}
      aria-describedby="atlas-keys" onKeyDown={event => {
        if (event.target !== stage.current || event.ctrlKey || event.metaKey || event.altKey) return;
        if (engine.current instanceof WorldViewer && !asIndex) {
          if (event.key === "+" || event.key === "=" || event.key === "-") {
            event.preventDefault(); engine.current.zoom(event.key === "-" ? 105 : -105); return;
          }
          if (event.shiftKey && ["ArrowRight", "ArrowLeft", "ArrowUp", "ArrowDown"].includes(event.key)) {
            event.preventDefault();
            engine.current.pan(event.key === "ArrowRight" ? -38 : event.key === "ArrowLeft" ? 38 : 0,
              event.key === "ArrowUp" ? 38 : event.key === "ArrowDown" ? -38 : 0); return;
          }
        }
        const index = choices.findIndex(node => node.id === marked);
        if (event.key === "Enter") {
          event.preventDefault();
          const node = selected ?? choices[0]; if (node) enter(node);
        } else if (event.key === "ArrowRight" || event.key === "ArrowLeft") {
          event.preventDefault();
          const next = index < 0 ? 0 : (index + (event.key === "ArrowRight" ? 1 : -1) + choices.length) % choices.length;
          const node = choices[next]; if (node) mark(node);
        }
      }}>
      <span className="sr-only" id="atlas-keys">Flèches gauche et droite : choisir un repère. Entrée : le rejoindre. Échap : revenir au lieu précédent.
        {worldPlate && " Plus et moins : grossir librement. Maj et les flèches : déplacer le regard."}</span>
      <canvas ref={canvas} aria-hidden="true" onPointerDown={worldPlate ? undefined : pointerDown}
        onPointerMove={worldPlate ? undefined : pointerMove} onPointerUp={worldPlate ? undefined : pointerUp}
        onLostPointerCapture={() => { pointer.current = null; }} onPointerCancel={() => { pointer.current = null; }} />
      <div className="marks" ref={layer} aria-label="Repères dans la scène" hidden={asIndex}>
        {(!leaf || worldPlate) && marks.map((node, i) => <button key={`${plate}/${node.id}`} data-mark={node.id}
          data-cluster={node.kind === "cluster" ? "" : undefined}
          className={`mark${marked === node.id ? " chosen" : ""}`} aria-pressed={marked === node.id}
          aria-label={worldPlate ? node.name : `${fmt(i + 1)} ${node.name}`}
          aria-description={sky ? `${kindNames[node.kind]} · ${countProjects(node.projects)} · Dernier ajout simulé : ${additionDate(node)}`
            : worldPlate === "strates" && node.kind !== "project" ? countProjects(node.projects) : undefined}
          onClick={() => { if (worldPlate) enter(node); else selectOrEnter(node); }}><span className="pin" aria-hidden /><span className="flag">
             {!worldPlate && <small>{fmt(i + 1)}</small>}<span>{node.name}</span>
             {sky && node.kind === "cluster" && <time className="profile-date" dateTime={node.lastAddedOn}>{additionDate(node)}</time>}
            {worldPlate === "strates" && node.kind !== "project" && <small className="summit-count">{countProjects(node.projects)}</small>}
          </span></button>)}
      </div>
      <div className="survey-head">
        <div className="collection"><span className="edition">Atlas des passages{largeEdition && " · Grand fonds"}</span>
          <nav className="crumbs" aria-label="Position dans le catalogue">{mapPath.map((node, i) =>
            <span key={node.id}>{i > 0 && <span aria-hidden> / </span>}{node.name}</span>)}</nav>
        </div>
        <span className="scale">{worldPlate ? <>Monde continu <b data-magnification /></>
          : <><b>{fmt(mapPath.length)}</b> / 04 <span>· {kindNames[here.kind]}</span></>}</span>
      </div>
      {asIndex && <section className="register" ref={bindRegister} aria-label="Exploration textuelle">
        <div className="kicker">{gpu ? "Index du lieu" : "Index du lieu · WebGL 2 indisponible"}</div>
        <h2 tabIndex={-1}>{here === atlas ? "Domaines à explorer" : here.name}</h2>
        {leaf && <p>Passages vers d’autres domaines</p>}
        {indexEntries()}
      </section>}
      {!asIndex && <div className="apparatus">
        {(plate === "sillage" || worldPlate) && <div className="magnifier" aria-label="Grossissement">
          <button aria-label="Éloigner le point de vue" onClick={() => { engine.current?.zoom(190); }}>−</button>
          <span>Distance</span><button aria-label="Rapprocher le point de vue" onClick={() => { engine.current?.zoom(-190); }}>+</button>
          <button title="Pivoter à gauche" aria-label="Pivoter à gauche" onClick={() => { engine.current?.orbit(-28, 0); }}>↶</button>
          <button title="Pivoter à droite" aria-label="Pivoter à droite" onClick={() => { engine.current?.orbit(28, 0); }}>↷</button>
        </div>}
        {plate !== "sillage" && <label className="scale-control">
          {plate === "strates" ? "Coupe" : leaf ? "Torsion" : "Accord"}
          <input type="range" min="0" max="100" step="1" value={Math.round(tool * 100)} onChange={e => { adjust(Number(e.target.value) / 100); }}
            aria-label={plate === "strates" ? "Profondeur de coupe" : leaf ? "Torsion du timbre" : "Position d’accord"} />
          <output>{plate === "strates" || leaf ? `${String(Math.round(tool * 100))} %` : selected ? `${fmt(choices.indexOf(selected) + 1)} / ${fmt(choices.length)}` : "Libre"}</output>
          {cut && <span className="exposed">{cut.exposed} / {marks.length} en coupe</span>}
        </label>}
        <span className="gesture">{worldPlate === "sillage" ? "Molette : approcher · Glisser : orbiter · Maj : déplacer"
          : worldPlate === "strates" ? "Molette : approcher · Glisser : déplacer · Maj : orbiter"
          : plate === "contrepoint" && leaf ? "Glisser pour infléchir le timbre" : instrument.gesture}</span>
      </div>}
    </section>
    <section className="caption" aria-label="Lecture du lieu">
      <div className="title-block"><div className="kicker"><span className="tick" /> {instrument.rubric} <span> / {instrument.number}</span></div>
        <h1>{here === atlas ? instrument.title : here.name}</h1>
      </div>
      <div className="reading" aria-live="polite">
        <div className="kicker">{leaf ? here.parent?.name : selected ? `Repère · ${kindNames[selected.kind]}` : instrument.medium}</div>
        {selected && !leaf && <strong>{selected.name}</strong>}
        <p>{note}</p>
        {largeEdition && !leaf && <p className="density-note">{sky && marks[0]?.kind === "cluster"
          ? "Ouvrez un amas pour nommer ses galaxies. Un clic sur une lumière ouvre d’abord son amas."
          : sky && here.kind === "cluster" ? "Chaque galaxie de cet amas est une famille. Ouvrez-la pour voir ses projets."
          : here === atlas
          ? "10 domaines · 50 familles par domaine · 100 projets par famille."
          : "Survolez ou parcourez les points pour lire leur nom. L’Index donne la liste complète."}</p>}
        {sky && <div className="sky-guide">
          <p>Dernier ajout : <time dateTime={datedPlace.lastAddedOn}>{additionDate(datedPlace)}</time> · date simulée.
            {" "}Ajouts récents : au premier plan de face, à droite de profil.</p>
          {!asIndex && <div role="group" aria-label="Orientation de Sillage">
            <button type="button" title="Voir les distances entre sujets" onClick={() => { orientSky("face"); }}>De face : sujets</button>
            <button type="button" title="Lire les dates du plus ancien au plus récent" onClick={() => { orientSky("profile"); }}>De profil : dates</button>
          </div>}
        </div>}
        {leaf && <div className="methods">{Array.from(here.methods).join(" · ")}</div>}
        <details className="key"><summary>Lire la matière</summary><p>{worldPlate === "strates"
          ? "Avant la coupe, deux sujets qui comptent autant de projets culminent à la même hauteur. Les courbes suivent le relief. Dans un projet ouvert, chaque gravure correspond à une observation."
          : sky && !leaf ? "De face, la distance dans le plan indique la proximité des sujets. Faites pivoter la carte pour lire la profondeur : plus le dernier projet ajouté est récent, plus le lieu est au premier plan dans la vue de face. Les dates sont fictives. Chaque disque compte une famille et grandit avec ses projets ; les filaments indiquent une méthode commune."
          : leaf ? leafKeys[plate] : instrument.legend}</p></details>
      </div>
      <div className="actions">
        {leaf ? <><div className="kicker passage-label">Continuer par méthode</div>
          {choices.map(n => <button key={n.id} className={`crossing${marked === n.id ? " chosen" : ""}`} onClick={() => { enter(n); }}>
            <span>{n.name} ↗</span><small>{shared(here, n).join(", ")}</small></button>)}</>
           : <><span className="kicker">{selected?.kind === "cluster" ? contentsOf(selected, sky) : selected ? countProjects(selected.projects) : worldPlate || largeEdition ? contentsOf(here, sky)
            : `${countProjects(here.projects)} à cette échelle`}</span>
            <button className="enter" onClick={() => { if (selected) enter(selected); else focusChoices(); }}>
               {selected ? worldPlate ? `Ouvrir ${selected.name}` : instrument.enter : "Parcourir les repères"} <span aria-hidden>↗</span></button>
            {cut?.sample && <button className="crossing" onClick={() => { if (cut.sample) go(cut.sample); }}>
              <span>Prélever : {cut.sample.name} ↘</span><small>Entrée exposée par la coupe</small></button>}
            {bridge && <button className="crossing" onClick={() => { go(bridge.node); }}>
              <span>Suivre le fil vers {bridge.node.name} ↗</span><small>{bridge.methods[0]}</small></button>}</>}
      </div>
    </section>
    <footer className="colophon">
      <button disabled={route.steps.length < 2} onClick={back}>← Retour <kbd>Échap</kbd></button>
      <span>{!leaf && `${countProjects(here.projects)} · `}{numberFormat.format(here.observations)} observations / 30 j <b>·</b> Fonds fictif
        {" · "}<a className="edition-link" href={otherEdition}>{largeEdition ? "Voir le fonds de 19 projets" : "Explorer 50 000 projets"}</a>
        {" · "}<a className="edition-link" href={`?continu&fonds=graphe#sillage${here.id === "delta" ? "/oh-hydrophone-delta" : ""}`}>Carte des 500 projets</a></span>
      <button aria-pressed={!motion} onClick={() => { setMotion(!motion); }}>{motion ? "Ⅱ Suspendre" : "▷ Reprendre"} le mouvement</button>
    </footer>
  </main>;
}

const root = document.getElementById("atlas");
if (location.protocol === "file:" && !location.search) {
  location.replace("?continu&fonds=graphe&essai=observatoire&navigation=guidee#sillage/amas-oh-contenants-etude-03");
} else if (root) {
  const app = createRoot(root);
  if (new URLSearchParams(location.search).get("fonds") === "graphe") {
    app.render(<p role="status">Ouverture de la carte des 500 projets…</p>);
    void import("./graph/GraphAtlas").then(({ GraphAtlas }) => { app.render(<GraphAtlas />); })
      .catch(() => { app.render(<p role="alert">Impossible d’ouvrir ce fonds. <a href="?continu#sillage">Revenir à Sillage</a></p>); });
  } else app.render(<Studio />);
}
