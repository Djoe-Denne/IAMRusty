// @vitest-environment happy-dom
import { ThemeProvider } from "@mui/material/styles";
import { act } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, describe, expect, it, vi } from "vitest";
import { carnetCommunAppearance } from "../../shared/ui/appearance";
import { STEP_UP_REQUIRED_CODE } from "./dpopPayload";
import { registerStepUpHandler, requestRegisteredStepUp } from "./stepUpCoordinator";
import { StepUpHost } from "./StepUpHost";

Reflect.set(globalThis, "IS_REACT_ACT_ENVIRONMENT", true);

const mocks = vi.hoisted(() => ({ stepUp: vi.fn() }));
vi.mock("./browserClient", () => ({ browserStepUp: mocks.stepUp }));

afterEach(() => {
  vi.resetAllMocks();
});

async function flush(action: () => void) {
  await act(async () => {
    action();
    await Promise.resolve();
  });
}

async function waitForDialog() {
  for (let attempt = 0; attempt < 20; attempt += 1) {
    if (document.body.textContent.includes("Vérification récente requise")) return;
    await act(async () => {
      await new Promise((resolve) => { setTimeout(resolve, 10); });
    });
  }
}

function setInputValue(input: HTMLInputElement, value: string) {
  const desc = Object.getOwnPropertyDescriptor(HTMLInputElement.prototype, "value");
  const setter: unknown = desc ? Reflect.get(desc, "set") : undefined;
  if (typeof setter === "function") Reflect.apply(setter, input, [value]);
  input.dispatchEvent(new Event("input", { bubbles: true }));
}

