import { useState, type SyntheticEvent } from "react";
import type { StepUpChallengeInfo } from "./dpopPayload";

export type StepUpMethod = "passkey" | "totp";

export interface StepUpModalProps {
  readonly challenge: StepUpChallengeInfo | null;
  readonly passkeyAvailable: boolean;
  readonly onVerifyPasskey: () => Promise<void>;
  readonly onVerifyTotp: (code: string) => Promise<void>;
  readonly onCancel: () => void;
}

const ACTION_LABELS: Record<string, string> = {
  delete_or_archive_organization: "Delete or archive organization",
  organization_custody_change: "Modify organization encryption custody",
  make_project_public: "Make project public",
  enterprise_directory_mutation: "Modify enterprise SSO or directory",
  change_primary_email_or_password: "Change primary email or password",
  change_mfa_or_recovery_factors: "Modify MFA or recovery factors",
};

/**
 * Inline Passkey/WebAuthn (primary) and TOTP (fallback) step-up sheet rendered
 * without unmounting the underlying form when a high-blast-radius mutation returns
 * `403 step_up_required` (STORY-039.01 E2).
 */
export function StepUpModal({
  challenge,
  passkeyAvailable,
  onVerifyPasskey,
  onVerifyTotp,
  onCancel,
}: StepUpModalProps) {
  const [method, setMethod] = useState<StepUpMethod>(passkeyAvailable ? "passkey" : "totp");
  const [totpCode, setTotpCode] = useState("");
  const [submitting, setSubmitting] = useState(false);
  const [errorMessage, setErrorMessage] = useState<string | null>(null);

  if (!challenge) return null;

  const actionLabel = ACTION_LABELS[challenge.action] ?? "Confirm sensitive action";

  async function handlePasskey() {
    setSubmitting(true);
    setErrorMessage(null);
    try {
      await onVerifyPasskey();
    } catch {
      setErrorMessage("Passkey verification could not be completed. Try again or use an authenticator code.");
    } finally {
      setSubmitting(false);
    }
  }

  async function handleTotpSubmit(event: SyntheticEvent<HTMLFormElement>) {
    event.preventDefault();
    const trimmed = totpCode.trim();
    if (!/^\d{6}$/.test(trimmed)) {
      setErrorMessage("Enter the 6-digit code from your authenticator app.");
      return;
    }
    setSubmitting(true);
    setErrorMessage(null);
    try {
      await onVerifyTotp(trimmed);
      setTotpCode("");
    } catch {
      setErrorMessage("Invalid authenticator code. Please try again.");
    } finally {
      setSubmitting(false);
    }
  }

  return (
    <dialog
      open
      aria-modal="true"
      aria-labelledby="step-up-modal-title"
      data-testid="step-up-modal"
      style={{
        position: "fixed",
        inset: 0,
        width: "100%",
        height: "100%",
        border: "none",
        margin: 0,
        display: "flex",
        alignItems: "center",
        justifyContent: "center",
        background: "rgba(15, 23, 42, 0.68)",
        zIndex: 1000,
        padding: "1rem",
      }}
    >
      <div
        style={{
          background: "#0f172a",
          color: "#f8fafc",
          border: "1px solid #334155",
          borderRadius: "12px",
          maxWidth: "420px",
          width: "100%",
          padding: "1.5rem",
        }}
      >
        <h2 id="step-up-modal-title" style={{ margin: "0 0 0.5rem 0", fontSize: "1.125rem" }}>
          Fresh verification required
        </h2>
        <p style={{ margin: "0 0 1rem 0", color: "#cbd5e1", fontSize: "0.9rem" }}>
          {actionLabel} requires verification within the last {Math.floor(challenge.max_age_secs / 60)} minutes.
          Your current form inputs remain preserved.
        </p>

        <div style={{ display: "flex", gap: "0.5rem", marginBottom: "1rem" }}>
          {passkeyAvailable && (
            <button
              type="button"
              onClick={() => {
                setMethod("passkey");
                setErrorMessage(null);
              }}
              aria-pressed={method === "passkey"}
            >
              Passkey / Touch ID
            </button>
          )}
          <button
            type="button"
            onClick={() => {
              setMethod("totp");
              setErrorMessage(null);
            }}
            aria-pressed={method === "totp"}
          >
            Authenticator code
          </button>
        </div>

        {method === "passkey" && passkeyAvailable ? (
          <div>
            <button type="button" disabled={submitting} onClick={() => { void handlePasskey(); }}>
              {submitting ? "Verifying passkey..." : "Verify with Passkey"}
            </button>
          </div>
        ) : (
          <form onSubmit={(event) => { void handleTotpSubmit(event); }}>
            <label htmlFor="step-up-totp-input" style={{ display: "block", marginBottom: "0.25rem" }}>
              6-digit authenticator code
            </label>
            <input
              id="step-up-totp-input"
              name="totp_code"
              type="text"
              inputMode="numeric"
              autoComplete="one-time-code"
              maxLength={6}
              value={totpCode}
              onChange={(event) => { setTotpCode(event.target.value); }}
            />
            <button type="submit" disabled={submitting} style={{ marginLeft: "0.5rem" }}>
              {submitting ? "Verifying..." : "Confirm & continue"}
            </button>
          </form>
        )}

        {errorMessage && (
          <p role="alert" style={{ color: "#fca5a5", marginTop: "0.75rem", fontSize: "0.875rem" }}>
            {errorMessage}
          </p>
        )}

        <div style={{ marginTop: "1rem", textAlign: "right" }}>
          <button type="button" onClick={onCancel} disabled={submitting}>
            Cancel
          </button>
        </div>
      </div>
    </dialog>
  );
}
