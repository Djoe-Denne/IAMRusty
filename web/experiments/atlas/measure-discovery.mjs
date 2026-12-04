/* global WebGL2RenderingContext, document, window, performance, devicePixelRatio, KeyboardEvent -- Playwright serializes the page callbacks into Chromium. */
import { createHash } from "node:crypto";
import { mkdir, readFile, writeFile } from "node:fs/promises";
import { resolve } from "node:path";
import process from "node:process";
import { URL } from "node:url";
import { chromium } from "@playwright/test";

const [entry, directory, mode = "full"] = process.argv.slice(2);
if (!entry || !directory || !["full", "captures"].includes(mode))
  throw new Error("Usage: node experiments/atlas/measure-discovery.mjs http://127.0.0.1:4191/ ../.tmp/sillage-evidence [full|captures]");
const output = resolve(directory);
const layout = JSON.parse(await readFile(new URL("./graph/layout.json", import.meta.url), "utf8"));
const galaxy = layout.positions["oh-velo-quotidien-outil-03"].community;
const cluster = layout.galaxyClusters[galaxy];
const scenes = [{ key: "universe", id: null }, { key: "cluster", id: cluster }, { key: "galaxy-dates", id: galaxy, profile: true }];
const variants = ["a", "b", "c"], viewport = { width: 1440, height: 900 };
const framesPerPhase = 40, launch = { channel: process.env.ATLAS_BENCH_CHANNEL ?? "chrome", args: ["--enable-gpu", "--use-angle=d3d11"] };

function installFrameTiming() {
  const raf = window.requestAnimationFrame.bind(window);
  const methods = ["drawArrays", "drawArraysInstanced", "drawElements", "drawElementsInstanced"];
  const glProto = WebGL2RenderingContext.prototype;
  const pending = [], samples = [];
  let state, first, phase = "startup", system;
  for (const name of methods) {
    const original = glProto[name];
    glProto[name] = function (...args) {
      if (state && this.canvas === document.querySelector(".graph-stage canvas")) {
        state.draws++;
        if (!system) {
          const renderer = this.getExtension("WEBGL_debug_renderer_info");
          system = { gl: this, timer: this.getExtension("EXT_disjoint_timer_query_webgl2"),
            renderer: this.getParameter(renderer?.UNMASKED_RENDERER_WEBGL ?? this.RENDERER) };
        }
        if (state.draws === 1 && system.timer && pending.length < 20) {
          state.query = this.createQuery();
          this.beginQuery(system.timer.TIME_ELAPSED_EXT, state.query);
        }
      }
      return original.apply(this, args);
    };
  }
  function collect() {
    if (!system?.timer) return;
    const { gl, timer } = system;
    const disjoint = gl.getParameter(timer.GPU_DISJOINT_EXT);
    for (let i = pending.length - 1; i >= 0; i--) {
      const { query, sample } = pending[i];
      if (!disjoint && !gl.getQueryParameter(query, gl.QUERY_RESULT_AVAILABLE)) continue;
      if (!disjoint) sample.gpuMs = gl.getQueryParameter(query, gl.QUERY_RESULT) / 1e6;
      gl.deleteQuery(query);
      pending.splice(i, 1);
    }
  }
  window.requestAnimationFrame = callback => raf(time => {
    state = { draws: 0 };
    const start = performance.now();
    try { callback(time); }
    finally {
      const elapsed = performance.now() - start;
      if (state.draws) {
        const sample = { phase, time, cpuMs: elapsed, draws: state.draws };
        if (state.query && system?.timer) {
          system.gl.endQuery(system.timer.TIME_ELAPSED_EXT);
          pending.push({ query: state.query, sample });
        }
        samples.push(sample);
        first ??= performance.now();
      }
      state = undefined;
      collect();
    }
  });
  window.sillageTiming = {
    next: () => new Promise(resolve => raf(time => { collect(); resolve(time); })),
    phase: value => { phase = value; },
    result: () => ({ samples, first, renderer: system?.renderer, timer: Boolean(system?.timer), unresolved: pending.length }),
  };
}

function urlFor(variant, scene) {
  const url = new URL(entry);
  url.search = "?continu&fonds=graphe&essai=sillage&navigation=combinee&toile=" + variant;
  url.hash = scene.id ? `sillage/${scene.id}` : "sillage";
  return url.href;
}

async function stateOf(stage) {
  return stage.evaluate(el => {
    const canvas = el.querySelector("canvas");
    const marks = [...el.querySelectorAll(".graph-mark:not([hidden])")].map(mark => [mark.dataset.mark, mark.style.transform, mark.textContent]);
    return { target: canvas.dataset.target, zoom: canvas.dataset.zoom, marks,
      width: canvas.width, height: canvas.height, dpr: devicePixelRatio };
  });
}

