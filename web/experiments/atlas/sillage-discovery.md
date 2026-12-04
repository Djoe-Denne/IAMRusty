# Sillage discovery study

This local prototype compares two ways to navigate, two readings of the same
catalogue, and three WebGL2 skies. It uses the 500-project synthetic Oud Hive
graph only: 10 categories, 51 editorial families, seven deliverable types and
2,641 weighted similarities. The same 500 XY positions, three groups, six
clusters, and 16 galaxies are used throughout. The three groups contain six,
five, and six categories; their names describe prevalent members. The 19- and
50,000-project editions are separate.

## Open and reproduce

- [Common universe, combined navigation and reference sky](http://127.0.0.1:4191/?continu&fonds=graphe&essai=sillage&navigation=combinee&toile=a#sillage)
- [Same universe, density alone](http://127.0.0.1:4191/?continu&fonds=graphe&essai=sillage&navigation=combinee&toile=b#sillage)
- [Same universe, guided and with documented passages](http://127.0.0.1:4191/?continu&fonds=graphe&essai=sillage&navigation=guidee&toile=c#sillage)
- Bordeaux with the [mobility profile](http://127.0.0.1:4191/?continu&fonds=graphe&essai=sillage&toile=c&univers=mobilites#sillage/oh-velo-quotidien-outil-03) or the
  [mapping profile](http://127.0.0.1:4191/?continu&fonds=graphe&essai=sillage&toile=c&univers=cartographie#sillage/oh-velo-quotidien-outil-03).

Use the local branch `experiment/sillage-discovery`. The parent revision is
`2464df7cf5e344ea395b24267ce271f098ae6775`. From `web`, with Node 26 and Python 3
(Python is needed only for the optional portable build):

```powershell
npm ci --ignore-scripts
node node_modules/vite/bin/vite.js build experiments/atlas --outDir ../../../.tmp/sillage-discovery
node node_modules/vite/bin/vite.js preview experiments/atlas --host 127.0.0.1 --port 4191 --strictPort --outDir ../../../.tmp/sillage-discovery
```

In another terminal at `web`, use the existing preview for acceptance and metrics:

```powershell
$env:ATLAS_BROWSER_CHANNEL = "msedge"
$env:ATLAS_BROWSER_URL = "http://127.0.0.1:4191"
node node_modules/@playwright/test/cli.js test -c experiments/atlas/playwright.config.ts
node experiments/atlas/measure-discovery.mjs http://127.0.0.1:4191/ ../.tmp/sillage-evidence
python experiments/atlas/portable.py ../.tmp/sillage-discovery
```

The HTML produced by the last command can be opened locally with the same query
and fragment. `navigation=combinee|guidee`, `toile=a|b|c`, `univers=commun|mobilites|cartographie|personnel`
and `lecture=proximites|categories` identify the readings. `depart=personnel`
opens your departure region on an initial visit to the universe; a project
bookmark always takes precedence. Remove `essai=sillage` for the established
edition. Port 4190 and its historical editions were kept for comparison.

## Observatoire snapshot

The `codex/sillage-observatory` branch preserves a separate full-screen
experiment. Open the [full-screen atlas](http://127.0.0.1:4193/?continu=&fonds=graphe&essai=observatoire&interface=ouverte&navigation=combinee&toile=c&profondeur=participants&nuages=continus&charge=2000&maillage=fin#sillage)
after starting the local preview. The map shows only its labels and essential
controls at rest. Search, destinations, project details, and settings open in
panels.

- `interface=ouverte` selects the full-screen layout and the finer detail pass
  for continuous clouds. The volume uses the graph's world positions, with
  local support along documented relationships. Fine dust changes the
  appearance within that volume.
- `charge=2000` adds three deterministic nearby samples per synthetic source
  project. The samples are labelled as simulations and add no semantic edges.
- `maillage=fin` reorganizes the same projects into six groupings and 18
  categories. Project IDs, face-on positions, and the 16 galaxies are preserved.
- `profondeur=creation|activite|participants` selects the depth criterion.
  `eclat=population|etoiles` selects the galaxy luminosity criterion.
  `nuages=noyaux|continus` switches between projected kernels and the continuous
  volume.

From `web`, install the locked dependencies with `npm ci --ignore-scripts`.
Then run the following commands from `web/experiments/atlas`:

```powershell
node ../../node_modules/typescript-native/bin/tsc --noEmit -p tsconfig.json
node ../../node_modules/vite/bin/vite.js build --outDir dist
python portable.py dist
node ../../node_modules/vite/bin/vite.js preview --host 127.0.0.1 --port 4193 --strictPort
```

In another terminal at `web/experiments/atlas`, run the focused browser suite
against that preview:

```powershell
$env:ATLAS_BROWSER_CHANNEL = "msedge"
$env:ATLAS_BROWSER_URL = "http://127.0.0.1:4193"
node ../../node_modules/@playwright/test/cli.js test discovery.spec.ts observatory.spec.ts
```

The portable HTML, screenshots, and browser output are generated locally. The
counts and visual comparisons describe the synthetic fixture.

## Working reference and tasks

The [historical named edition](http://127.0.0.1:4190/sillage-distances.html?continu&fonds=graphe#sillage/oh-velo-quotidien-outil-03)
was observed at 8×, inside the map (`9a8dff43`, `GraphAtlas-CNidxJ-x.js`).
Zooming to 4× revealed galaxies and kept the Bordeaux address selected.
The [working reference](http://127.0.0.1:4190/sillage-systemes.html?continu&fonds=graphe#sillage/oh-velo-quotidien-outil-03)
uses a three-orbit system at 32× (`2464df7c`, `GraphAtlas-iChu3k5w.js`).
Both return to *Tournées de quartier · Chemins d’école* at 6×. On native Chrome
at 1280 × 900 CSS px and DPR 1, the baseline review exercised the breadcrumb,
the Angers link and both galaxy orientations. Searching `Bordeaux` returned 12
global results in both editions; Back restored the query and the galaxy's Index.
The prototype follows the **32×** reference. **Retour** and Escape restore the
actual visit: after searching from the universe, they return to the universe's
Index; after entering from a galaxy, they restore its saved camera. **Revenir à
la galaxie** explicitly goes to the project's galaxy from any project entry.

- **Finding Bordeaux and moving around it.** Index → query → result took three
  deliberate actions from the universe in common, mobility and mapping modes
  (256, 218 and 215 ms in representative automated runs).
  It also works without gestures or WebGL. In combined mode, wheel, pinch and
  zoom buttons change framing without changing the address. In guided mode,
  the map and the system release wheel and touch gestures to the browser. The named
  destinations, Index, view presets and breadcrumb are still available.
  Local system zoom is available with explicit buttons or focused keyboard
  controls in both modes. Keep both modes for research:
  the free camera adds reframing, but there was no measured shortcut to a known
  project over the guided Index route.
- **Personal and catalogue readings.** At the same Bordeaux address, the
  mobility profile surfaces projects matching cycling or transport families;
  the mapping profile surfaces projects with a matching tag or family, with
  actual edge weights disclosed when there is a semantic link. Each profile
  preserves chosen themes, saved projects and its departure region locally;
  **Vue commune** clears highlighting without changing the current place.
  The global Index still finds out-of-profile candidates, such as *Carnets de
  semences*. Category reading stays in the Index: from the family *Cyclables
  du quotidien*, a project is the next stop; entering *Ville et mobilités*
  from scratch shows the family choice. In the 390 × 844 Edge scripted
  walkthrough, reaching a suggested project from either personal departure
  took two deliberate actions (223 ms for mobility, 209 ms for mapping in
  single exploratory runs). Finding Bordeaux from those departures took
  four actions including opening the departure region (362 and 319 ms).
  These are automation wall times, which include navigation and assertions.
  The denser spatial route has group,
  cluster and galaxy choices. The guided list offers a shortcut in a
  one-destination branch, while actual ancestors remain visitable via the
  map breadcrumb. Do not redraw XY for the category reading at this stage.
- **Explaining a relationship.** Angers shares Bordeaux's family and
  deliverable type (link weight 0.86701). Lyon is a data deliverable with open
  formats and a real edge (0.81785); reuse by Bordeaux is a study hypothesis.
  *Cartographie du répit* in the Bassin minier du Pas-de-Calais is across a
  category boundary (0.35624). Bordeaux's galaxy lists **21 Ville et mobilités
  and 5 Climat et territoires** projects with names and counts. An
  unsupported control is that galaxy versus *Mares sentinelles · Inventaires
  et lacunes*: despite comparable neighbourhood on the published map, no
  source edge joins the two galaxies, and none of the rankings creates one.

## Comparing the skies

![Three matched backgrounds at three levels, including the dates profile of Bordeaux's galaxy.](./graph/sillage-discovery-comparison.webp)

**A** keeps the existing pink atmospheric background. **B** projects 1,000
anisotropic Gaussian kernels (two per project). Local neighbour covariance,
the published positions, and the same depth and camera determine their
projections. **C** adds up to three activable passages at each visited map
level. The two endpoints are weighted centroids of the linked projects on
each side; transverse spread determines the world-space width, with a
visibility floor for isolated links. A tapered straight segment is sufficient
for this first comparison. Material noise changes texture and edge softness;
it cannot create or remove a documented relationship. Offscreen or crowded
badges can disappear; the same numbered passages stay available in the
accessible list. In Dates, left-to-right means older-to-newer and does not
represent semantic distance.

The four ranks use link count, summed weight, distinct supporting projects or
summed weight divided by the geometric mean of the region sizes. The last
score can favor small regions and is not a probability. The 79 cross-group
links split 39/22/18; all four ranks agree there. Ranking matters around
Bordeaux: larger cumulative weight and more distinct endpoints can promote
different neighbouring galaxies. The selected passage displays each supporting
pair and its exact edge weight. A density lobe alone provides no such evidence.

Prefer **B** for a quiet reading of spatial concentration and keep **C** as the
way to investigate a claim about a connection. A remains the atmospheric
control. The project markers, category composition and evidence list are
stronger evidence than the colours or visual proximity. A raymarching variant
was not built: the projected method already exposes both density and links, so
the next comparison should first ask whether a volume view helps people read
the Dates profile. The observed performance of this implementation is in the
local evidence; it does not demonstrate a raymarching cost or a speedup over
  the unmodified historical application.

## Graphics measurements

The measured application chunk was `GraphAtlas-BOsilSgB.js`, SHA-256
`b367f7cb4193f1e453b5692a7610de60cd510ced9f51d71e37ee825de9d59670`.
Runs used Chrome 149.0.7827.53, ANGLE/D3D11, a Ryzen 9 9950X and an RTX 3090.
The 1440 × 900 CSS viewport had a 1440 × 513 framebuffer at DPR 1. Captures used
the default framing at universe and cluster level and the Dates preset at
galaxy level. The timing runs settled the Subjects preset for universe and
cluster before measuring; the Dates run kept its profile. All variants
matched the camera, labels and every step of the keyboard pan trajectory
within each comparison. The raw report is archived alongside all 18
individually named PNGs (nine at each width).

**Median / p95 GPU draw-span milliseconds** (A, B, then C):

- Universe, fixed pose: 0.165/0.219; 0.083/0.230; 0.090/0.141. Moving:
  0.167/0.570; 0.081/0.197; 0.092/0.148.
- Cluster, fixed pose: 0.406/1.232; 0.489/0.547; 0.544/0.848. Moving:
  0.394/0.428; 0.509/0.574; 0.514/0.560.
- Galaxy Dates, fixed pose: 1.978/3.331; 2.222/4.289; 2.195/3.714.
  Moving: 1.382/2.425; 1.563/2.427; 1.356/2.126.

There were **zero application draws at idle** in 40 display opportunities per
run. Fixed-pose values are deliberate redraws, not idle GPU work. There were
120 valid samples per scene, variant and phase. CPU callback medians were
0.2–0.5 ms; the highest CPU p95 was 0.8 ms. Moving display intervals were 6.9 ms
median and 7.0–7.1 ms p95. The navigation-to-first-draw medians ranged from
147.7 to 163.7 ms; p95 was 151.7–181.4 ms apart from the first A Universe launch
(304.3 ms). Each launch cell has just three runs, so p95 is the observed
maximum. This is not a startup regression test or an input-to-paint measure.
[The WebGL timer](https://developer.mozilla.org/en-US/docs/Web/API/EXT_disjoint_timer_query)
measures the bracketed GL commands from the first draw, excluding clear and
presentation. Galaxy drawing is common to all variants and can dominate.
The timings support keeping B and C in the prototype on this device. They
do not establish a universal winner or measure a physical phone.

The final Edge 158 journey replay at 390 × 844, DPR 1 and reduced motion
passed 41 checks across both preserved editions and the prototype, and
recorded the expected failure for Guided on the old working reference.
The full Atlas suite passed 126/126 with no skips, retries or flakes.
It includes text-only WebGL fallback, a forced ribbon shader failure, a
mixed-category region, the unsupported crossing, and keyboard and history
restoration. Web and Atlas builds and type checks and Web lint passed.
The standalone HTML opened Bordeaux, Dates, a real passage and the global
Index on `file://` with no HTTP requests or console errors.

## What remains to learn

These are observed technical journeys and scripted timings, plus an
independent visual review. They do not measure how quickly new visitors
learn the map. Have participants find a known title and then explore an
unfamiliar neighbourhood with both navigation modes, alternating the order.
Count completed visits, reversals, and zoom actions that led to a new
destination. For personalization, compare useful new finds and displayed
reasons from the same starting project, and ask people to recover the common
view. For the skies, include both a supported passage and a visually close
unsupported pair. Ask participants which projects justify a passage and
which inference the sky alone permits. Test with physical touch, assistive
technology and a lower-power GPU before choosing defaults.
