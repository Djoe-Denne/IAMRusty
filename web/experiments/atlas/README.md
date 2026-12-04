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

![The same descent in Sillage and Strates: four named domains at Atlas, three families in Terre vivante, three projects in Eaux côtières and the observation marks at Hydrophone Delta.](./continuous-plates.webp)

*Read down either column. Both instruments use the same catalogue. A click opens the point or terrain marker; the wheel changes the view without opening a place. Compare the [original Sillage](http://127.0.0.1:4190/#sillage) and [original Strates](http://127.0.0.1:4190/#strates) on the same journey.*

At Atlas, **Sillage** shows four named galaxy clusters. Count the three galaxies in *Terre vivante*; click any of them to [open that domain](http://127.0.0.1:4190/?continu#sillage/terre) and read the family names. Compare the disks of *Eaux côtières* (three projects), *Sols habités* (two) and *Canopées* (one). Opening [Eaux côtières](http://127.0.0.1:4190/?continu#sillage/terre/eaux) reveals its three project stars; only an opened project shows its observation orbit. Drag to orbit, Shift-drag to pan.

On **Strates**, compare the heights above the base of the uncut slab: *Terre vivante* has six projects, *Systèmes ouverts* five, and the two other domains four each. Each named summit gives its project count, so a peak on the near slope can be compared with one farther away. Open a domain to compare its families. Drag to pan, wheel over a vein, or lower the horizontal cut to expose the inside. A deep cut can level the tops of otherwise unequal summits.

Both instruments support pinch, two-finger pan, continuous wheel input and keyboard zoom (+/−). At collection scale, try 1×, 2×, 4× and 8×: these are checkpoints on the same journey, not entrances. Clicking a point or its name, pressing Enter on a selection or choosing an Index entry moves the camera to that place. Names leave space around every visible point; a fine line connects each name to its point in crowded views. Panning, orbiting, zooming and highlighting with the arrows never open the next level. Back restores the previous visit, including its set of children, custom camera and section.

**One edition.** `continuous/world.ts` maps catalogue IDs to spatial addresses. The two instruments use different coordinates: Strates lays out stable survey stations; Sillage arranges related subjects together and gives project additions a depth. Neither layout uses observations as a popularity score. React owns visits and text; WebGL owns projection, rendering and label placement. Only the active instrument loads GPU resources. They are reused during navigation and rebuilt after context loss.

**Strates.** Each domain or family has a summit height on a logarithmic project-count scale. Equal counts reach the same elevation in that edition, even on different parts of the slab. The CPU and GPU interpolate those same measured heights, with six finer folds between sites. The connected sampling mesh becomes finer around the camera target. Normals come from the surface derivatives. Mineral pigments, contours, quartz seams and grain use fixed world coordinates.

**Sillage: subjects and dates.** In **De face : sujets**, look for neighbours by theme: *Mobilités douces* is closer to *Territoires habités* than *Systèmes ouverts* is. The map uses an offline editorial classification: domains have thematic positions, families share subject neighbourhoods, and projects are placed by research role and field setting. The face-on projection is orthographic: a change in date alone cannot move a marker sideways or change the distance between two subjects.

**De profil : dates** turns the same sky sideways. Newer additions are to the right in profile and nearer the viewer when seen face-on. A project has an addition day; a family, cluster or domain takes the most recent addition among its projects. The visit and the Index also give the date in words. Dates are simulated catalogue metadata, not dates of observations or page visits. Orbiting freely changes the angle, never the active level.

Each family has one galaxy whose disk grows with its actual project count. Method-sharing families can be connected by filaments; closeness alone does not assert a method link. Dust and decorative grains carry no counts. Entering a family reveals its project stars. Each star and its observation orbit share a centre.

**Changes between editions.** An added observation appends a tally mark without resizing the galaxy or raising the rock. An added project grows its family’s disk, raises the family and domain terrain, and can add shared-method connections. Thematic addresses and existing project links stay in place. A later addition updates the dates of the groups that contain it. These properties are checked on catalogue snapshots; there is no live update feed.

**Registration baseline before the semantic layout (`index-CfW1wYLK.js`).** With camera and ambient time fixed, the browser suite registered a patch of the cut at Eaux côtières and the light of Hydrophone Delta across four framebuffer widths (768, 960, 1216 and 1440 at a fixed 2:1 aspect). Relative to the 960 CSS-pixel view, the largest measured displacement was 0.79 px for the rock and 0.35 px for the star; the deliberately shifted control moved 2 px. These are measurements of two identifiable features, not a bound for every pixel of the scene. A separate GPU check followed two intersecting mineral transects through ten fractional magnifications, sampling 41 locations per line. The largest 90th-percentile colour change on either line was 0.059 on a 0–1 channel scale (rounded up).

At collection scale, a separate check tracked all nine galaxy cores at those four framebuffer widths. Within disjoint apertures around the permanent family addresses, the largest displacement of the light centroid was 0.16 reference CSS px. This measures the new cluster rendering with the domains still closed.

At widths of 320, 360, 390 and 1280 CSS pixels, every expected point and name was unobstructed in the default views of the collection, its four domains, its nine families and Delta (120 views across the two instruments). The portrait tests separately clicked each of the four domain points and names, checked the destination and returned. Emulated touch at 360 × 740 also verified a drag starting on a project name followed immediately by a tap on that name.

## Oud Hive: the 500-project semantic graph

[Compare the local Sillage discovery prototype](./sillage-discovery.md): guided versus combined navigation, personal views, and matched A/B/C backgrounds.

[Open the graph in Sillage](http://127.0.0.1:4190/?continu&fonds=graphe#sillage) or [go straight to Hydrophone Delta](http://127.0.0.1:4190/?continu&fonds=graphe#sillage/oh-hydrophone-delta). This edition uses the [supplied French dataset](./graph/oud-hive-atlas-500-projets.json): 500 fictional projects, 10 categories, 51 editorial families and seven deliverable types. Of its 2,641 undirected semantic links, 545 cross categories. *Hydrophone Delta* belongs to *Terre vivante* and *Eaux côtières*; its deliverable type is *Observatoire*.

The map has five scales: **universe → 3 groups of galaxy clusters → 6 clusters → 16 galaxies → 500 star systems**. The three warmest intersections belong to the three groups. Violet filaments and dark voids describe the surrounding dust; they do not trace links between projects. Open a group to find its clusters, a cluster to see its spiral galaxies, and a galaxy to find its projects. Wheel, pan and orbit change the view without adding a visit. The breadcrumb and the Index follow the same hierarchy, including without WebGL.

![Before and after at the same overview camera: 16 galaxy disks in the previous edition; warm group intersections in the cosmic web below.](./graph/sillage-universe.webp)

Zoom into [Eaux côtières · Sons comparables](http://127.0.0.1:4190/?continu&fonds=graphe#sillage/amas-oh-acoustique-ouverte-etude-02). Its 37 projects have addresses; the million points of light in its spiral do not. Click a project star to enter its system at **32×**. The map gives way to a textured photosphere, a luminous corona and three orbital paths in the plane of the parent galaxy. The star’s diameter is 29% of the shorter side of the canvas at entry, even for a project with no activity stars. The orbits illustrate the system; the catalogue supplies no planets or observation tallies.

**Vue du système** shows the orbits at an oblique angle; **Plan des orbites** looks straight down on them. Drag with one finger or use the arrow keys to turn around the star. Zooming out stays in the system. **Retour**, beside the view controls, restores the galaxy camera you left. From a bookmark, it takes you to the parent galaxy. A short approach starts at the activated star; a direct link or a reduced-motion preference opens the settled view immediately. The system uses its own WebGL pass. A direct project link does not initialize the map’s galaxy shaders or bloom.

![Hydrophone Delta in a 390 px-wide viewport: the previous project marker in its galaxy, the new close-up with three inclined orbits, and the same system seen face-on.](./graph/sillage-stellar-system.webp)

Each resolved galaxy draws **50,000 decorative stars per project, up to 1,000,000**. The [nine-project galaxy](http://127.0.0.1:4190/?continu&fonds=graphe#sillage/amas-oh-dunes-jeu-de-donnees-02) has 450,000; fourteen of the sixteen galaxies reach the ceiling. At equal scale, inclination and framing, surface brightness still increases with membership: the exposure multiplier is `log2(1 + projects / 20)`. Distant galaxies use fewer samples to represent the same light. Neither the particles nor the dust clouds add targets to the map or entries to the Index.

![Matched views before and after the shader change: the 9- and 43-project galaxies seen obliquely, and the 42-project Fonds lisibles galaxy seen edge-on.](./graph/sillage-galaxy-light.webp)

[Earlier comparison of the close views in the 19- and 500-project editions.](./graph/sillage-close-views.webp)

In a galaxy, each project marker is tinted by category. The activity star count influences its light on a logarithmic scale capped at 256. Deliverable types remain text in the Index and records. A faint split halo marks an available system. Hovering the star or focusing its native button brightens the halo and identifies the project. A single tap opens it. Crowded stars share the space without requiring all their names to be permanently visible.

![Equal crops of the Rade de Brest system before the change, at rest, under the pointer and with keyboard focus.](./graph/sillage-star-states.webp)

Searching for *Hydrophone Delta* opens its [published position](./graph/layout.json) and its nine weighted neighbours. The Index can also open a region's child list directly. Return restores the previous visit and camera.

**How the map is built.** [Weighted Leiden](https://arxiv.org/abs/1810.08473) optimizes modularity on the supplied `semanticEdges` at resolution 1. Inter-community weights are summed and the aggregate graph is positioned with [ForceAtlas2 in LinLog mode](https://doi.org/10.1371/journal.pone.0098679). Each project starts at its community centre with a small ID-derived offset. Weighted LinLog then refines the graph, which is fitted once using the same scale on both axes. These 16 published communities of 9–43 projects are the galaxies. Within each of their three existing groups, a further weighted Leiden pass on the galaxy graph identifies the six clusters. The new partition moves no project. Each group or cluster is centred on the mean of its galaxy centres, one vote per galaxy. Names come from member metadata; categories, editorial families and the eight activity counts do not assign membership.

**Depth of groups and clusters.** The default camera shows the universe, groups and clusters at an oblique angle. Try **De profil : dates** in the [group with three clusters](http://127.0.0.1:4190/?continu&fonds=graphe#sillage/groupe-amas-oh-acoustique-ouverte-etude-02): the three concentrations separate in depth. Open an [individual cluster](http://127.0.0.1:4190/?continu&fonds=graphe#sillage/archipel-amas-oh-acces-soins-etude-03) to see the different inclinations of its galaxies. **De face : sujets** always restores the published XY map.

![Before and after at matched camera angles and zoom: the three groups separate in profile, sibling clusters occupy different depths, and the same face-on topic map shows individually inclined galaxies.](./graph/sillage-spatial-depth.webp)

In the 1440 × 513 profile views above, the three group centres span 328 CSS px horizontally at 1× (previously 10 px). The three clusters in *Terre vivante · Sciences ouvertes* span 369 px at 2× (previously 23 px).

**Choosing the next stop.** A group opens at 2× and a cluster at 3.7×. The entry view keeps the familiar oblique angle if the children already fit. Otherwise it chooses an angle that brings the whole set into view and leaves room between neighbours. For cluster knots the target is a quarter of the viewport’s shorter side between centres; for neighbouring galaxies it is one average disk diameter of open sky between rims. Opening a galaxy restores its full reading scale. Panning, orbiting or choosing a face or profile view does not trigger an automatic reframe.

![Before and after at a 390 px-wide viewport: the three clusters of Terre vivante retain their spread; previously crowded galaxies separate in Correspondances fiables; both Lisières sèches galaxies are now visible with their names.](./graph/sillage-navigation-scale.webp)

In these untouched 390 px-wide views, sibling cluster centres are 145–274 CSS px apart and galaxy centres 144–286 px apart. In [Lisières sèches · Nuits mesurées](http://127.0.0.1:4190/?continu&fonds=graphe#sillage/archipel-amas-oh-capteurs-citoyens-jeu-de-donnees-02), the two galaxies that previously sat outside the portrait map are now 231 px apart and both can be opened without moving the map.

The three groups contain 4, 5 and 7 galaxies. Each galaxy is dated by its median project creation time; a cluster or group takes the median of its galaxy dates, one vote per galaxy. Even counts use the midpoint of the two middle times. Each set of siblings gets its own depth range: group centres spread up to 0.88 map units from the median, clusters up to 0.52 from their group, and galaxies up to 0.26 from their cluster. Square-root spacing makes closely dated siblings easier to distinguish; equal dates still coincide in depth. These distances show date order, not elapsed years.

**Inside an inclined galaxy.** Each galaxy ID fixes a bearing and a tilt in space. Its arms, gas, project systems and the orbital paths inside a system share that plane. With a galaxy open, **De profil : dates** looks along its disk. Later projects lie to the right. From 2× to 6× the dates unfold using one scale for all members, bounded by the local thickness at each project's position on the warped disk. A side view gives priority to the selected galaxy's systems; the published XY addresses and the chronology of the other editions are unchanged.

The graph ports the two-arm particle distribution, blue-to-amber density colours, circular stars and textured clouds from [Daniel Greenheck's WebGPU Galaxy](https://github.com/dgreenheck/webgpu-galaxy/tree/abe17570b5ec6640a10e49f462c64309a7fca7c2) to WebGL2. Spiral phase is held at one instant and bloom applies only to galactic light. No WebGPU device or network connection is required. The wider universe uses a separate, embedded [dust material](./graph/cosmic-dust.webp); regenerate it offline with `python graph/bake_web.py`, NumPy 2.2.2 and Pillow 11.2.1.

Visible map buttons stay readable as galaxy light and surrounding markers recede. On narrow screens, long project labels prioritise the site and deliverable, with a topic word when needed to disambiguate. Their accessible names and Index entries retain the full titles.

**Reproduce or extend.** From this directory, in a Python environment with `graph/requirements-layout.txt` installed:

```shell
python graph/generer-atlas-oud-hive.py --check graph/oud-hive-atlas-500-projets.json
python graph/build_layout.py --rebuild -o layout-rebuilt.json
python graph/test_layout.py
python graph/build_layout.py new-edition.json --previous graph/layout.json -o new-layout.json
```

The first command validates and reproduces the source byte for byte. The full layout sorts IDs and undirected edges and seeds both algorithms. On insertion, published XY addresses and group membership remain fixed; local median dates may change to reflect new children. A new project starts at the weighted barycentre of its placed neighbours with a small ID-based offset. Twelve local steps apply logarithmic attraction and short-range repulsion against direct neighbours, confining the new point to a small radius around its starting barycentre. Unplaced chains grow out from the existing map in deterministic waves. A deliberate global re-layout is a new edition. Python and the layout libraries are only needed to publish positions and groups; the browser reads them locally. The standard hosted edition loads the graph module on demand, and the portable `atlas.html` includes it for `file://` use.

**Registration check (`GraphAtlas-DPDDWDuJ.js` and `GraphAtlas-t9FzUbhk.js`).** In Edge at DPR 1, Hydrophone Delta's selected light stayed within 0.665 CSS px of its saved target, including overlapping neighbours. The maximum measured drift at a fixed zoom was 0.665 CSS px. Both measurements use the actual framebuffer at 1×, 2×, 4× and 8× and canvas widths of 768, 960, 1216 and 1440, returning to the starting size each time. The 19-, 500- and 50,000-project catalogues and the three original sketches ran from the same standalone HTML file with networking disabled, zero HTTP requests and zero console errors.

With the Greenheck shaders (`GraphAtlas-CYEAKaNb.js`), the 43-project galaxy produced **25.2% more stellar light** than the 26-project galaxy at the same camera, radius and spiral phase. The comparison sums the brightness of the final pixels after bloom, excluding dust clouds and project markers; both draws submitted one million stars. Across the 16 galaxies, 1,500 profile measurements found no date inversions and less than 0.001 CSS px of overflow. Hydrophone Delta's maximum fixed-zoom drift was 0.647 CSS px.

Before the disks were inclined, limiting chronology to the stellar slice reduced the 42-project spread in *Fonds lisibles · Démarches accompagnées* from 733.8 to 39.8 CSS px in profile at 6× (1440 × 513). All 42 face-on centres stayed at the same pixels.

The previous selection-ring build (`GraphAtlas-Cw7l2ZxB.js`) measured 0.018 CSS px of maximum offset and 0.010 CSS px of drift in the same four zooms. In the new edition the close-view measurement follows the stellar core itself.

## Large fictional catalogue

Open [Sillage with 50,000 projects](http://127.0.0.1:4190/?continu&fonds=grand#sillage) or [Strates with 50,000 projects](http://127.0.0.1:4190/?continu&fonds=grand#strates). Each of the **10 domains** contains **50 families**; each of the **500 families** contains **100 projects**. The original 19 projects are included in those totals. The footer switches between catalogues; it keeps the current place when that place exists in both.

![Sillage and Strates side by side, showing ten domains, the fifty families of Terre vivante, and the hundred projects of Eaux côtières.](./large-catalogue.webp)

*Earlier comparison plate, before the intermediate cluster visit. The current Mobilités journey is linked below.*

Try [Mobilités douces in Sillage](http://127.0.0.1:4190/?continu&fonds=grand#sillage/mobilites). Its 50 galaxies form **four named clusters**: [Passages et franchissements](http://127.0.0.1:4190/?continu&fonds=grand#sillage/mobilites/mobilites-amas-1) (10 families), *Haltes et correspondances* (15), *Chemins et itinéraires* (15) and *Terrains et voies* (10). A click on a light here opens its cluster; only then do the family names appear. Open a galaxy for its 100 projects. The breadcrumb and the Index follow the same path. A cluster has its own link, while existing family and project links reconstruct their cluster on entry. Switching instruments from a cluster opens its domain in Strates; switching straight back recalls the cluster.

Compare [the 100 stations at Eaux côtières in Strates](http://127.0.0.1:4190/?continu&fonds=grand#strates/terre/eaux), or open [project 100 of family 50 in the tenth domain](http://127.0.0.1:4190/?continu&fonds=grand#sillage/lumieres/lumieres-f50/lumieres-f50-p100). At a crowded scale, the scene shows points and as many names as it can place clearly. Hover or focus a point to read its name; open the Index for the full list of that place’s children. The wheel changes the view without opening a branch.

The large edition expands the authored catalogue on the device from fixed French vocabulary and numbered seats in `large-catalogue.ts`. Projects occupy survey stations on terrain formed by 10 domains and 500 families. Every domain has exactly 5,000 projects, so their uncut summits are equally high. Use the small edition to see unequal populations. The same opt-in query works on the self-contained `atlas.html`.

**Dense-field baseline (`index-CfW1wYLK.js`).** Across 40 browser views at widths of 320, 360, 390 and 1280 CSS pixels, all 2,480 expected point centres and all persistently drawn names were unobstructed. A family of 100 displayed between one and twelve names at rest in these views. In a crowded field, a name is placed only if its line can reach its own point without crossing another marker or name. Hover or focus highlights that endpoint; the Index lists every project. At 320 CSS pixels its heading stayed below the wrapped breadcrumb, including with doubled text size. The fixed-camera registration check measured a maximum drift of 0.75 CSS px on the cut and 0.35 CSS px on the star. The last project in the last family was also reachable from the single-file edition with networking disabled.

At the root, that build drew 500 family lights and 629 connections between families that share a method, nine of them between domains. Opening Hydrophone Delta directly and returning to it three times from Strates built no overview network. Going back to the root built the network once; panning reused it.

On Windows with Edge 158 and an RTX 3090, the median time from clicking Sillage at Delta to its first render callback fell from 19.2 ms to 11.4 ms across six warm switches per build (`index-B8_v47uj.js` and `index-CfW1wYLK.js`). At 390 × 844 in the 100-project Eaux view, 64 input events over 3.2 seconds gave a 95th-percentile callback CPU time of 1.1 ms for pan and 1.2 ms for zoom. The 95th-percentile animation-frame interval was 8.1 ms. These measurements cover a desktop browser at a portrait viewport; physical mobile performance and GPU presentation time were not measured.

## The product question

[Manifesto](../../../docs/functional/projet.md) already supports public project discovery. The question here is whether someone arriving without a project name can find another piece of work through a **reason they can explain**. The map uses a fictional collection of 4 domains, 9 families, 19 projects and 177 published observations over one 30-day window. Names, classifications, methods and counts are fixtures. Links are intersections of named methods, not similarity scores. Up to three projects in other domains are offered at a leaf. Distance, hue and apparent mass are not measures of merit.

In the original Strates sketch, the slab stays recognizable after a cut, and a section can expose a family before the visitor enters a domain. Its weakness is that an attractive contour can look meaningful when it is simply a contour. The sample name and the reason for a passage must remain in words. Sillage asks “what connects these projects?”; Contrepoint asks “can I pick one voice out of several?”. Compare the same journey in each instrument before choosing a direction.

## Visual field notes

- In [Daniel Greenheck's galaxy](https://dgreenheck.github.io/webgpu-galaxy/) and the [three.js galaxy](https://threejs.org/examples/webgpu_tsl_galaxy.html), a bright core reads against an arm seen nearly edge-on. We kept dust lanes and differently inclined disks; after seeing the first render, we lowered the core gain and strengthened the strands. [Kim Albrecht's Cosmic Web](https://cosmicweb.kimalbrecht.com/) made the value of space *between* structures clear. We rejected a globe covered in equal-weight nodes.
- Zooming in [NASA's Eyes](https://eyes.nasa.gov/apps/solar-system/#/home) and watching the guided move in [Codrops' GPU fluids study, figure 15](https://tympanus.net/codrops/2025/01/29/particles-progress-and-perseverance-a-journey-into-webgpu-fluids/) suggested keeping a destination in view during a change of scale. Here, the parent and child are drawn in the same frame around the chosen landmark. The parent view is recoverable on the way out.
- [Domain warping by Inigo Quilez](https://iquilezles.org/articles/warp/) shows the difference between deforming a field and painting noise on top. The [LiDAR fly-through of *Into the Amazon*](https://www.awwwards.com/inspiration/lidar-into-the-amazon) gave a second, non-cosmic reference for reading depth from a profile. Strates uses a cuttable mesh, raking light and continuous bedding on its sides. A brown height map alone failed to communicate what the gesture revealed.
- [teamLab's water-particle work](https://www.teamlab.art/w/waterparticles-transcending/) and the [Chladni simulator](https://jlcash61.github.io/cymatics/) separate individual traces from the form they collectively describe. Contrepoint uses continuous strands with distinct endpoints rather than a particle cloud recoloured for a third time. Once the first render showed the bands losing their identity at a crossing, we added the selected edge stitch.

The 500-project edition distributes a local adaptation of Greenheck's particle shaders and his cloud sprite under the [MIT license](./public/greenheck-license.txt). The hosted edition links the notice and the single-file edition embeds it alongside the dependency notices. The other visual references are links for study.

## Reproduce

From `web/`, with the repository's Node 26 toolchain:

```shell
npm ci --ignore-scripts
node node_modules/vite/bin/vite.js build experiments/atlas --outDir ../../../.tmp/atlas-site
node node_modules/vite/bin/vite.js preview experiments/atlas --host 127.0.0.1 --port 4188 --strictPort --outDir ../../../.tmp/atlas-site
```

Open [Sillage](http://127.0.0.1:4188/#sillage), [Strates](http://127.0.0.1:4188/#strates) or [Contrepoint](http://127.0.0.1:4188/#contrepoint). Add `?continu` before the fragment to use the continuous renderer in a new build. During comparative review the frozen original occupies port 4188; serve the new build on 4190 instead. A built site can also be served from a subdirectory on any static HTTP server. The experiment has its own HTML, CSP and Vite entry; no production route, account, API, asset server or feature flag is needed. It uses React/TypeScript for navigation and an independent WebGL 2/GLSL renderer for the scene. The CSP disables script-initiated network connections; use a static build for review rather than HMR.

For an offline edition, run `python experiments/atlas/portable.py ../.tmp/atlas-site` from `web/` after building. Open the resulting `atlas.html` directly, or send that one file. It includes all three instruments and the bundled license notices, and authorizes its inline module by its SHA-256 hash.

The continuous portable file was opened using `file://` with `?continu` in an offline Edge context. In both worlds the route showed four domains, three families and three projects in turn. The passage from Hydrophone Delta to Partition des marées and its return worked with zero HTTP requests or console errors; the file contained its bundled license notices. Separately, losing and restoring the WebGL context at Hydrophone Delta switched to the index and back to the same project.

Checks, separately from `web/`:

```shell
npm run lint
npm run typecheck
node node_modules/typescript-native/bin/tsc --noEmit -p experiments/atlas/tsconfig.json
npm run build
node node_modules/@playwright/test/cli.js test -c experiments/atlas/playwright.config.ts
```

The browser suite uses the experiment build above, starts its own preview on `127.0.0.1:4189`, and writes captures to `.tmp/atlas-browser/` at the repository root. Supply Playwright Chromium or set `ATLAS_BROWSER_CHANNEL=msedge` to use installed Edge. `journey.spec.ts` exercises the original instruments, transitions, portrait picking and text fallback. `disclosure.spec.ts` samples light at each family's actual projected address and clicks a visible galaxy to verify that its domain opens first. `continuous.spec.ts` follows mineral samples and a star through zooms and checks restoration of camera, focus and Index. `world.spec.ts` and `large.spec.ts` check the project-count encoding, fixed addresses and additions to both editions. `semantic.spec.ts` exercises both face and profile, chronological maxima, the four-cluster descent in Mobilités, real light picking, and old and new fragment addresses.

`graph.spec.ts` follows visible galaxy light to its community, opens a project from a star or the Index, follows a recorded link, and checks both forms of Back. It checks member lists on a narrow screen, the Index without WebGL and recovery after a context loss. Framebuffer and draw checks cover the stellar surface and orbital paths, exclusion of galaxy draws inside a system, chronological separation inside a galaxy, and the absence of drawn semantic edges.

The local runs used Node 24.11.1 and Windows Edge 158. At 1280 × 800 on an RTX 3090, separate 3.2-second focused samples of the original Sillage and Contrepoint each returned 460 animation-frame intervals (median 6.9 ms; 95th percentiles 7.1 and 7.0 ms respectively). A separate run in the continuous worlds moved the camera towards and away from Delta at Eaux côtières. At the same viewport, the median was 7.5 ms and the 95th percentile 8.1 ms in both instruments (424 intervals for Strates, 423 for Sillage). Six cycles through all three instruments and the Index returned Strates to the same three programs, two vertex arrays, three buffers and one texture. These are callback intervals and counts of explicitly created and deleted WebGL objects, not GPU timing or a heap measurement. Physical touch, screen-reader comprehension and the usefulness of the taxonomy with real researchers remain unverified.