async function drive(page, isProfile) {
  return page.evaluate(async ({ count, isProfile }) => {
    const timing = window.sillageTiming;
    const stage = document.querySelector(".graph-stage");
    const label = isProfile ? "De profil : dates" : "De face : sujets";
    const preset = [...document.querySelectorAll(".graph-tools button")].find(button => button.textContent === label);
    const intervals = { idle: [], samePose: [], movement: [] };
    const trajectory = [];
    const wait = async (label, action) => {
      timing.phase(label);
      let before = await timing.next();
      for (let step = 0; step < count; step++) {
        action(step);
        const time = await timing.next();
        intervals[label].push(time - before);
        before = time;
      }
    };
    await wait("idle", () => {});
    await wait("samePose", () => preset.click());
    const canvas = stage.querySelector("canvas");
    const start = canvas.dataset.target;
    await wait("movement", step => {
      stage.dispatchEvent(new KeyboardEvent("keydown", { key: step % 2 ? "ArrowLeft" : "ArrowRight", bubbles: true }));
      trajectory.push([canvas.dataset.target, canvas.dataset.zoom]);
    });
    timing.phase("settling");
    for (let i = 0; i < 10; i++) await timing.next();
    if (!trajectory.some(([target]) => target !== start)) throw Error("No intermediate camera movement");
    return { ...timing.result(), intervals, start, trajectory, end: canvas.dataset.target };
  }, { count: framesPerPhase, isProfile });
}

async function record(browser, variant, scene, size, cycle, captures) {
  const page = await browser.newPage({ viewport: size, deviceScaleFactor: 1, reducedMotion: "reduce", locale: "fr-FR" });
  const errors = [];
  page.on("pageerror", error => errors.push(error.message));
  page.on("console", message => { if (message.type() === "error") errors.push(message.text()); });
  try {
    await page.addInitScript(installFrameTiming);
    const graph = page.waitForResponse(response => /\/assets\/GraphAtlas-[\w-]+\.js/.test(response.url()));
    await page.goto(urlFor(variant, scene));
    const bundle = await graph;
    const bundleSha = createHash("sha256").update(await bundle.body()).digest("hex");
    await page.waitForFunction(value => document.querySelector(".graph-stage canvas")?.dataset.web === value, variant);
    await page.waitForLoadState("networkidle");
    const preset = scene.profile ? "De profil : dates" : captures ? null : "De face : sujets";
    if (preset) await page.getByRole("button", { name: preset, exact: true }).click();
    await page.evaluate(async () => { await document.fonts.ready; await window.sillageTiming.next(); await window.sillageTiming.next(); });
    const stage = page.locator(".graph-stage");
    const state = await stateOf(stage);
    if (captures) await stage.screenshot({ path: `${output}/${size.width}-${scene.key}-${variant}.png` });
    const measurements = captures ? null : await drive(page, scene.profile);
    if (errors.length) throw Error(`${variant}/${scene.key}: ${errors.join(" | ")}`);
    return { variant, scene: scene.key, cycle, viewport: size, preset, state, measurements,
      asset: new URL(bundle.url()).pathname.split("/").at(-1), bundleSha };
  } finally { await page.context().close(); }
}

function verifyMatch(records, scene, width, cycle) {
  const pair = records.filter(record => record.scene === scene && record.viewport.width === width && record.cycle === cycle);
  if (pair.length !== 3 || new Set(pair.map(x => JSON.stringify(x.state))).size !== 1)
    throw new Error(`Camera, framebuffer or labels differ at ${scene}/${width}/${cycle}`);
  const trajectories = pair.flatMap(x => x.measurements ? [[x.measurements.start, x.measurements.trajectory, x.measurements.end]] : []);
  if (new Set(trajectories.map(x => JSON.stringify(x))).size > 1)
    throw new Error(`Movement diverges at ${scene}/${width}/${cycle}`);
}

await mkdir(output, { recursive: true });
const browser = await chromium.launch(launch);
const records = [];
try {
  for (let cycle = 0; cycle < (mode === "full" ? 3 : 0); cycle++) {
    for (const scene of scenes) {
      for (const offset of [0, 1, 2]) {
        const variant = variants[(cycle + offset) % 3];
        records.push(await record(browser, variant, scene, viewport, cycle, false));
      }
      verifyMatch(records, scene.key, viewport.width, cycle);
    }
  }
  const portrait = { width: 390, height: 844 };
  for (const size of [viewport, portrait]) {
    for (const scene of scenes) {
      for (const variant of variants) records.push(await record(browser, variant, scene, size, -1, true));
      verifyMatch(records, scene.key, size.width, -1);
    }
  }
  await writeFile(`${output}/graphics.json`, JSON.stringify({
    entry, browser: browser.version(), launch, framesPerPhase, records,
  }, null, 2));
  process.stdout.write(`Captured ${records.length} matched states in Chromium ${browser.version()}: ${output}\n`);
} finally { await browser.close(); }
