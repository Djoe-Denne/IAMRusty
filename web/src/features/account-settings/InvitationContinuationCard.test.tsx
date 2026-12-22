// @vitest-environment happy-dom
import { act } from "react";
import { createRoot, type Root } from "react-dom/client";
import { describe, expect, it, vi } from "vitest";
import {
  EMAIL_MISMATCH_CODE,
  InvitationContinuationCard,
  normalizeDirectHandle,
} from "./InvitationContinuationCard";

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

describe("STORY-038.02 direct @handle and cross-account email-linking continuation", () => {
  it("normalizes valid @handle targets and rejects invalid or email inputs", () => {
    expect(normalizeDirectHandle("@Alice.Dev")).toBe("alice.dev");
    expect(normalizeDirectHandle("bob_42")).toBe("bob_42");
    expect(normalizeDirectHandle("  @charlie-ops  ")).toBe("charlie-ops");
    expect(normalizeDirectHandle("ab")).toBeNull();
    expect(normalizeDirectHandle("user@company.com")).toBeNull();
    expect(normalizeDirectHandle("-badstart")).toBeNull();
    expect(normalizeDirectHandle("")).toBeNull();
    expect(EMAIL_MISMATCH_CODE).toBe("email_mismatch_requires_linking");
  });

  it("renders both guided continuation paths and triggers verification or account switch", async () => {
    const onLinkAndVerifyEmail = vi.fn(() => Promise.resolve());
    const onSwitchAccount = vi.fn();
    const container = document.createElement("div");
    document.body.appendChild(container);
    const root: Root = createRoot(container);

    await flush(() => {
      root.render(
        <InvitationContinuationCard
          currentHandle="alice"
          organizationName="Acme Corp"
          onLinkAndVerifyEmail={onLinkAndVerifyEmail}
          onSwitchAccount={onSwitchAccount}
        />,
      );
    });

    expect(container.textContent).toContain("@alice");
    expect(container.textContent).toContain("Acme Corp");
    const input = container.querySelector("#link-invited-email");
    const form = container.querySelector("form");
    expect(input).toBeInstanceOf(HTMLInputElement);
    expect(form).toBeInstanceOf(HTMLFormElement);

    if (input instanceof HTMLInputElement && form instanceof HTMLFormElement) {
      await flush(() => { setInputValue(input, "alice@company.com"); });
      await flush(() => { form.dispatchEvent(new Event("submit", { bubbles: true, cancelable: true })); });
      expect(onLinkAndVerifyEmail).toHaveBeenCalledWith("alice@company.com");
      expect(container.textContent).toContain("Verification email sent");
    }

    const switchBtn = Array.from(container.querySelectorAll("button")).find(
      b => b.textContent.includes("Switch account"),
    );
    await flush(() => { switchBtn?.click(); });
    expect(onSwitchAccount).toHaveBeenCalledTimes(1);

    await flush(() => { root.unmount(); });
    container.remove();
  });
});
