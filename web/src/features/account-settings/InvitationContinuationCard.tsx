import { Alert, Box, Divider, Paper, Stack, TextField, Typography } from "@mui/material";
import { useId, useState, type SyntheticEvent } from "react";
import { ActionButton } from "../../shared/ui/ActionButton";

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
  const titleId = useId();
  const emailInputId = useId();
  const [email, setEmail] = useState(invitedEmailHint);
  const [busy, setBusy] = useState(false);
  const [statusMessage, setStatusMessage] = useState<string | null>(null);
  const [errorMessage, setErrorMessage] = useState<string | null>(null);

  async function handleAddAndVerify(event: SyntheticEvent<HTMLFormElement>) {
    event.preventDefault();
    const trimmed = email.trim();
    if (!trimmed.includes("@")) {
      setErrorMessage("Saisis l’adresse e-mail invitée pour l’ajouter et la vérifier sur ce compte.");
      return;
    }
    setBusy(true);
    setErrorMessage(null);
    setStatusMessage(null);
    try {
      await onLinkAndVerifyEmail(trimmed);
      setStatusMessage(
        "E-mail de vérification envoyé. Confirme le lien pour finaliser automatiquement l’acceptation de ton invitation.",
      );
    } catch {
      setErrorMessage("Impossible de lancer la vérification maintenant. Réessaie ou change de compte.");
    } finally {
      setBusy(false);
    }
  }

  return (
    <Paper
      component="section"
      variant="outlined"
      aria-labelledby={titleId}
      data-testid="invitation-continuation-card"
      sx={{ p: { xs: 2, sm: 3 }, bgcolor: "background.paper", color: "text.primary" }}
    >
      <Stack spacing={2}>
        <Typography id={titleId} variant="h5" component="h2">
          Cette invitation est liée à une autre adresse e-mail
        </Typography>
        <Typography color="text.secondary">
          Tu es connecté en tant que <strong>@{currentHandle}</strong>
          {organizationName ? ` pour ouvrir une invitation vers ${organizationName}` : ""}.
          Pour protéger les invitations contre le détournement de lien, vérifie l’adresse invitée sur ton compte
          actuel ou change de compte.
        </Typography>

        <Stack
          component="form"
          spacing={2}
          onSubmit={(event) => { void handleAddAndVerify(event); }}
          aria-busy={busy}
        >
          <TextField
            id={emailInputId}
            name="invited-email"
            type="email"
            fullWidth
            required
            disabled={busy}
            label="Adresse e-mail invitée"
            placeholder="nom@entreprise.com"
            value={email}
            onChange={(event) => { setEmail(event.target.value); }}
            slotProps={{ inputLabel: { required: false } }}
          />
          <Box>
            <ActionButton type="submit" disabled={busy}>
              {busy ? "Envoi en cours…" : `Ajouter et vérifier sur @${currentHandle}`}
            </ActionButton>
          </Box>
        </Stack>

        {statusMessage && (
          <Alert severity="success" role="status">
            {statusMessage}
          </Alert>
        )}
        {errorMessage && (
          <Alert severity="error" role="alert">
            {errorMessage}
          </Alert>
        )}

        <Divider />
        <Box>
          <ActionButton emphasis="secondary" onClick={onSwitchAccount} disabled={busy}>
            Changer de compte ou créer un compte professionnel
          </ActionButton>
        </Box>
      </Stack>
    </Paper>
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
