import { expect, test, type Page } from "@playwright/test";

const plates = [
  { id: "sillage", name: "Sillage", enter: "Plonger" },
  { id: "strates", name: "Strates", enter: "Sonder" },
  { id: "contrepoint", name: "Contrepoint", enter: "Isoler la voix" },
] as const;
const path = ["Terre vivante", "Eaux côtières", "Hydrophone Delta"];

async function settled(page: Page) {
  await expect(page.locator(".stage")).not.toHaveAttribute("aria-busy", "true");
}
async function confirmPlace(page: Page, name: string) {
  await expect(page.getByRole("heading", { name, exact: true, level: 1 })).toBeVisible();
  await settled(page);
}
for (const plate of plates) {
  test(`${plate.name}: inspect, enter, cross a discipline, retrace the same places`, async ({ page }, info) => {
    const errors: string[] = [];
    page.on("pageerror", e => { errors.push(e.message); });
    await page.goto(`/#${plate.id}`);
    await expect(page.locator("main")).toHaveAttribute("data-mode", "scene");
    const rootImage = await page.locator("canvas").screenshot({ path: info.outputPath("collection.png") });
    for (const [i, name] of path.entries()) {
      await page.getByRole("button", { name: `01 ${name}`, exact: true }).click();
      await expect(page.getByRole("button", { name: `01 ${name}`, exact: true })).toHaveAttribute("aria-pressed", "true");
      await page.getByRole("button", { name: plate.enter }).click();
      if (i === 0) {
        await expect(page.locator(".stage")).toHaveAttribute("aria-busy", "true");
        await page.locator("canvas").screenshot({ path: info.outputPath("passage.png") });
      }
      await confirmPlace(page, name);
    }
    const leafImage = await page.locator("canvas").screenshot({ path: info.outputPath("specimen.png") });
    expect(leafImage.equals(rootImage)).toBe(false);
    await page.getByRole("button", { name: /Partition des marées.*acoustique passive/ }).click();
    await confirmPlace(page, "Partition des marées");
    await expect(page.getByRole("navigation", { name: "Position dans le catalogue" })).toContainText("Arts d’écoute");
    await page.getByRole("button", { name: /Retour/ }).click();
    await confirmPlace(page, "Hydrophone Delta");
    await page.keyboard.press("Escape");
    await confirmPlace(page, "Eaux côtières");
    await expect(page.getByRole("button", { name: "01 Hydrophone Delta" })).toHaveAttribute("aria-pressed", "true");
    await page.goBack();
    await confirmPlace(page, "Terre vivante");
    await page.goForward();
    await confirmPlace(page, "Eaux côtières");
    expect(errors).toEqual([]);
  });
}

test("keyboard and a narrow viewport keep a project across three instruments", async ({ page }, info) => {
  await page.setViewportSize({ width: 390, height: 844 });
  await page.emulateMedia({ reducedMotion: "reduce" });
  await page.goto("/#sillage");
  await expect(page.getByRole("button", { name: "04 Matières actives" })).toBeVisible();
  await page.screenshot({ path: info.outputPath("portrait-field.png") });
  await page.locator(".stage").focus();
  for (const name of path) {
    await page.keyboard.press("ArrowRight");
    await page.keyboard.press("Enter");
    await confirmPlace(page, name);
    await expect(page.locator(".stage")).toBeFocused();
  }
  for (const plate of [plates[1], plates[2], plates[0]]) {
    await page.getByRole("button", { name: new RegExp(plate.name) }).focus();
    await page.keyboard.press("Enter");
    await expect(page.locator("main")).toHaveAttribute("data-plate", plate.id);
    await confirmPlace(page, "Hydrophone Delta");
  }
  expect(await page.evaluate(() => document.documentElement.scrollWidth <= window.innerWidth)).toBe(true);
  await page.screenshot({ path: info.outputPath("narrow.png"), fullPage: true });
  await page.getByRole("button", { name: /Partition des marées.*acoustique passive/ }).focus();
  await page.keyboard.press("Enter");
  await confirmPlace(page, "Partition des marées");
  await page.keyboard.press("Escape");
  await confirmPlace(page, "Hydrophone Delta");
});

