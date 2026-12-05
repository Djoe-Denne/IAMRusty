# oodhive UX/UI Bible

This file is the canonical index of approved oodhive design decisions.
It is maintained in Git by the Senior Product Designer. Impeccable, other
skills, design generators, and models may suggest changes; they do not
define this record or approve decisions.

## Current decisions

- Start with responsive Web. Preserve meaningful DOM semantics, operability
  by keyboard, visible focus, and reflow when selecting components.
- Use Material UI for the Web implementation. Use the shared theme for
  approved tokens and defaults. Purpose, not library defaults, defines our
  visual identity.
- The launch landing remains a technical baseline.
- Maintain one [Web component reference](docs/design/ui-reference.md) with
  four approved appearances: Carnet commun, Forge ouverte, Agora, and Original.
  Every shared component has a version in each appearance, with the same
  interaction and accessibility. The single active appearance determines the
  whole page composition, including its shared components and page-level styles.

## Adding a decision

Keep stable cross-feature rules here. Put longer decisions, reference
analysis, and approved screens under `docs/design/` as they are needed.
Record the decision, scope, user need, alternatives, constraints, evidence,
approval and any superseding decision. Link the applicable approved story
instead of duplicating its behavior. Link the implementation instead of
maintaining a second table of token values.

The designer can settle routine decisions within approved product intent.
Initial or major identity choices, global navigation and material UX
tradeoffs require owner approval. Changes to product behavior return to
the product workshop. Security, accessibility and accepted contracts take
precedence over visual preferences and external playbooks.
