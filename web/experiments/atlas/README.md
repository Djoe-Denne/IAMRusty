# Atlas des passages

Three instruments for discovering oodhive projects. Each opens on the same four domains. Select **Terre vivante**, enter **Eaux côtières**, then **Hydrophone Delta**. Switch instruments there: each shows a different object made from the same 19 observations. Follow **acoustique passive** to **Partition des marées**. **Retour** retraces the visit, even across domains.

![Three pairs of browser captures: each instrument at collection scale above its rendering of Hydrophone Delta.](./plates.webp)

*Left to right: Sillage, Strates, Contrepoint. Top: the collection; bottom: Hydrophone Delta. All six images are captures of these prototypes.*

## What to try

- **Sillage — orbit and follow.** Drag across the dust clouds, then orbit far enough to see a spiral edge-on. The extent of a cloud follows project count; dust speed follows observations per project. A strand joins groups that share a method. Selecting a group offers a passage along its strongest local connection and names a method in common. At project scale a separate orbit bears one amber grain per observation; it is a tally, not a calendar.
- **Strates — cut and sample.** Select Terre vivante and drag down. A horizontal section removes the summits while leaving the footprint and stratified walls in place. At **70%**, all four summits are cut and **Sols habités** is exposed inside Terre vivante. Take the sample, then return to the same section. Depth traverses the selected group's children in editorial order; it is neither geological time nor project maturity. At a project, the slab becomes a core with one incision per observation around its rim.
- **Contrepoint — tune and isolate.** Sweep vertically from voice to voice. A green edge stitch and a reduction in the other voices make the chosen bundle traceable across intersections. A larger project group carries more threads. At a project the open cloth closes into a loop: five fine threads make one bundle per observation; the method count changes the number of folds. Tuning is visual; no audio is played.

With the scene focused, **← / →** select, **Enter** enters, and **Escape** returns. All three gestures also have focusable controls. The instrument switch keeps the place; returning to a place restores its selection and instrument-specific viewpoint. **Index** offers the same hierarchy and method crossings in text, including when WebGL 2 is unavailable. The system's reduced-motion preference and the pause control suppress ambient movement and camera travel.

## Continuous-world study

