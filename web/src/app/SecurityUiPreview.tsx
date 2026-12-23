import { Box, Container, Paper, Stack, Typography } from "@mui/material";
import { ThemeProvider } from "@mui/material/styles";
import { useState } from "react";
import {
  ClientIntegrityBadge,
  ClientIntegrityDegradedBanner,
  ClientIntegrityPolicyToggle,
  type ClientAttestationTier,
  type OrganizationClientPolicy,
} from "../features/account-settings/ClientIntegrityPanel";
import { InvitationContinuationCard } from "../features/account-settings/InvitationContinuationCard";
import { STEP_UP_REQUIRED_CODE, type StepUpChallengeInfo } from "../features/sign-in/dpopPayload";
import { StepUpModal } from "../features/sign-in/StepUpModal";
import { ActionButton } from "../shared/ui/ActionButton";
import { uiAppearances, type UiAppearance } from "../shared/ui/appearance";

const ATTESTATION_OPTIONS: readonly { value: ClientAttestationTier; label: string }[] = [
  { value: "unverified_standard_browser", label: "Standard" },
  { value: "extension_verified_browser", label: "Extension MV3" },
  { value: "tauri_desktop_verified", label: "Desktop" },
];

const SAMPLE_CHALLENGE: StepUpChallengeInfo = {
  error_code: STEP_UP_REQUIRED_CODE,
  action: "organization_custody_change",
  max_age_secs: 300,
};

function SecurityProfileColumn({ appearance }: Readonly<{ appearance: UiAppearance }>) {
  const [attestation, setAttestation] = useState<ClientAttestationTier>("unverified_standard_browser");
  const [policy, setPolicy] = useState<OrganizationClientPolicy>("strict_verified_client_required");
  const [challengeOpen, setChallengeOpen] = useState(false);
  const [statusMessage, setStatusMessage] = useState("");

  const headingId = `security-appearance-${appearance.id}`;

  return (
    <ThemeProvider theme={appearance.theme}>
      <Paper
        component="section"
        aria-labelledby={headingId}
        variant="outlined"
        data-appearance={appearance.id}
        sx={{
          bgcolor: "background.default",
          color: "text.primary",
          colorScheme: appearance.theme.palette.mode,
          p: { xs: 2, sm: 3 },
        }}
      >
        <Stack spacing={2.5}>
          <Box>
            <Typography id={headingId} component="h2" variant="h2" sx={{ fontSize: { xs: "1.5rem", sm: "1.875rem" } }}>
              {appearance.name}
            </Typography>
            <Typography color="text.secondary">{appearance.description}</Typography>
          </Box>

          <Stack spacing={1}>
            <Typography component="p" variant="subtitle2" color="text.secondary">
              Simulation d’attestation client
            </Typography>
            <Stack direction="row" spacing={1} useFlexGap sx={{ flexWrap: "wrap" }}>
              {ATTESTATION_OPTIONS.map((option) => (
                <ActionButton
                  key={option.value}
                  emphasis={attestation === option.value ? "primary" : "secondary"}
                  aria-pressed={attestation === option.value}
                  onClick={() => { setAttestation(option.value); }}
                >
                  {option.label}
                </ActionButton>
              ))}
            </Stack>
          </Stack>

          <ClientIntegrityBadge attestation={attestation} />

          <ClientIntegrityDegradedBanner
            organizationName="Acme Fortress"
            policy={policy}
            attestation={attestation}
          />

          <ClientIntegrityPolicyToggle
            policy={policy}
            onChange={(next) => {
              setPolicy(next);
              setStatusMessage(
                next === "strict_verified_client_required"
                  ? "Politique stricte activée (exemple local)."
                  : "Politique standard rétablie (exemple local).",
              );
            }}
          />

          <InvitationContinuationCard
            currentHandle="alice"
            invitedEmailHint="alice@entreprise.example"
            organizationName="Acme Fortress"
            onLinkAndVerifyEmail={async (email) => {
              await Promise.resolve();
              setStatusMessage(`Lien de vérification simulé envoyé à ${email}.`);
            }}
            onSwitchAccount={() => {
              setStatusMessage("Redirection vers changement de compte (exemple local).");
            }}
          />

          <Paper variant="outlined" sx={{ p: { xs: 2, sm: 3 }, bgcolor: "background.paper" }}>
            <Stack spacing={1.5}>
              <Typography variant="h5" component="h3">
                Vérification fraîche (Step-Up MFA)
              </Typography>
              <Typography variant="body2" color="text.secondary">
                Déclenchée sur les 6 mutations à fort impact quand le dernier facteur fort date de plus de 5 minutes.
              </Typography>
              <Box>
                <ActionButton onClick={() => { setChallengeOpen(true); }}>
                  Tester la modale Step-Up ({appearance.name})
                </ActionButton>
              </Box>
            </Stack>
          </Paper>

          {statusMessage && (
            <Typography role="status" variant="body2" color="text.secondary">
              {statusMessage}
            </Typography>
          )}

          <StepUpModal
            challenge={challengeOpen ? SAMPLE_CHALLENGE : null}
            passkeyAvailable={true}
            onVerifyPasskey={async () => {
              await Promise.resolve();
              setChallengeOpen(false);
              setStatusMessage("Clé d’accès vérifiée (exemple local).");
            }}
            onVerifyTotp={async (code) => {
              await Promise.resolve();
              setChallengeOpen(false);
              setStatusMessage(`Code TOTP ${code} accepté (exemple local).`);
            }}
            onCancel={() => { setChallengeOpen(false); }}
          />
        </Stack>
      </Paper>
    </ThemeProvider>
  );
}

/**
 * Development-only multi-profile preview of the security UI components across
 * all three approved oodhive appearances (Carnet commun, Forge ouverte, Agora).
 * Excluded from production builds (`import.meta.env.DEV`).
 */
export function SecurityUiPreview() {
  return (
    <Container lang="fr" component="main" maxWidth="xl" sx={{ py: { xs: 3, sm: 5 } }}>
      <Stack spacing={3}>
        <Box component="header">
          <Typography component="p" variant="overline" color="text.secondary">
            oodhive · Aperçu sécurité (développement uniquement — données simulées)
          </Typography>
          <Typography component="h1" variant="h3" gutterBottom>
            Écrans sécurité dans les trois apparences
          </Typography>
          <Typography color="text.secondary">
            Mêmes composants Material UI et mêmes tokens partagés dans Carnet commun, Forge ouverte et Agora.
          </Typography>
        </Box>
        <Box
          sx={{
            display: "grid",
            gap: 2,
            gridTemplateColumns: { xs: "minmax(0, 1fr)", lg: "repeat(3, minmax(0, 1fr))" },
            alignItems: "start",
          }}
        >
          {uiAppearances.map((appearance) => (
            <SecurityProfileColumn key={appearance.id} appearance={appearance} />
          ))}
        </Box>
      </Stack>
    </Container>
  );
}
