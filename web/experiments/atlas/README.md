# Atlas des passages

Three instruments for discovering oodhive projects. Each opens on the same four domains. Select **Terre vivante**, enter **Eaux côtières**, then **Hydrophone Delta**. Switch instruments there: each shows a different object made from the same 19 observations. Follow **acoustique passive** to **Partition des marées**. **Retour** retraces the visit, even across domains.

![Three pairs of browser captures: each instrument at collection scale above its rendering of Hydrophone Delta.](./plates.webp)

*Left to right: Sillage, Strates, Contrepoint. Top: the collection; bottom: Hydrophone Delta. All six images are captures of these prototypes.*

## What to try

- **Sillage — orbit and follow.** Drag across the dust clouds, then orbit far enough to see a spiral edge-on. The extent of a cloud follows project count; dust speed follows observations per project. A strand joins groups that share a method. Selecting a group offers a passage along its strongest local connection and names a method in common. At project scale a separate orbit bears one amber grain per observation; it is a tally, not a calendar.
- **Strates — cut and sample.** Select Terre vivante and drag down. A horizontal section removes the summits while leaving the footprint and stratified walls in place. At **70%**, all four summits are cut and **Sols habités** is exposed inside Terre vivante. Take the sample, then return to the same section. Depth traverses the selected group's children in editorial order; it is neither geological time nor project maturity. At a project, the slab becomes a core with one incision per observation around its rim.
- **Contrepoint — tune and isolate.** Sweep vertically from voice to voice. A green edge stitch and a reduction in the other voices make the chosen bundle traceable across intersections. A larger project group carries more threads. At a project the open cloth closes into a loop: five fine threads make one bundle per observation; the method count changes the number of folds. Tuning is visual; no audio is played.

With the scene focused, **← / →** select, **Enter** enters, and **Escape** returns. All three gestures also have focusable controls. The instrument switch keeps the place; returning to a place restores its selection and instrument-specific viewpoint. **Index** offers the same hierarchy and method crossings in text, including when WebGL 2 is unavailable. The system's reduced-motion preference and the pause control suppress ambient movement and camera travel.

## The product question

[Manifesto](../../../docs/functional/projet.md) already supports public project discovery. The question here is whether someone arriving without a project name can find another piece of work through a **reason they can explain**. The map uses a fictional collection of 4 domains, 9 families, 19 projects and 177 published observations over one 30-day window. Names, classifications, methods and counts are fixtures. Links are intersections of named methods, not similarity scores. Up to three projects in other domains are offered at a leaf. Distance, hue and apparent mass are not measures of merit.

**I would take Strates to the next discovery session.** The slab stays recognizable after a cut, and a section can expose a family before the visitor enters a domain. Both the motion and the resulting change of place are legible at rest. Its weakness is that an attractive contour can look meaningful when it is simply a contour. The sample name and the reason for a passage must remain in words. Sillage earns its place when the question is “what connects these projects?”; Contrepoint when the question is “can I pick one voice out of several?”. Neither should be judged by a still alone.

## Visual field notes

