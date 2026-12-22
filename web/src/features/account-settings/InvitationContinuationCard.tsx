import { useState, type SyntheticEvent } from "react";

export const EMAIL_MISMATCH_CODE = "email_mismatch_requires_linking";

export interface InvitationContinuationCardProps {
  readonly currentHandle: string;
  readonly invitedEmailHint?: string;
  readonly organizationName?: string;
  readonly onLinkAndVerifyEmail: (email: string) => Promise<void>;
  readonly onSwitchAccount: () => void;
}

/**
 * Guided cross-account email-linking continuation card shown when
 * `accept_invitation` returns `email_mismatch_requires_linking` (STORY-038.02 E2).
 * Never exposes whether another account exists or holds the invited address.
 */
export function InvitationContinuationCard({
  currentHandle,
  invitedEmailHint = "",
  organizationName,
  onLinkAndVerifyEmail,
  onSwitchAccount,
}: InvitationContinuationCardProps) {
  const [email, setEmail] = useState(invitedEmailHint);
  const [busy, setBusy] = useState(false);
  const [statusMessage, setStatusMessage] = useState<string | null>(null);
  const [errorMessage, setErrorMessage] = useState<string | null>(null);

  async function handleAddAndVerify(event: SyntheticEvent<HTMLFormElement>) {
    event.preventDefault();
    const trimmed = email.trim();
    if (!trimmed.includes("@")) {
      setErrorMessage("Enter the invited email address to add and verify on this account.");
      return;
    }
    setBusy(true);
    setErrorMessage(null);
    setStatusMessage(null);
    try {
      await onLinkAndVerifyEmail(trimmed);
      setStatusMessage("Verification email sent. Confirm the link to finish accepting your invitation automatically.");
    } catch {
      setErrorMessage("Could not start email verification right now. Please try again or switch accounts.");
    } finally {
      setBusy(false);
    }
  }

  return (
    <section
      aria-labelledby="invitation-mismatch-title"
      data-testid="invitation-continuation-card"
      style={{
        border: "1px solid #334155",
        borderRadius: "12px",
        padding: "1.25rem",
        maxWidth: "520px",
        background: "#0f172a",
        color: "#f8fafc",
      }}
    >
      <h2 id="invitation-mismatch-title" style={{ margin: "0 0 0.5rem 0", fontSize: "1.1rem" }}>
        This invitation is bound to a different email address
      </h2>
      <p style={{ margin: "0 0 1rem 0", color: "#cbd5e1", fontSize: "0.9rem" }}>
        You are signed in as <strong>@{currentHandle}</strong>
        {organizationName ? ` while opening an invitation to ${organizationName}` : ""}.
        To keep invitations safe from link hijacking, verify the invited email on your current account or switch accounts.
      </p>

      <form onSubmit={(event) => { void handleAddAndVerify(event); }} style={{ marginBottom: "1rem" }}>
        <label htmlFor="link-invited-email" style={{ display: "block", marginBottom: "0.25rem" }}>
          Add and verify this invited email on @{currentHandle}
        </label>
        <div style={{ display: "flex", gap: "0.5rem" }}>
          <input
            id="link-invited-email"
            type="email"
            value={email}
            onChange={(event) => { setEmail(event.target.value); }}
            placeholder="name@company.com"
            required
          />
          <button type="submit" disabled={busy}>
            {busy ? "Starting verification..." : `Add & verify on @${currentHandle}`}
          </button>
        </div>
      </form>

      {statusMessage && (
        <output style={{ display: "block", color: "#86efac", fontSize: "0.875rem", marginBottom: "0.75rem" }}>
          {statusMessage}
        </output>
      )}
      {errorMessage && (
        <p role="alert" style={{ color: "#fca5a5", fontSize: "0.875rem", marginBottom: "0.75rem" }}>
          {errorMessage}
        </p>
      )}

      <div style={{ borderTop: "1px solid #1e293b", paddingTop: "0.75rem" }}>
        <button type="button" onClick={onSwitchAccount} disabled={busy}>
          Switch account / create a dedicated work account
        </button>
      </div>
    </section>
  );
}

/**
 * Normalize and validate an `@handle` invitation target (STORY-038.02 E1).
 */
export function normalizeDirectHandle(input: string): string | null {
  const trimmed = input.trim();
  const bare = trimmed.startsWith("@") ? trimmed.slice(1) : trimmed;
  if (bare.length < 3 || bare.length > 64 || !/^[a-zA-Z0-9][a-zA-Z0-9._-]*$/.test(bare)) {
    return null;
  }
  return bare.toLowerCase();
}
