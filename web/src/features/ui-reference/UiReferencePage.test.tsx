import { getContrastRatio } from "@mui/material/styles";
import { renderToStaticMarkup } from "react-dom/server";
import { describe, expect, it } from "vitest";
import { uiAppearances } from "../../shared/ui/appearance";
import { UiReferencePage } from "./UiReferencePage";

describe("UI component reference", () => {
  it("renders the same reusable controls in the four approved appearances", () => {
    const markup = renderToStaticMarkup(<UiReferencePage />);
    for (const name of ["Carnet commun", "Forge ouverte", "Agora", "Original"]) {
      expect(markup).toContain(`>${name}</h2>`);
    }
    expect(markup.match(/>Appliquer<\/button>/g)).toHaveLength(4);
    expect(markup.match(/type="checkbox"/g)).toHaveLength(8);
    expect(markup.match(/<select/g)).toHaveLength(4);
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
