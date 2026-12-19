// @vitest-environment happy-dom
import { act } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, describe, expect, it, vi } from "vitest";
import { formValue } from "../forms/formValue";
import { ChoiceField, FilterChecklist } from "./choices";
import { UiAppearanceProvider, UiAppearanceSurface, useUiAppearance } from "./UiAppearanceProvider";

Reflect.set(globalThis, "IS_REACT_ACT_ENVIRONMENT", true);

async function flush(action: () => void) {
  await act(async () => {
    action();
    await Promise.resolve();
  });
}

function checkboxAt(container: HTMLElement, index: number): HTMLInputElement {
  const el = container.querySelectorAll('input[type="checkbox"]')[index];
  if (!(el instanceof HTMLInputElement)) throw new Error(`Missing checkbox at ${String(index)}`);
  return el;
}

afterEach(() => {
  window.localStorage.clear();
  vi.restoreAllMocks();
});

describe("formValue", () => {
  it("returns string fields and empty string for missing or non-string entries", () => {
    const data = new FormData();
    data.set("email", "alice@example.test");
    data.set("file", new File(["x"], "a.txt"));
    expect(formValue(data, "email")).toBe("alice@example.test");
    expect(formValue(data, "missing")).toBe("");
    expect(formValue(data, "file")).toBe("");
  });
});

describe("UiAppearanceProvider and shared choices", () => {
  it("throws when useUiAppearance is used outside the provider", () => {
    function Orphan() {
      useUiAppearance();
      return null;
    }
    const container = document.createElement("div");
    const root = createRoot(container);
    const consoleError = vi.spyOn(console, "error").mockImplementation(() => {});
    expect(() => {
      act(() => { root.render(<Orphan />); });
    }).toThrow("Missing UI appearance provider");
    consoleError.mockRestore();
    act(() => { root.unmount(); });
  });

  it("reads persisted appearance, updates selection, ignores unknown ids, and handles storage failures", async () => {
    window.localStorage.setItem("oodhive.appearance", "agora");
    let current = "";
    let select: (id: string) => void = () => {};
    let selected: string[] = [];

    function Probe() {
      const { appearance, selectAppearance } = useUiAppearance();
      current = appearance.id;
      select = selectAppearance;
      return (
        <UiAppearanceSurface appearance={appearance}>
          <ChoiceField
            label="Apparence"
            value={appearance.id}
            options={[{ value: "carnet", label: "Carnet" }, { value: "agora", label: "Agora" }]}
            onChange={selectAppearance}
          />
          <FilterChecklist
            label="Filtres"
            options={[{ value: "a", label: "A" }, { value: "b", label: "B" }]}
            selected={selected}
            onChange={next => { selected = next; }}
          />
        </UiAppearanceSurface>
      );
    }

    const container = document.createElement("div");
    let root: Root | null = null;
    try {
      await flush(() => {
        root = createRoot(container);
        root.render(<UiAppearanceProvider><Probe /></UiAppearanceProvider>);
      });
      expect(current).toBe("agora");
      expect(container.querySelector("main")?.getAttribute("data-appearance")).toBe("agora");

      await flush(() => { select("unknown-id"); });
      expect(current).toBe("agora");

      await flush(() => { select("forge"); });
      expect(current).toBe("forge");
      expect(window.localStorage.getItem("oodhive.appearance")).toBe("forge");

      vi.spyOn(window.localStorage, "setItem").mockImplementation(() => { throw new Error("blocked"); });
      await flush(() => { select("carnet"); });
      expect(current).toBe("carnet");

      await flush(() => { checkboxAt(container, 0).click(); });
      expect(selected).toEqual(["a"]);
      await flush(() => { root?.render(<UiAppearanceProvider><Probe /></UiAppearanceProvider>); });
      await flush(() => { checkboxAt(container, 1).click(); });
      expect(selected).toEqual(["a", "b"]);
      await flush(() => { root?.render(<UiAppearanceProvider><Probe /></UiAppearanceProvider>); });
      await flush(() => { checkboxAt(container, 0).click(); });
      expect(selected).toEqual(["b"]);
    } finally {
      await flush(() => { root?.unmount(); });
    }
  });

  it("falls back to default appearance when localStorage.getItem throws", async () => {
    vi.spyOn(window.localStorage, "getItem").mockImplementation(() => { throw new Error("blocked"); });
    let current = "";
    function Probe() {
      current = useUiAppearance().appearance.id;
      return null;
    }
    const container = document.createElement("div");
    const root = createRoot(container);
    try {
      await flush(() => { root.render(<UiAppearanceProvider><Probe /></UiAppearanceProvider>); });
      expect(current).toBe("carnet");
    } finally {
      await flush(() => { root.unmount(); });
    }
  });
});
