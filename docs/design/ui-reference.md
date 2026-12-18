# Web component reference

**Status:** On 2026-12-18 the project owner narrowed the 2026-12-05 selection
to exactly three Web profiles: **Carnet commun**, **Forge ouverte** and
**Agora**. This supersedes the earlier component library list.

## Scope and implementation

Use one implementation of each shared control and one Material UI theme per
profile. The [theme definitions](../../web/src/shared/ui/appearance.ts) are the source of
truth for the palette, typography, control shape, and focus treatment.
The Web application composes a page using the versions of its components
that belong to the single selected appearance. Shared controls and the page
itself follow that selection together.

- **Carnet commun** uses ivory, green ink, and rounded controls.
- **Forge ouverte** uses graphite, mint, and square, monospace controls.
- **Agora** uses lilac, plum, and asymmetric corners.

This decision covers the component library and its reference. It does not
set the default for the public site or approve the prototype as a Web route.
The [development-only reference](../../web/src/features/ui-reference/UiReferencePage.tsx)
renders the real components against local examples, with independent state
in each appearance. It requires no API.

## Initial catalog

- [`ActionButton`](../../web/src/shared/ui/ActionButton.tsx): primary,
  secondary, and quiet actions. A button uses `type="button"` unless the
  caller explicitly needs a submit or reset button.
- [`ChoiceField` and `FilterChecklist`](../../web/src/shared/ui/choices.tsx):
  a labeled native single-choice field and a collapsible checklist with
  controlled selections. An empty checklist selection represents no filter.

## Adding a component

Add it to the same reference under all three profiles. Keep its behavior,
labels, keyboard interaction, and focus handling consistent. Extend a shared
theme or a suitable MUI component before introducing per-appearance copies.
Include supported states such as disabled, selected, focused, or expanded
where applicable. Verify reflow at a narrow viewport and contrast on the
actual surfaces. Record accepted cross-feature decisions in [DESIGN.md](../../DESIGN.md).

Run `npm run dev` from `web/`, then visit `/ui-reference`. The browser
scenarios run with `npm run test:ui-reference` and use an isolated Vite
fixture on port 15183. The local browser configuration uses Chrome. The
reference route is excluded from production builds.
