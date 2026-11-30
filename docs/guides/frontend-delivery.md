# Frontend delivery

Follow the [product delivery workflow](product-delivery-workflow.md).
The approved story and Rust/API contracts define behavior; the [UX/UI
Bible](../../DESIGN.md) defines approved design choices. Load only the
relevant sections. The shared MUI theme implements accepted tokens, and the
React Router data boundary owns route requests and cancellation.

1. For new UI behavior, use the test engineer to agree observable states and
   an expected failing assertion. Test loaders and transformations with a
   small unit test; use browser tests for keyboard, navigation, responsive
   layout and meaningful user journeys. A browser fixture is not evidence
   of real IAM authorization or HTTPS policy. Keep the existing Envoy smoke.
2. The implementer uses [Web instructions](../../web/AGENTS.md). Prefer
   local/native/MUI components. For a new dependency, record necessity,
   license, maintenance, advisories, bundle impact and accessibility. Run
   lint, type checking and the required tests separately.
3. Assign `senior-product-designer` as an independent reviewer for material
   changes to patterns or journeys. Review the running revision with
   reproducible fixture data at narrow and wide layouts. Include keyboard,
   focus, zoom/reflow, labels, errors and relevant assistive technology. Use
   [WCAG 2.2 AA](https://www.w3.org/TR/WCAG22/) as the acceptance reference;
   automation is partial evidence.
4. Assign `frontend-perf-reviewer` independently on material changes to
   cache ownership, long-lived state, navigation, resources, large lists or
   animation, or when profiling shows a regression. The reviewer owns
   browser memory/retention, lifecycle, caches, React renders and fluidity.
   Record the exact build, browser, viewport, fixture, repeated procedure,
   measurements and limits. Retain the existing correctness, test and cyber
   reviews where their risks apply.
5. Before authenticated Web delivery, qualify the [security boundaries](repository-security.md#web-and-agent-tooling-boundaries)
   and the independent [Sonar gate](../adr/0509-independent-web-quality.md).
   Report missing proof as unverified. No security bypass counts as evidence.

For artistically significant work, the designer presents alternatives on
the same real journey rather than asking for abstract visual settings.
Record only approved and reusable decisions in the Bible. Impeccable-derived
methodology is optional and project-owned. Visual diagnostics do not
supersede the Bible or security and accessibility criteria.
