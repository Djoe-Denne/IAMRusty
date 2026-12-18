import { getContrastRatio } from "@mui/material/styles";
import { renderToStaticMarkup } from "react-dom/server";
import { describe, expect, it } from "vitest";
import { uiAppearances } from "../../shared/ui/appearance";
import { UiReferencePage } from "./UiReferencePage";

describe("UI component reference", () => {
  it("renders the same reusable controls in exactly the approved profiles", () => {
    const markup = renderToStaticMarkup(<UiReferencePage />);
    const names = ["Carnet commun", "Forge ouverte", "Agora"];
    expect(uiAppearances.map(({ name }) => name)).toEqual(names);
    for (const name of names) {
      expect(markup).toContain(`>${name}</h2>`);
    }
    expect(markup.match(/>Appliquer<\/button>/g)).toHaveLength(names.length);
    expect(markup.match(/type="checkbox"/g)).toHaveLength(names.length * 2);
    expect(markup.match(/<select/g)).toHaveLength(names.length);
  });

  it.each(uiAppearances)("keeps text and control outlines readable in $name", ({ theme }) => {
    const { background, text, primary, divider } = theme.palette;
    for (const surface of [background.default, background.paper]) {
      expect(getContrastRatio(text.primary, surface)).toBeGreaterThanOrEqual(4.5);
      expect(getContrastRatio(text.secondary, surface)).toBeGreaterThanOrEqual(4.5);
      expect(getContrastRatio(primary.main, surface)).toBeGreaterThanOrEqual(4.5);
      expect(getContrastRatio(divider, surface)).toBeGreaterThanOrEqual(3);
    }
    expect(getContrastRatio(primary.main, primary.contrastText)).toBeGreaterThanOrEqual(4.5);
  });
});