test("direct links, reversible cutting and tuning", async ({ page }) => {
  await page.emulateMedia({ reducedMotion: "reduce" });
  await page.goto("/#strates/terre/eaux");
  const cut = page.getByRole("slider", { name: "Profondeur de coupe" });
  await cut.focus(); await page.keyboard.press("End");
  await expect(cut).toHaveValue("100");
  await page.getByRole("button", { name: "01 Hydrophone Delta" }).click();
  await page.getByRole("button", { name: "Sonder" }).click();
  await confirmPlace(page, "Hydrophone Delta");
  await page.keyboard.press("Escape"); await confirmPlace(page, "Eaux côtières");
  await expect(cut).toHaveValue("100");
  await page.getByRole("button", { name: /III Contrepoint/ }).click();
  const tune = page.getByRole("slider", { name: "Position d’accord" });
  await tune.focus(); await page.keyboard.press("End");
  await expect(page.getByRole("button", { name: "03 Limon mobile" })).toHaveAttribute("aria-pressed", "true");
  await page.getByRole("button", { name: "Isoler la voix" }).click();
  await confirmPlace(page, "Limon mobile");
});

test("portrait labels keep their own hit areas after the selection caption resizes", async ({ page }) => {
  await page.emulateMedia({ reducedMotion: "reduce" });
  for (const width of [390, 320]) {
    await page.setViewportSize({ width, height: 844 });
    for (const plate of plates) {
      await page.goto(`/#${plate.id}`);
      const buttons = page.locator("button[data-mark]");
      await expect(buttons.nth(1)).toBeVisible();
      if (await buttons.nth(1).getAttribute("aria-pressed") !== "true") await buttons.nth(1).click();
      await expect(buttons.nth(1)).toHaveAttribute("aria-pressed", "true");
      await page.evaluate(() => new Promise<void>(resolve => requestAnimationFrame(() => { requestAnimationFrame(() => { resolve(); }); })));
      const misses = await buttons.evaluateAll(list => list.flatMap(button => {
        const label = button.querySelector(".flag");
        if (!label) return [button.textContent];
        const rect = label.getBoundingClientRect();
        const others = list.filter(other => other !== button);
        const overlapping = others.some(other => {
          const r = other.getBoundingClientRect();
          return rect.left < r.right && rect.right > r.left && rect.top < r.bottom && rect.bottom > r.top;
        });
        const hit = document.elementFromPoint(rect.left + rect.width / 2, rect.top + rect.height / 2);
        return overlapping || hit?.closest("button") !== button ? [button.textContent] : [];
      }));
      expect(misses, `${plate.name} · ${String(width)}px`).toEqual([]);
    }
  }
});

test("a section can sample beneath a selected summit and a filament can lead elsewhere", async ({ page }) => {
  await page.emulateMedia({ reducedMotion: "reduce" });
  await page.goto("/#strates");
  await page.getByRole("button", { name: "01 Terre vivante" }).click();
  await page.getByRole("slider", { name: "Profondeur de coupe" }).focus();
  await page.keyboard.press("End");
  await page.getByRole("button", { name: /Prélever : Canopées/ }).click();
  await confirmPlace(page, "Canopées");
  await page.keyboard.press("Escape"); await confirmPlace(page, "Strates");
  await expect(page.getByRole("slider", { name: "Profondeur de coupe" })).toHaveValue("100");
  await page.getByRole("button", { name: /I Sillage/ }).click();
  const passage = page.getByRole("button", { name: /Suivre le fil vers/ });
  await expect(passage).toContainText("Systèmes ouverts");
  await passage.click(); await confirmPlace(page, "Systèmes ouverts");
  await page.keyboard.press("Escape"); await confirmPlace(page, "Sillage");
  await expect(page.getByRole("button", { name: "01 Terre vivante" })).toHaveAttribute("aria-pressed", "true");
});

