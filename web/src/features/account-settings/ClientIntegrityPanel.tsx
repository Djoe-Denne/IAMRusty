import {
  Alert,
  AlertTitle,
  Checkbox,
  Chip,
  FormControlLabel,
  Link,
  Paper,
  Stack,
  Typography,
} from "@mui/material";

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

function safeExternalHttpsUrl(value: string, fallback: string): string {
  try {
    const url = new URL(value);
    if (url.protocol === "https:" && !url.username && !url.password && !url.hash) {
      return url.href;
    }
  } catch { /* Reject malformed or non-HTTPS external link targets. */ }
  return fallback;
}

const ATTESTATION_LABELS: Record<ClientAttestationTier, string> = {
  tauri_desktop_verified: "Intégrité du code : vérifiée (application Desktop)",
  extension_verified_browser: "Intégrité du code : vérifiée (extension officielle)",
  unverified_standard_browser: "Intégrité du code : navigateur standard",
};

/**
 * Read optional runtime attestation hint exposed by the MV3 verifier extension
 * or the oodhive Desktop shell, validating from `unknown` (web/AGENTS.md).
 */
export function detectClientAttestation(source: unknown = globalThis): ClientAttestationTier {
  if (typeof source === "object" && source !== null) {
    const candidate: unknown = Reflect.get(source, "__OODHIVE_CLIENT_ATTESTATION__");
    if (candidate === "tauri_desktop_verified" || candidate === "extension_verified_browser") {
      return candidate;
    }
  }
  return "unverified_standard_browser";
}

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
  const verified = attestation !== "unverified_standard_browser";
  const safeStoreUrl = safeExternalHttpsUrl(storeExtensionUrl, DEFAULT_STORE_URL);
  const safeDesktopUrl = safeExternalHttpsUrl(desktopDownloadUrl, DEFAULT_DESKTOP_URL);

  return (
    <Paper
      component="section"
      variant="outlined"
      data-testid="client-integrity-badge"
      sx={{ p: { xs: 2, sm: 3 }, bgcolor: "background.paper", color: "text.primary" }}
    >
      <Stack spacing={1.5}>
        <Typography variant="h5" component="h2">
          Intégrité du client
        </Typography>
        <Stack
          direction={{ xs: "column", sm: "row" }}
          spacing={1.5}
          sx={{ alignItems: { sm: "center" }, flexWrap: "wrap" }}
        >
          <Chip
            label={label}
            color={verified ? "primary" : "default"}
            variant={verified ? "filled" : "outlined"}
          />
          {!verified && (
            <Typography variant="body2" color="text.secondary">
              Vérification locale facultative :{" "}
              <Link href={safeStoreUrl} rel="noopener noreferrer" target="_blank">
                installer l’extension de vérification
              </Link>
              {" · "}
              <Link href={safeDesktopUrl} rel="noopener noreferrer" target="_blank">
                télécharger oodhive Desktop
              </Link>
            </Typography>
          )}
        </Stack>
      </Stack>
    </Paper>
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
  const safeStoreUrl = safeExternalHttpsUrl(storeExtensionUrl, DEFAULT_STORE_URL);
  const safeDesktopUrl = safeExternalHttpsUrl(desktopDownloadUrl, DEFAULT_DESKTOP_URL);

  return (
    <Alert
      severity="warning"
      role="status"
      data-testid="client-integrity-degraded-banner"
    >
      <AlertTitle>Mode lecture seule actif pour {organizationName}</AlertTitle>
      Cette organisation exige un client vérifié pour les actions d’administration et l’accès aux clés privées.
      Tu peux continuer en lecture seule ou utiliser{" "}
      <Link href={safeStoreUrl} rel="noopener noreferrer" target="_blank">
        l’extension officielle de vérification
      </Link>
      {" ou "}
      <Link href={safeDesktopUrl} rel="noopener noreferrer" target="_blank">
        oodhive Desktop
      </Link>
      .
    </Alert>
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
    <Paper
      component="section"
      variant="outlined"
      data-testid="client-integrity-policy-toggle"
      sx={{ p: { xs: 2, sm: 3 }, bgcolor: "background.paper", color: "text.primary" }}
    >
      <Stack spacing={1}>
        <Typography variant="h5" component="h2">
          Politique d’intégrité client
        </Typography>
        <FormControlLabel
          control={
            <Checkbox
              checked={strictEnabled}
              disabled={saving}
              onChange={(event) => {
                onChange(event.target.checked ? "strict_verified_client_required" : "standard");
              }}
            />
          }
          label="Exiger un client vérifié pour les actions d’administration et les clés privées"
        />
        <Typography variant="body2" color="text.secondary">
          Désactivé par défaut. Les navigateurs standards passent en lecture seule hors coffre au lieu de bloquer les membres.
        </Typography>
      </Stack>
    </Paper>
  );
}
