import { useCallback, useEffect, useLayoutEffect, useMemo, useRef, useState, type PointerEvent } from "react";
import { createRoot } from "react-dom/client";
import { atlas, destinations, lineage, shared, type Place } from "./catalogue";
import { plates, plateIds } from "./instruments";
import { Observatory } from "./observatory";
import { useJourney } from "./route";
import { clamp, cutReading, fieldFor } from "./space";
import "./studio.css";

const kindNames = { atlas: "Collection", domain: "Domaine", study: "Famille", project: "Projet" };
const fmt = (n: number) => String(n).padStart(2, "0");
const countProjects = (n: number) => `${String(n)} projet${n === 1 ? "" : "s"}`;
const motionPreference = window.matchMedia("(prefers-reduced-motion: reduce)");
const leafKeys = {
  sillage: "Un éclat ambré sur l’orbite témoin pour chaque observation publiée en trente jours. Leur espacement ne représente pas des dates.",
  strates: "Le terrain est devenu une carotte. Sur sa tranche, une incision correspond à une observation publiée en trente jours.",
  contrepoint: "Les voix se referment en un timbre. Chaque faisceau de cinq fils correspond à une observation ; le nombre de méthodes infléchit la torsion.",
};

function Studio() {
  const { route, outward, go, back, compare } = useJourney();
  const [marked, setMarked] = useState<string | null>(null);
  const [tool, setTool] = useState(0);
  const [motion, setMotion] = useState(!motionPreference.matches);
  const [gpu, setGpu] = useState(true);
  const [index, setIndex] = useState(false);
  const [revision, setRevision] = useState(0);
  const canvas = useRef<HTMLCanvasElement>(null), layer = useRef<HTMLDivElement>(null);
  const stage = useRef<HTMLElement>(null);
  const engine = useRef<Observatory | null>(null);
  const previous = useRef(route), memory = useRef(new Map<string, string>());
  const pointer = useRef<{ id: number; x: number; y: number; lastX: number; lastY: number; startTool: number; dragged: boolean } | null>(null);
  const here = route.steps.at(-1) ?? atlas;
  const plate = route.plate, instrument = plates[plate], leaf = here.kind === "project";
  const field = useMemo(() => fieldFor(here, plate), [here, plate]);
  const choices = useMemo(() => destinations(here), [here]);
  const selected = choices.find(node => node.id === marked);
  const asIndex = index || !gpu;
  const cut = !asIndex && plate === "strates" && !leaf ? cutReading(field, tool, selected) : null;
  const bridge = plate === "sillage" && selected && !leaf ? choices.filter(node => node !== selected)
    .map(node => ({ node, methods: shared(node, selected) })).filter(pair => pair.methods.length > 0)
    .sort((a, b) => b.methods.length - a.methods.length)[0] : undefined;

  useEffect(() => {
    const preference = () => { setMotion(!motionPreference.matches); };
    motionPreference.addEventListener("change", preference);
    return () => { motionPreference.removeEventListener("change", preference); };
  }, []);

  const failGraphics = useCallback((error: unknown) => {
    console.warn("Atlas : index textuel actif.", error instanceof Error ? error.message : "Contexte perdu.");
    engine.current?.dispose();
    engine.current = null;
    setGpu(false);
  }, []);
  useLayoutEffect(() => {
    const surface = canvas.current;
    if (!surface) return;
    try { engine.current = new Observatory(surface); setGpu(true); }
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
  }, [revision, failGraphics]);
  useLayoutEffect(() => {
    engine.current?.configure(!asIndex, motion);
  }, [asIndex, motion, revision]);
  useLayoutEffect(() => {
    const old = previous.current;
    const changed = old.steps.at(-1) !== here;
    const nextMark = memory.current.get(here.id) ?? null;
    setMarked(nextMark);
    try {
      if (!asIndex && layer.current && engine.current) {
        engine.current.mount(field, outward.current, layer.current, changed);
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
    if (changed) stage.current?.focus({ preventScroll: true });
  }, [asIndex, field, here, route, revision, failGraphics, outward, choices, leaf, plate]);
  function mark(node: Place) {
    memory.current.set(here.id, node.id);
    setMarked(node.id);
    if (!asIndex) engine.current?.select(node.id);
    if (plate === "contrepoint" && !leaf) {
      const position = choices.indexOf(node) / Math.max(1, choices.length - 1);
      if (!asIndex) engine.current?.setTool(position);
      setTool(position);
    }
  }
  function enter(node: Place) {
    mark(node);
    go(node);
  }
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
    if (!surface || plate !== "sillage" || asIndex) return;
    const wheel = (event: WheelEvent) => {
      if (event.ctrlKey) return;
      event.preventDefault(); engine.current?.zoom(event.deltaY);
    };
    surface.addEventListener("wheel", wheel, { passive: false });
    return () => { surface.removeEventListener("wheel", wheel); };
  }, [plate, asIndex]);

  const mapPath = lineage(here);
  const note = leaf ? here.note : (selected?.note ?? (here === atlas ? instrument.sentence : here.note));
  function focusChoices() {
    const selector = asIndex ? ".index-entries button" : "button[data-mark]";
    const buttons = stage.current?.querySelectorAll<HTMLButtonElement>(selector);
    const first = buttons && Array.from(buttons).find(button => getComputedStyle(button).visibility === "visible");
    (first ?? stage.current)?.focus();
  }
  function indexEntries() {
    return <ol className="index-entries">{choices.map((node, i) => <li key={node.id}>
      <button onClick={() => { enter(node); }}>
        <span className="folio">{fmt(i + 1)}</span><span>{node.name}<small>{leaf ? `En commun : ${shared(here, node).join(", ")}` : `${kindNames[node.kind]} · ${countProjects(node.projects)}`}</small></span><i aria-hidden>↗</i>
      </button></li>)}</ol>;
  }
  return <main className="studio" data-plate={plate} data-mode={asIndex ? "index" : "scene"}
    onKeyDown={event => {
      if (event.key === "Escape" && route.steps.length > 1) { event.preventDefault(); back(); }
    }}>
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
        if (event.target !== stage.current) return;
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
      <span className="sr-only" id="atlas-keys">Flèches gauche et droite : choisir un repère. Entrée : le rejoindre. Échap : revenir au lieu précédent.</span>
      <canvas ref={canvas} aria-hidden="true" onPointerDown={pointerDown} onPointerMove={pointerMove} onPointerUp={pointerUp}
        onLostPointerCapture={() => { pointer.current = null; }} onPointerCancel={() => { pointer.current = null; }} />
      <div className="marks" ref={layer} aria-label="Repères dans la scène" hidden={asIndex}>
        {!leaf && field.anchors.map((a, i) => <button key={`${plate}/${here.id}/${a.node.id}`} data-mark={a.node.id}
          className={`mark${marked === a.node.id ? " chosen" : ""}`} aria-pressed={marked === a.node.id}
          aria-label={`${fmt(i + 1)} ${a.node.name}`}
          onClick={() => { selectOrEnter(a.node); }}><span className="pin" aria-hidden /><span className="flag">
            <small>{fmt(i + 1)}</small><span>{a.node.name}</span></span></button>)}
      </div>
      <div className="survey-head">
        <div className="collection"><span className="edition">Atlas des passages</span>
          <nav className="crumbs" aria-label="Position dans le catalogue">{mapPath.map((node, i) =>
            <span key={node.id}>{i > 0 && <span aria-hidden> / </span>}{node.name}</span>)}</nav>
        </div>
        <span className="scale"><b>{fmt(mapPath.length)}</b> / 04 <span>· {kindNames[here.kind]}</span></span>
      </div>
      {asIndex && <section className="register" aria-label="Exploration textuelle">
        <div className="kicker">{gpu ? "Index du lieu" : "Index du lieu · WebGL 2 indisponible"}</div>
        <h2>{here === atlas ? "Domaines à explorer" : here.name}</h2>
        {leaf && <p>Passages vers d’autres domaines</p>}
        {indexEntries()}
      </section>}
      {!asIndex && <div className="apparatus">
        {plate === "sillage" ? <div className="magnifier" aria-label="Grossissement">
          <button aria-label="Éloigner le point de vue" onClick={() => { engine.current?.zoom(190); }}>−</button>
          <span>Distance</span><button aria-label="Rapprocher le point de vue" onClick={() => { engine.current?.zoom(-190); }}>+</button>
          <button title="Pivoter à gauche" aria-label="Pivoter à gauche" onClick={() => { engine.current?.orbit(-28, 0); }}>↶</button>
          <button title="Pivoter à droite" aria-label="Pivoter à droite" onClick={() => { engine.current?.orbit(28, 0); }}>↷</button>
        </div> : <label className="scale-control">
          {plate === "strates" ? "Coupe" : leaf ? "Torsion" : "Accord"}
          <input type="range" min="0" max="100" step="1" value={Math.round(tool * 100)} onChange={e => { adjust(Number(e.target.value) / 100); }}
            aria-label={plate === "strates" ? "Profondeur de coupe" : leaf ? "Torsion du timbre" : "Position d’accord"} />
          <output>{plate === "strates" || leaf ? `${String(Math.round(tool * 100))} %` : selected ? `${fmt(choices.indexOf(selected) + 1)} / ${fmt(choices.length)}` : "Libre"}</output>
          {cut && <span className="exposed">{cut.exposed} / {field.anchors.length} en coupe</span>}
        </label>}
        <span className="gesture">{plate === "contrepoint" && leaf ? "Glisser pour infléchir le timbre" : instrument.gesture}</span>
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
        {leaf && <div className="methods">{Array.from(here.methods).join(" · ")}</div>}
        <details className="key"><summary>Lire la matière</summary><p>{leaf ? leafKeys[plate] : instrument.legend}</p></details>
      </div>
      <div className="actions">
        {leaf ? <><div className="kicker passage-label">Continuer par méthode</div>
          {choices.map(n => <button key={n.id} className={`crossing${marked === n.id ? " chosen" : ""}`} onClick={() => { enter(n); }}>
            <span>{n.name} ↗</span><small>{shared(here, n).join(", ")}</small></button>)}</>
          : <><span className="kicker">{selected ? countProjects(selected.projects) : `${countProjects(here.projects)} à cette échelle`}</span>
            <button className="enter" onClick={() => { if (selected) enter(selected); else focusChoices(); }}>
              {selected ? instrument.enter : "Parcourir les repères"} <span aria-hidden>↗</span></button>
            {cut?.sample && <button className="crossing" onClick={() => { if (cut.sample) go(cut.sample); }}>
              <span>Prélever : {cut.sample.name} ↘</span><small>Entrée exposée par la coupe</small></button>}
            {bridge && <button className="crossing" onClick={() => { go(bridge.node); }}>
              <span>Suivre le fil vers {bridge.node.name} ↗</span><small>{bridge.methods[0]}</small></button>}</>}
      </div>
    </section>
    <footer className="colophon">
      <button disabled={route.steps.length < 2} onClick={back}>← Retour <kbd>Échap</kbd></button>
      <span>{!leaf && `${countProjects(here.projects)} · `}{here.observations} observations / 30 j <b>·</b> Fonds fictif</span>
      <button aria-pressed={!motion} onClick={() => { setMotion(!motion); }}>{motion ? "Ⅱ Suspendre" : "▷ Reprendre"} le mouvement</button>
    </footer>
  </main>;
}

const root = document.getElementById("atlas");
if (root) createRoot(root).render(<Studio />);