Open [Strates](http://127.0.0.1:4190/?continu#strates) or [Sillage](http://127.0.0.1:4190/?continu#sillage). This edition uses the same static build with `?continu`; omit the query for the original compositions. Contrepoint keeps its original loom. No service or account is required.

![Strates and Sillage at Eaux côtières: original sketch, continuous view, intermediate free zoom towards Delta and the canonical Hydrophone Delta view.](./continuous-plates.webp)

*Left to right: the original family view; the same address in the continuous world; four wheel movements towards Hydrophone Delta without changing the address; and the named project framing. These are browser captures of the same fixture.*

In Strates, enter [Eaux côtières](http://127.0.0.1:4190/?continu#strates/terre/eaux), pick an ochre seam, and wheel over it. Drag to pan, Shift-drag to orbit. The horizontal cut is adjustable at any distance; the project tally is engraved in place. In Sillage, orbit **Terre vivante**, follow the inclined disk of **Eaux côtières**, then approach **Hydrophone Delta**. Drag to orbit, Shift-drag to pan. Both instruments support pinch, two-finger pan, continuous wheel input and keyboard zoom (+/−). A named destination moves the camera to its existing position. Back restores the previous visit, including a custom camera and section. Free movement never changes the catalogue URL.

**One edition.** `continuous/world.ts` maps business IDs to immutable spatial addresses. An explicit first-edition layout preserves the composition; additional IDs use deterministic parent-relative placement. Lookup, generation and summation order are independent of catalogue display order. Shared methods describe connections, not parents. React owns visits and text; the WebGL loop owns projection, rendering and label placement. Only the active instrument loads GPU resources. They are reused during navigation and rebuilt after context loss.

**Strates.** One connected sampling grid spans the finite slab. Its vertices crowd smoothly towards the view target as projected size increases. The two sides of the sampling map share a tangent; the outer boundary and its walls remain connected. Every vertex evaluates the same continuous height function (compact data-driven peaks and six progressively finer folds). Normals come from its derivatives, rather than from whichever triangles happen to be visible. Mineral pigments, contour levels, bedding, quartz seams and grain use fixed world coordinates; screen derivatives filter detail below pixel size. This finite specimen does not need independently streamed tiles or a volumetric cave model.

**Sillage.** Method filaments join actual galaxy positions. A cluster's diffuse volume is assembled around its child galaxies; inclined volumetric disks, dark lanes and deterministic GPU grains resolve locally by projected extent. Project systems are placed on those same arms. An unresolved knot, its star and its observation orbit share a centre. Gas, points and orbital lines have their own shaders. Distances are composition units, not astronomical or scientific measurements.

**Changes between editions.** An added observation appends a tally mark without re-spacing the old ones. An added project changes local relief through a compactly supported contribution and can add genuine method connections. Existing anchors remain fixed. These properties are tested on synthetic snapshot changes; there is no live update feed. A very dense future corpus would need placement collision handling. The study does not implement core extraction.

**What was measured.** With camera and ambient time fixed, the browser suite registered a patch of the cut at Eaux côtières and the light of Hydrophone Delta across four framebuffer widths (768, 960, 1216 and 1440 at a fixed 2:1 aspect). Relative to the 960 CSS-pixel view, the largest measured displacement was 0.71 px for the rock and 0.35 px for the star; the deliberately shifted control moved 2 px. A separate GPU check followed 41 locations on one mineral transect through ten fractional magnifications. These are measurements of two identifiable features, not a bound for every pixel of the scene.

## The product question

[Manifesto](../../../docs/functional/projet.md) already supports public project discovery. The question here is whether someone arriving without a project name can find another piece of work through a **reason they can explain**. The map uses a fictional collection of 4 domains, 9 families, 19 projects and 177 published observations over one 30-day window. Names, classifications, methods and counts are fixtures. Links are intersections of named methods, not similarity scores. Up to three projects in other domains are offered at a leaf. Distance, hue and apparent mass are not measures of merit.

In the original Strates sketch, the slab stays recognizable after a cut, and a section can expose a family before the visitor enters a domain. Its weakness is that an attractive contour can look meaningful when it is simply a contour. The sample name and the reason for a passage must remain in words. Sillage asks “what connects these projects?”; Contrepoint asks “can I pick one voice out of several?”. Compare the same journey in each instrument before choosing a direction.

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

Open [Sillage](http://127.0.0.1:4188/#sillage), [Strates](http://127.0.0.1:4188/#strates) or [Contrepoint](http://127.0.0.1:4188/#contrepoint). Add `?continu` before the fragment to use the continuous renderer in a new build. During comparative review the frozen original occupies port 4188; serve the new build on 4190 instead. A built site can also be served from a subdirectory on any static HTTP server. The experiment has its own HTML, CSP and Vite entry; no production route, account, API, asset server or feature flag is needed. It uses React/TypeScript for navigation and an independent WebGL 2/GLSL renderer for the scene. The CSP disables script-initiated network connections; use a static build for review rather than HMR.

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

The browser suite uses the experiment build above, starts its own preview on `127.0.0.1:4189`, and writes captures to `.tmp/atlas-browser/` at the repository root. Supply Playwright Chromium or set `ATLAS_BROWSER_CHANNEL=msedge` to use installed Edge. `journey.spec.ts` exercises the original instruments, their mesh transitions, portrait picking and the text fallback. `continuous.spec.ts` compares rendered pixels, follows a seam and a star through intermediate zooms, interrupts flights, and checks that history, keyboard focus and the chosen Index survive navigation or WebGL loss. `world.spec.ts` separates fixed-catalogue invariance from local additions between editions.

The local runs used Node 24.11.1 and Windows Edge 158. At 1280 × 800 on an RTX 3090, separate 3.2-second focused samples of the original Sillage and Contrepoint each returned 460 animation-frame intervals (median 6.9 ms; 95th percentiles 7.1 and 7.0 ms respectively). A separate continuous-edition run moved the camera towards and away from Delta at Eaux côtières. At the same viewport, the 95th percentile was 7.0 ms in both instruments (461 intervals each). Six cycles through all three instruments and the Index returned Strates to the same three programs, two vertex arrays, three buffers and one texture. These are callback intervals and counts of explicitly created and deleted WebGL objects, not GPU timing or a heap measurement. Physical touch, screen-reader comprehension and the usefulness of the taxonomy with real researchers remain unverified.
