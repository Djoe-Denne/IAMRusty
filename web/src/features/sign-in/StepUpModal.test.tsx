// @vitest-environment happy-dom
import { act } from "react";
import { createRoot, type Root } from "react-dom/client";
import { describe, expect, it, vi } from "vitest";
import { STEP_UP_REQUIRED_CODE } from "./dpopPayload";
import { StepUpModal } from "./StepUpModal";

Reflect.set(globalThis, "IS_REACT_ACT_ENVIRONMENT", true);

async function flush(action: () => void) {
  await act(async () => {
    action();
    await Promise.resolve();
  });
}

function setInputValue(input: HTMLInputElement, value: string) {
  const desc = Object.getOwnPropertyDescriptor(HTMLInputElement.prototype, "value");
  const setter: unknown = desc ? Reflect.get(desc, "set") : undefined;
  if (typeof setter === "function") Reflect.apply(setter, input, [value]);
  input.dispatchEvent(new Event("input", { bubbles: true }));
}

describe("StepUpModal", () => {
  it("supports Passkey primary and TOTP fallback verification while preserving caller form state", async () => {
    const onVerifyPasskey = vi.fn(() => Promise.resolve());
    const onVerifyTotp = vi.fn(() => Promise.resolve());
    const onCancel = vi.fn();

    const container = document.createElement("div");
    document.body.appendChild(container);
    const root: Root = createRoot(container);

    const challenge = {
      error_code: STEP_UP_REQUIRED_CODE,
      action: "delete_or_archive_organization",
      max_age_secs: 300,
    } as const;

    await flush(() => {
      root.render(
        <StepUpModal
          challenge={challenge}
          passkeyAvailable={true}
          onVerifyPasskey={onVerifyPasskey}
          onVerifyTotp={onVerifyTotp}
          onCancel={onCancel}
        />,
      );
    });

    expect(container.textContent).toContain("Delete or archive organization");
    const passkeyBtn = Array.from(container.querySelectorAll("button")).find(
      b => b.textContent.includes("Verify with Passkey"),
    );
    expect(passkeyBtn).toBeDefined();
    await flush(() => { passkeyBtn?.click(); });
    expect(onVerifyPasskey).toHaveBeenCalledTimes(1);

    // Switch to TOTP fallback, test invalid code validation, then valid 6-digit submit.
    const totpTab = Array.from(container.querySelectorAll("button")).find(
      b => b.textContent.includes("Authenticator code"),
    );
    await flush(() => { totpTab?.click(); });
    const input = container.querySelector("input[name='totp_code']");
    expect(input).toBeInstanceOf(HTMLInputElement);
    const form = container.querySelector("form");
    expect(form).toBeInstanceOf(HTMLFormElement);

    if (input instanceof HTMLInputElement && form instanceof HTMLFormElement) {
      await flush(() => { setInputValue(input, "123"); });
      await flush(() => { form.dispatchEvent(new Event("submit", { bubbles: true, cancelable: true })); });
      expect(container.textContent).toContain("6-digit");
      expect(onVerifyTotp).not.toHaveBeenCalled();

      await flush(() => { setInputValue(input, "654321"); });
      await flush(() => { form.dispatchEvent(new Event("submit", { bubbles: true, cancelable: true })); });
      expect(onVerifyTotp).toHaveBeenCalledWith("654321");
    }

    const cancelBtn = Array.from(container.querySelectorAll("button")).find(
      b => b.textContent.trim() === "Cancel",
    );
    await flush(() => { cancelBtn?.click(); });
    expect(onCancel).toHaveBeenCalledTimes(1);

    await flush(() => { root.unmount(); });
    container.remove();
  });
});
