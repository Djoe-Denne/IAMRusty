// @vitest-environment happy-dom
import { ThemeProvider } from "@mui/material/styles";
import { act } from "react";
import { createRoot, type Root } from "react-dom/client";
import { describe, expect, it, vi } from "vitest";
import { carnetCommunAppearance, uiAppearances } from "../../shared/ui/appearance";
import {
  ClientIntegrityBadge,
  ClientIntegrityDegradedBanner,
  ClientIntegrityPolicyToggle,
  detectClientAttestation,
} from "./ClientIntegrityPanel";

Reflect.set(globalThis, "IS_REACT_ACT_ENVIRONMENT", true);

async function flush(action: () => void) {
  await act(async () => {
    action();
    await Promise.resolve();
  });
}

describe("STORY-041.01 & STORY-041.02 Client Integrity UI", () => {
  it("validates external runtime attestation values safely from unknown", () => {
    expect(detectClientAttestation({})).toBe("unverified_standard_browser");
    expect(detectClientAttestation({ __OODHIVE_CLIENT_ATTESTATION__: "bogus" })).toBe("unverified_standard_browser");
    expect(detectClientAttestation({ __OODHIVE_CLIENT_ATTESTATION__: "extension_verified_browser" }))
      .toBe("extension_verified_browser");
    expect(detectClientAttestation({ __OODHIVE_CLIENT_ATTESTATION__: "tauri_desktop_verified" }))
      .toBe("tauri_desktop_verified");
  });

  it("renders Standard, Extension, and Desktop badges without blocking Standard browsers", async () => {
    const container = document.createElement("div");
    document.body.appendChild(container);
    const root: Root = createRoot(container);

    await flush(() => {
      root.render(
        <ThemeProvider theme={carnetCommunAppearance.theme}>
          <ClientIntegrityBadge attestation="unverified_standard_browser" />
        </ThemeProvider>,
      );
    });
    expect(container.textContent).toContain("Intégrité du code : navigateur standard");
    expect(container.textContent).toContain("installer l’extension de vérification");

    await flush(() => {
      root.render(
        <ThemeProvider theme={carnetCommunAppearance.theme}>
          <ClientIntegrityBadge attestation="extension_verified_browser" />
        </ThemeProvider>,
      );
    });
    expect(container.textContent).toContain("Intégrité du code : vérifiée (extension officielle)");

    await flush(() => {
      root.render(
        <ThemeProvider theme={carnetCommunAppearance.theme}>
          <ClientIntegrityBadge attestation="tauri_desktop_verified" />
        </ThemeProvider>,
      );
    });
    expect(container.textContent).toContain("Intégrité du code : vérifiée (application Desktop)");

    await flush(() => { root.unmount(); });
    container.remove();
  });

  it("shows graceful read-only banner only for strict org + unverified browser and toggles Hive policy", async () => {
    const onChange = vi.fn();
    const container = document.createElement("div");
    document.body.appendChild(container);
    const root: Root = createRoot(container);

    await flush(() => {
      root.render(
        <ThemeProvider theme={carnetCommunAppearance.theme}>
          <div>
            <ClientIntegrityDegradedBanner
              organizationName="Acme Fortress"
              policy="strict_verified_client_required"
              attestation="unverified_standard_browser"
            />
            <ClientIntegrityPolicyToggle policy="standard" onChange={onChange} />
          </div>
        </ThemeProvider>,
      );
    });
    expect(container.textContent).toContain("Mode lecture seule actif pour Acme Fortress");
    const checkbox = container.querySelector("input[type='checkbox']");
    expect(checkbox).toBeInstanceOf(HTMLInputElement);
    if (checkbox instanceof HTMLInputElement) {
      expect(checkbox.checked).toBe(false);
      await flush(() => { checkbox.click(); });
      expect(onChange).toHaveBeenCalledWith("strict_verified_client_required");
    }

    // Verified desktop client under strict policy displays no degraded banner.
    await flush(() => {
      root.render(
        <ThemeProvider theme={carnetCommunAppearance.theme}>
          <ClientIntegrityDegradedBanner
            organizationName="Acme Fortress"
            policy="strict_verified_client_required"
            attestation="tauri_desktop_verified"
          />
        </ThemeProvider>,
      );
    });
    expect(container.textContent).toBe("");

    await flush(() => { root.unmount(); });
    container.remove();
  });

  it.each(uiAppearances)("renders all client-integrity controls under the $name MUI appearance", async ({ theme }) => {
    const container = document.createElement("div");
    document.body.appendChild(container);
    const root: Root = createRoot(container);

    await flush(() => {
      root.render(
        <ThemeProvider theme={theme}>
          <ClientIntegrityBadge attestation="unverified_standard_browser" />
          <ClientIntegrityDegradedBanner
            organizationName="Acme Fortress"
            policy="strict_verified_client_required"
            attestation="unverified_standard_browser"
          />
          <ClientIntegrityPolicyToggle policy="strict_verified_client_required" onChange={() => undefined} />
        </ThemeProvider>,
      );
    });
    expect(container.textContent).toContain("Intégrité du client");
    expect(container.textContent).toContain("Politique d’intégrité client");

    await flush(() => { root.unmount(); });
    container.remove();
  });

  it("rejects non-HTTPS or javascript: link targets and falls back to pinned defaults", async () => {
    const container = document.createElement("div");
    document.body.appendChild(container);
    const root: Root = createRoot(container);

    await flush(() => {
      root.render(
        <ThemeProvider theme={carnetCommunAppearance.theme}>
          <ClientIntegrityBadge
            attestation="unverified_standard_browser"
            storeExtensionUrl="javascript:alert(1)"
            desktopDownloadUrl="http://insecure.example/desktop"
          />
        </ThemeProvider>,
      );
    });
    const hrefs = Array.from(container.querySelectorAll("a"), (a) => a.getAttribute("href"));
    expect(hrefs).toEqual([
      "https://chromewebstore.google.com",
      "https://releases.oodhive.app/desktop",
    ]);

    await flush(() => { root.unmount(); });
    container.remove();
  });
});
