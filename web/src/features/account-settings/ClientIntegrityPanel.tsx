export type ClientAttestationTier =
  | "unverified_standard_browser"
  | "extension_verified_browser"
  | "tauri_desktop_verified";

export type OrganizationClientPolicy = "standard" | "strict_verified_client_required";

export interface ClientIntegrityBadgeProps {
  readonly attestation: ClientAttestationTier;
  readonly storeExtensionUrl?: string;
  readonly desktopDownloadUrl?: string;
}

export interface ClientIntegrityDegradedBannerProps {
  readonly organizationName: string;
  readonly policy: OrganizationClientPolicy;
  readonly attestation: ClientAttestationTier;
  readonly storeExtensionUrl?: string;
  readonly desktopDownloadUrl?: string;
}

export interface ClientIntegrityPolicyToggleProps {
  readonly policy: OrganizationClientPolicy;
  readonly saving?: boolean;
  readonly onChange: (next: OrganizationClientPolicy) => void;
}

const DEFAULT_STORE_URL = "https://chromewebstore.google.com";
const DEFAULT_DESKTOP_URL = "https://releases.oodhive.app/desktop";

const ATTESTATION_LABELS: Record<ClientAttestationTier, string> = {
  tauri_desktop_verified: "Code Integrity: Verified (Desktop Shell)",
  extension_verified_browser: "Code Integrity: Verified (Store Extension)",
  unverified_standard_browser: "Code Integrity: Standard",
};

/**
 * Discreet account-settings code-integrity badge (STORY-041.01 E3).
 * Never interrupts Standard browser users with blocking prompts.
 */
export function ClientIntegrityBadge({
  attestation,
  storeExtensionUrl = DEFAULT_STORE_URL,
  desktopDownloadUrl = DEFAULT_DESKTOP_URL,
}: ClientIntegrityBadgeProps) {
  const label = ATTESTATION_LABELS[attestation];

  return (
    <div
      data-testid="client-integrity-badge"
      style={{
        display: "flex",
        flexWrap: "wrap",
        alignItems: "center",
        gap: "0.75rem",
        padding: "0.75rem 1rem",
        borderRadius: "10px",
        border: "1px solid #334155",
        background: "#0f172a",
        color: "#f8fafc",
        fontSize: "0.875rem",
      }}
    >
      <strong>{label}</strong>
      {attestation === "unverified_standard_browser" && (
        <span style={{ color: "#cbd5e1" }}>
          Optional local verification:{" "}
          <a href={storeExtensionUrl} rel="noopener noreferrer" target="_blank" style={{ color: "#93c5fd" }}>
            Install Browser Verifier Extension
          </a>
          {" · "}
          <a href={desktopDownloadUrl} rel="noopener noreferrer" target="_blank" style={{ color: "#93c5fd" }}>
            Download oodhive Desktop
          </a>
        </span>
      )}
    </div>
  );
}

/**
 * Graceful read-only degraded-mode banner rendered when a strict-policy
 * organization is accessed from an unverified browser (STORY-041.02 E3).
 */
export function ClientIntegrityDegradedBanner({
  organizationName,
  policy,
  attestation,
  storeExtensionUrl = DEFAULT_STORE_URL,
  desktopDownloadUrl = DEFAULT_DESKTOP_URL,
}: ClientIntegrityDegradedBannerProps) {
  if (policy !== "strict_verified_client_required" || attestation !== "unverified_standard_browser") {
    return null;
  }

  return (
    <output
      data-testid="client-integrity-degraded-banner"
      style={{
        display: "block",
        padding: "0.875rem 1.125rem",
        borderRadius: "10px",
        border: "1px solid #f59e0b",
        background: "#451a03",
        color: "#fef3c7",
        fontSize: "0.9rem",
      }}
    >
      <strong>Read-only non-custody mode active for {organizationName}.</strong>{" "}
      This organization requires verified client integrity for Owner/Admin mutations and private custody access.
      Continue browsing in read-only mode, or upgrade with the{" "}
      <a href={storeExtensionUrl} rel="noopener noreferrer" target="_blank" style={{ color: "#fde68a" }}>
        official Web Store Verifier Extension
      </a>{" "}
      or{" "}
      <a href={desktopDownloadUrl} rel="noopener noreferrer" target="_blank" style={{ color: "#fde68a" }}>
        oodhive Desktop Shell
      </a>
      .
    </output>
  );
}

/**
 * Hive Organization Owner progressive client-integrity toggle (STORY-041.02 E2).
 * Off (`standard`) by default to preserve 100% browser compatibility.
 */
export function ClientIntegrityPolicyToggle({
  policy,
  saving = false,
  onChange,
}: ClientIntegrityPolicyToggleProps) {
  const strictEnabled = policy === "strict_verified_client_required";
  return (
    <div
      data-testid="client-integrity-policy-toggle"
      style={{ display: "flex", alignItems: "flex-start", gap: "0.625rem" }}
    >
      <input
        id="client-integrity-policy-checkbox"
        type="checkbox"
        checked={strictEnabled}
        disabled={saving}
        onChange={(event) => {
          onChange(event.target.checked ? "strict_verified_client_required" : "standard");
        }}
      />
      <label
        htmlFor="client-integrity-policy-checkbox"
        style={{ cursor: saving ? "wait" : "pointer" }}
      >
        <strong>Require verified client integrity for Owner/Admin mutations and private custody</strong>
        <br />
        <small style={{ color: "#94a3b8" }}>
          Off by default. Unverified browsers degrade gracefully to read-only non-custody mode instead of locking out members.
        </small>
      </label>
    </div>
  );
}
