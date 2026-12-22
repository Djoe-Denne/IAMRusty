// @vitest-environment happy-dom
import { act } from "react";
import { createRoot, type Root } from "react-dom/client";
import { describe, expect, it, vi } from "vitest";
import {
  ClientIntegrityBadge,
  ClientIntegrityDegradedBanner,
  ClientIntegrityPolicyToggle,
} from "./ClientIntegrityPanel";

Reflect.set(globalThis, "IS_REACT_ACT_ENVIRONMENT", true);

async function flush(action: () => void) {
  await act(async () => {
    action();
    await Promise.resolve();
  });
}

describe("STORY-041.01 & STORY-041.02 Client Integrity UI", () => {
  it("renders Standard, Extension, and Desktop badges without blocking Standard browsers", async () => {
    const container = document.createElement("div");
    document.body.appendChild(container);
    const root: Root = createRoot(container);

    await flush(() => {
      root.render(<ClientIntegrityBadge attestation="unverified_standard_browser" />);
    });
    expect(container.textContent).toContain("Code Integrity: Standard");
    expect(container.textContent).toContain("Install Browser Verifier Extension");

    await flush(() => {
      root.render(<ClientIntegrityBadge attestation="extension_verified_browser" />);
    });
    expect(container.textContent).toContain("Code Integrity: Verified (Store Extension)");

    await flush(() => {
      root.render(<ClientIntegrityBadge attestation="tauri_desktop_verified" />);
    });
    expect(container.textContent).toContain("Code Integrity: Verified (Desktop Shell)");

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
        <div>
          <ClientIntegrityDegradedBanner
            organizationName="Acme Fortress"
            policy="strict_verified_client_required"
            attestation="unverified_standard_browser"
          />
          <ClientIntegrityPolicyToggle policy="standard" onChange={onChange} />
        </div>,
      );
    });
    expect(container.textContent).toContain("Read-only non-custody mode active for Acme Fortress");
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
        <ClientIntegrityDegradedBanner
          organizationName="Acme Fortress"
          policy="strict_verified_client_required"
          attestation="tauri_desktop_verified"
        />,
      );
    });
    expect(container.textContent).toBe("");

    await flush(() => { root.unmount(); });
    container.remove();
  });
});