describe("StepUpHost", () => {
  it("handles TOTP verification, cancellation, and abort while ignoring overlapping prompts", async () => {
    mocks.stepUp.mockResolvedValue({ verifiedAt: "2026-12-28T00:00:00Z", maxAgeSecs: 300 });
    const container = document.createElement("div");
    document.body.appendChild(container);
    const root: Root = createRoot(container);

    // No mounted host returns false immediately.
    const unmounted = await requestRegisteredStepUp({
      challenge: { error_code: STEP_UP_REQUIRED_CODE, action: "delete_project", max_age_secs: 300 },
      keyId: "k".repeat(43),
      signal: new AbortController().signal,
    });
    expect(unmounted).toBe(false);

    await flush(() => {
      root.render(
        <ThemeProvider theme={carnetCommunAppearance.theme}>
          <StepUpHost />
        </ThemeProvider>,
      );
    });

    const controller = new AbortController();
    let pending: Promise<boolean> | undefined;
    await flush(() => {
      pending = requestRegisteredStepUp({
        challenge: { error_code: STEP_UP_REQUIRED_CODE, action: "change_primary_email_or_password", max_age_secs: 300 },
        keyId: "k".repeat(43),
        signal: controller.signal,
      });
    });
    await waitForDialog();
    expect(document.body.textContent).toContain("Vérification récente requise");

    // Second concurrent prompt fails closed immediately.
    const overlapping = await requestRegisteredStepUp({
      challenge: { error_code: STEP_UP_REQUIRED_CODE, action: "delete_project", max_age_secs: 300 },
      keyId: "k".repeat(43),
      signal: new AbortController().signal,
    });
    expect(overlapping).toBe(false);

    const totpInput = document.body.querySelector("input[name='totp_code']");
    const form = document.body.querySelector("form");
    if (totpInput instanceof HTMLInputElement && form instanceof HTMLFormElement) {
      await flush(() => { setInputValue(totpInput, "654321"); });
      await flush(() => { form.dispatchEvent(new Event("submit", { bubbles: true, cancelable: true })); });
    }
    await expect(pending).resolves.toBe(true);
    expect(mocks.stepUp).toHaveBeenCalledWith("k".repeat(43), { kind: "totp", code: "654321" }, controller.signal);

    // Aborting caller signal settles as cancelled.
    const abortCtrl = new AbortController();
    let abortedPrompt: Promise<boolean> | undefined;
    await flush(() => {
      abortedPrompt = requestRegisteredStepUp({
        challenge: { error_code: STEP_UP_REQUIRED_CODE, action: "delete_project", max_age_secs: 300 },
        keyId: "k".repeat(43),
        signal: abortCtrl.signal,
      });
    });
    await flush(() => { abortCtrl.abort(); });
    await expect(abortedPrompt).resolves.toBe(false);

    await flush(() => { root.unmount(); });
    container.remove();
  });

  it("supports password fallback, cancel button, unmount cleanup, and stale handler unregistration", async () => {
    mocks.stepUp.mockResolvedValue({ verifiedAt: "2026-12-28T00:00:00Z", maxAgeSecs: 300 });
    const container = document.createElement("div");
    document.body.appendChild(container);
    const root: Root = createRoot(container);

    // Registering a newer handler prevents an older unregister callback from clearing it.
    const olderUnregister = registerStepUpHandler(() => Promise.resolve(false));
    const newerHandler = vi.fn(() => Promise.resolve(true));
    const newerUnregister = registerStepUpHandler(newerHandler);
    olderUnregister();
    await expect(requestRegisteredStepUp({
      challenge: { error_code: STEP_UP_REQUIRED_CODE, action: "delete_project", max_age_secs: 300 },
      keyId: "k".repeat(43),
      signal: new AbortController().signal,
    })).resolves.toBe(true);
    expect(newerHandler).toHaveBeenCalledTimes(1);
    newerUnregister();

    await flush(() => {
      root.render(
        <ThemeProvider theme={carnetCommunAppearance.theme}>
          <StepUpHost />
        </ThemeProvider>,
      );
    });

    // Password fallback verification through StepUpHost.
    const pwdController = new AbortController();
    let pwdPrompt: Promise<boolean> | undefined;
    await flush(() => {
      pwdPrompt = requestRegisteredStepUp({
        challenge: { error_code: STEP_UP_REQUIRED_CODE, action: "delete_project", max_age_secs: 300 },
        keyId: "k".repeat(43),
        signal: pwdController.signal,
      });
    });
    await waitForDialog();
    const passwordTab = Array.from(document.body.querySelectorAll("button")).find(
      (b) => b.textContent.trim() === "Mot de passe",
    );
    await flush(() => { passwordTab?.click(); });
    const emailInput = document.body.querySelector("input[name='step_up_email']");
    const pwdInput = document.body.querySelector("input[name='step_up_password']");
    const form = document.body.querySelector("form");
    if (emailInput instanceof HTMLInputElement && pwdInput instanceof HTMLInputElement && form instanceof HTMLFormElement) {
      await flush(() => {
        setInputValue(emailInput, "alice@example.invalid");
        setInputValue(pwdInput, "SecretPassword1!");
      });
      await flush(() => { form.dispatchEvent(new Event("submit", { bubbles: true, cancelable: true })); });
    }
    await expect(pwdPrompt).resolves.toBe(true);
    expect(mocks.stepUp).toHaveBeenCalledWith(
      "k".repeat(43),
      { kind: "password", email: "alice@example.invalid", password: "SecretPassword1!" },
      pwdController.signal,
    );

    // Cancel button settles false cleanly.
    let cancelledPrompt: Promise<boolean> | undefined;
    await flush(() => {
      cancelledPrompt = requestRegisteredStepUp({
        challenge: { error_code: STEP_UP_REQUIRED_CODE, action: "delete_project", max_age_secs: 300 },
        keyId: "k".repeat(43),
        signal: new AbortController().signal,
      });
    });
    await waitForDialog();
    const cancelBtn = Array.from(document.body.querySelectorAll("button")).find(
      (b) => b.textContent.trim() === "Annuler",
    );
    await flush(() => { cancelBtn?.click(); });
    await expect(cancelledPrompt).resolves.toBe(false);

    // Unmounting while a prompt is open resolves false and cleans up the listener.
    let unmountedPrompt: Promise<boolean> | undefined;
    await flush(() => {
      unmountedPrompt = requestRegisteredStepUp({
        challenge: { error_code: STEP_UP_REQUIRED_CODE, action: "delete_project", max_age_secs: 300 },
        keyId: "k".repeat(43),
        signal: new AbortController().signal,
      });
    });
    await flush(() => { root.unmount(); });
    await expect(unmountedPrompt).resolves.toBe(false);
    container.remove();
  });
});