- In [Daniel Greenheck's galaxy](https://dgreenheck.github.io/webgpu-galaxy/) and the [three.js galaxy](https://threejs.org/examples/webgpu_tsl_galaxy.html), a bright core reads against an arm seen nearly edge-on. We kept dust lanes and differently inclined disks; after seeing the first render, we lowered the core gain and strengthened the strands. [Kim Albrecht's Cosmic Web](https://cosmicweb.kimalbrecht.com/) made the value of space *between* structures clear. We rejected a globe covered in equal-weight nodes.
- Zooming in [NASA's Eyes](https://eyes.nasa.gov/apps/solar-system/#/home) and watching the guided move in [Codrops' GPU fluids study, figure 15](https://tympanus.net/codrops/2025/01/29/particles-progress-and-perseverance-a-journey-into-webgpu-fluids/) suggested keeping a destination in view during a change of scale. Here, the parent and child are drawn in the same frame around the chosen landmark. The parent view is recoverable on the way out.
- [Domain warping by Inigo Quilez](https://iquilezles.org/articles/warp/) shows the difference between deforming a field and painting noise on top. The [LiDAR fly-through of *Into the Amazon*](https://www.awwwards.com/inspiration/lidar-into-the-amazon) gave a second, non-cosmic reference for reading depth from a profile. Strates uses a cuttable mesh, raking light and continuous bedding on its sides. A brown height map alone failed to communicate what the gesture revealed.
- [teamLab's water-particle work](https://www.teamlab.art/w/waterparticles-transcending/) and the [Chladni simulator](https://jlcash61.github.io/cymatics/) separate individual traces from the form they collectively describe. Contrepoint uses continuous strands with distinct endpoints rather than a particle cloud recoloured for a third time. Once the first render showed the bands losing their identity at a crossing, we added the selected edge stitch.

The references are links for study. No imagery, models, shader source, fonts or recordings from these works are distributed. All rendering code and fixtures are local; the build emits license notices for the bundled dependencies.

## Reproduce

From `web/`, with the repository's Node 26 toolchain:

```shell
npm ci --ignore-scripts
node node_modules/vite/bin/vite.js build experiments/atlas --outDir ../../../.tmp/atlas-site
node node_modules/vite/bin/vite.js preview experiments/atlas --host 127.0.0.1 --port 4188 --strictPort --outDir ../../../.tmp/atlas-site
```

Open [Sillage](http://127.0.0.1:4188/#sillage), [Strates](http://127.0.0.1:4188/#strates) or [Contrepoint](http://127.0.0.1:4188/#contrepoint). A built site can also be served from a subdirectory on any static HTTP server. The experiment has its own HTML, CSP and Vite entry; no production route, account, API, asset server or feature flag is needed. It uses React/TypeScript for navigation and an independent WebGL 2/GLSL renderer for the scene. The CSP disables script-initiated network connections; use a static build for review rather than HMR.

For an offline edition, run `python experiments/atlas/portable.py ../.tmp/atlas-site` from `web/` after building. Open the resulting `atlas.html` directly, or send that one file. It includes all three instruments and the bundled license notices, and authorizes its inline module by its SHA-256 hash.

The portable file was opened using `file://` in an offline Edge context. All three instruments, the three-level descent, the cross-domain passage and return worked with zero HTTP requests or console errors. Separately, losing and restoring the WebGL context at Hydrophone Delta switched to the index and back to the same project.

Checks, separately from `web/`:

```shell
npm run lint
npm run typecheck
node node_modules/typescript-native/bin/tsc --noEmit -p experiments/atlas/tsconfig.json
npm run build
node node_modules/@playwright/test/cli.js test -c experiments/atlas/playwright.config.ts
```

The browser suite uses the experiment build above, starts its own preview on `127.0.0.1:4189`, and writes captures to `.tmp/atlas-browser/` at the repository root. Supply Playwright Chromium or set `ATLAS_BROWSER_CHANNEL=msedge` to use installed Edge. Tests cover the three journeys, browser history, keyboard and reduced motion at 390 × 844, sampling, following a strand, and the same crossing with WebGL disabled. A draw-call probe verifies that both meshes actually draw with distinct camera distances during travel, and that the text index releases the outgoing mesh and builds no intermediate meshes.

The local run used Node 24.11.1 and Windows Edge 158. At 1280 × 800 on an RTX 3090, separate 3.2-second focused samples of Sillage and Contrepoint each returned 460 animation-frame intervals (median 6.9 ms; 95th percentiles 7.1 and 7.0 ms respectively). This measures callback cadence, not GPU frame time or mobile performance. A previous 2558 × 1248 review sample with only two intervals was inconclusive. The portrait captures and keyboard journeys were exercised in a browser; physical touch, screen-reader comprehension and the usefulness of the taxonomy with real researchers remain unverified.
