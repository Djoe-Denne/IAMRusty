import { describe, expect, it } from "vitest";
import { failureMessage } from "./TotpSettings";

describe("TOTP failure messages", () => {
  it("gives enrollment_not_found precedence over the action", () => {
    expect(failureMessage("enrollment_not_found", "begin")).toBe("Cette configuration n’est plus disponible.");
    expect(failureMessage("enrollment_not_found", "cancel")).toBe("Cette configuration n’est plus disponible.");
  });

  it("maps cancellation to its exact message", () => {
    expect(failureMessage(undefined, "cancel")).toBe("Annulation non confirmée.");
  });

  it("maps confirmation to its exact message", () => {
    expect(failureMessage("invalid_totp_confirmation", "confirm")).toBe("Activation non confirmée.");
  });

  it("uses the begin fallback for other actions and reasons", () => {
    expect(failureMessage(undefined, "begin")).toBe("Impossible de démarrer la configuration.");
    expect(failureMessage("another_reason", "begin")).toBe("Impossible de démarrer la configuration.");
  });
});
