import {
  Alert,
  Dialog,
  DialogActions,
  DialogContent,
  DialogTitle,
  Stack,
  TextField,
  Typography,
} from "@mui/material";
import { useId, useState, type SyntheticEvent } from "react";
import { ActionButton } from "../../shared/ui/ActionButton";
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
  delete_or_archive_organization: "Supprimer ou archiver l’organisation",
  organization_custody_change: "Modifier le chiffrement de l’organisation",
  make_project_public: "Rendre le projet public",
  enterprise_directory_mutation: "Modifier le SSO ou l’annuaire d’entreprise",
  change_primary_email_or_password: "Modifier l’adresse e-mail principale ou le mot de passe",
  change_mfa_or_recovery_factors: "Modifier la double authentification ou la récupération",
};

/**
 * Inline Passkey/WebAuthn (primary) and TOTP (fallback) step-up dialog rendered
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
  const titleId = useId();
  const totpInputId = useId();
  const [method, setMethod] = useState<StepUpMethod>(passkeyAvailable ? "passkey" : "totp");
  const [totpCode, setTotpCode] = useState("");
  const [submitting, setSubmitting] = useState(false);
  const [errorMessage, setErrorMessage] = useState<string | null>(null);

  if (!challenge) return null;

  const actionLabel = ACTION_LABELS[challenge.action] ?? "Confirmer cette action sensible";
  const maxMinutes = Math.max(1, Math.floor(challenge.max_age_secs / 60));

  async function handlePasskey() {
    setSubmitting(true);
    setErrorMessage(null);
    try {
      await onVerifyPasskey();
    } catch {
      setErrorMessage(
        "Impossible de terminer la vérification par clé d’accès. Réessaie ou utilise un code d’authentification.",
      );
    } finally {
      setSubmitting(false);
    }
  }

  async function handleTotpSubmit(event: SyntheticEvent<HTMLFormElement>) {
    event.preventDefault();
    const trimmed = totpCode.trim();
    if (!/^\d{6}$/.test(trimmed)) {
      setErrorMessage("Saisis le code à 6 chiffres fourni par ton application d’authentification.");
      return;
    }
    setSubmitting(true);
    setErrorMessage(null);
    try {
      await onVerifyTotp(trimmed);
      setTotpCode("");
    } catch {
      setErrorMessage("Code d’authentification invalide. Réessaie.");
    } finally {
      setSubmitting(false);
    }
  }

  return (
    <Dialog
      open
      onClose={submitting ? undefined : onCancel}
      aria-labelledby={titleId}
      fullWidth
      maxWidth="xs"
      slotProps={{
        paper: {
          variant: "outlined",
          sx: {
            bgcolor: "background.paper",
            backgroundImage: "none",
            color: "text.primary",
          },
        },
      }}
    >
      <DialogTitle id={titleId} data-testid="step-up-modal">
        Vérification récente requise
      </DialogTitle>
      <DialogContent>
        <Stack spacing={2.5} sx={{ pt: 0.5 }}>
          <Typography color="text.secondary">
            <strong>{actionLabel}</strong> exige une vérification datant de moins de {maxMinutes} minutes.
            Les informations déjà saisies dans ton formulaire restent conservées.
          </Typography>

          <Stack direction={{ xs: "column", sm: "row" }} spacing={1}>
            {passkeyAvailable && (
              <ActionButton
                emphasis={method === "passkey" ? "primary" : "secondary"}
                aria-pressed={method === "passkey"}
                onClick={() => {
                  setMethod("passkey");
                  setErrorMessage(null);
                }}
              >
                Clé d’accès (Passkey)
              </ActionButton>
            )}
            <ActionButton
              emphasis={method === "totp" ? "primary" : "secondary"}
              aria-pressed={method === "totp"}
              onClick={() => {
                setMethod("totp");
                setErrorMessage(null);
              }}
            >
              Code d’authentification
            </ActionButton>
          </Stack>

          {method === "passkey" && passkeyAvailable ? (
            <ActionButton
              disabled={submitting}
              onClick={() => { void handlePasskey(); }}
            >
              {submitting ? "Vérification en cours…" : "Vérifier avec une clé d’accès"}
            </ActionButton>
          ) : (
            <Stack
              component="form"
              spacing={2}
              onSubmit={(event) => { void handleTotpSubmit(event); }}
              aria-busy={submitting}
            >
              <TextField
                id={totpInputId}
                name="totp_code"
                label="Code à 6 chiffres"
                fullWidth
                disabled={submitting}
                value={totpCode}
                onChange={(event) => { setTotpCode(event.target.value); }}
                slotProps={{
                  htmlInput: {
                    inputMode: "numeric",
                    autoComplete: "one-time-code",
                    maxLength: 6,
                  },
                }}
              />
              <ActionButton type="submit" disabled={submitting}>
                {submitting ? "Vérification…" : "Confirmer et continuer"}
              </ActionButton>
            </Stack>
          )}

          {errorMessage && (
            <Alert severity="error" role="alert">
              {errorMessage}
            </Alert>
          )}
        </Stack>
      </DialogContent>
      <DialogActions sx={{ px: 3, pb: 2 }}>
        <ActionButton emphasis="quiet" onClick={onCancel} disabled={submitting}>
          Annuler
        </ActionButton>
      </DialogActions>
    </Dialog>
  );
}