test("without WebGL the same cross-domain passage remains readable and reversible", async ({ page }) => {
  await page.goto("/#contrepoint");
  await expect(page.locator("main")).toHaveAttribute("data-mode", "index");
  await page.getByRole("button", { name: "Parcourir les repères" }).click();
  await expect(page.locator(".index-entries button").first()).toBeFocused();
  await expect(page.getByRole("button", { name: "Parcourir les repères" })).toBeVisible();
  for (const name of path) {
    await page.locator(".index-entries").getByRole("button", { name: new RegExp(name) }).click();
    await confirmPlace(page, name);
  }
  await page.locator(".index-entries").getByRole("button", { name: /Partition des marées.*acoustique passive/ }).click();
  await confirmPlace(page, "Partition des marées");
  await page.getByRole("button", { name: /Retour/ }).click();
  await confirmPlace(page, "Hydrophone Delta");
});

test("the section draws both scales in one frame, then releases the outgoing mesh in the index", async ({ page }) => {
  await page.goto("/#strates");
  await expect(page.getByRole("button", { name: "01 Terre vivante" })).toBeVisible();
  await page.evaluate(() => {
    const gl = document.querySelector("canvas")?.getContext("webgl2");
    if (!gl) throw new Error("Missing graphics context");
    const create = gl.createBuffer.bind(gl), remove = gl.deleteBuffer.bind(gl);
    const paper = gl.drawArrays.bind(gl), relief = gl.drawElements.bind(gl);
    let buffers = 0, priorDistance = 0;
    gl.createBuffer = () => {
      document.documentElement.dataset.created = String(++buffers);
      return create();
    };
    gl.deleteBuffer = (buffer) => {
      const { dataset } = document.documentElement;
      dataset.deleted = String(Number(dataset.deleted ?? 0) + 1);
      remove(buffer);
    };
    gl.drawArrays = (mode, start, count) => {
      if (mode === gl.TRIANGLES && count === 3) priorDistance = 0;
      paper(mode, start, count);
    };
    gl.drawElements = (mode, count, type, offset) => {
      relief(mode, count, type, offset);
      if (document.documentElement.dataset.blended || !document.querySelector(".stage[aria-busy]")) return;
      const program: unknown = gl.getParameter(gl.CURRENT_PROGRAM);
      if (!(program instanceof WebGLProgram)) return;
      const opacity = gl.getUniformLocation(program, "uAlpha"), range = gl.getUniformLocation(program, "uDistance");
      if (!opacity || !range) return;
      const alpha: unknown = gl.getUniform(program, opacity), distance: unknown = gl.getUniform(program, range);
      if (typeof alpha !== "number" || alpha <= 0.02 || alpha >= 0.98 || typeof distance !== "number") return;
      if (priorDistance && priorDistance !== distance) document.documentElement.dataset.blended = "true";
      priorDistance = distance;
    };
  });
  await page.getByRole("button", { name: "01 Terre vivante" }).click();
  await page.getByRole("button", { name: "Sonder" }).click();
  const html = page.locator("html");
  await expect(html).toHaveAttribute("data-blended", "true");
  await page.getByRole("button", { name: "Index", exact: true }).click();
  await settled(page);
  await expect(html).toHaveAttribute("data-created", "2");
  await expect(html).toHaveAttribute("data-deleted", "2");
  const index = page.locator(".index-entries");
  await index.getByRole("button", { name: /Eaux côtières/ }).click();
  await index.getByRole("button", { name: /Hydrophone Delta/ }).click();
  await page.keyboard.press("Escape");
  await confirmPlace(page, "Eaux côtières");
  await expect(html).toHaveAttribute("data-created", "2");
  await page.getByRole("button", { name: /Vue spatiale/ }).click();
  await expect(page.locator("main")).toHaveAttribute("data-mode", "scene");
  await expect(page.getByRole("button", { name: "01 Hydrophone Delta" })).toBeVisible();
  await expect(html).toHaveAttribute("data-created", "4");
  await expect(html).toHaveAttribute("data-deleted", "4");
});
