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

export type StepUpMethod = "passkey" | "totp" | "password";

export interface StepUpModalProps {
  readonly challenge: StepUpChallengeInfo | null;
  readonly passkeyAvailable: boolean;
  readonly onVerifyPasskey?: (() => Promise<void>) | undefined;
  readonly onVerifyTotp: (code: string) => Promise<void>;
  readonly onVerifyPassword?: ((email: string, password: string) => Promise<void>) | undefined;
  readonly defaultEmail?: string | undefined;
  readonly onCancel: () => void;
}

const ACTION_LABELS: ReadonlyMap<string, string> = new Map([
  ["delete_or_archive_organization", "Supprimer ou archiver l’organisation"],
  ["organization_custody_change", "Modifier le chiffrement de l’organisation"],
  ["make_project_public", "Rendre le projet public"],
  ["delete_project", "Supprimer le projet"],
  ["transfer_project_ownership", "Transférer la propriété du projet"],
  ["elevate_organization_role", "Élever un rôle d’organisation"],
  ["enterprise_directory_mutation", "Modifier le SSO ou l’annuaire d’entreprise"],
  ["change_primary_email_or_password", "Modifier l’adresse e-mail principale ou le mot de passe"],
  ["change_mfa_or_recovery_factors", "Modifier la double authentification ou la récupération"],
  ["suspend_or_delete_account", "Suspendre ou supprimer le compte"],
]);

function StepUpDialogBody({
  challenge,
  passkeyAvailable,
  onVerifyPasskey,
  onVerifyTotp,
  onVerifyPassword,
  defaultEmail,
  onCancel,
}: Omit<StepUpModalProps, "challenge"> & { readonly challenge: StepUpChallengeInfo }) {
  const titleId = useId();
  const totpInputId = useId();
  const emailInputId = useId();
  const passwordInputId = useId();
  const canUsePasskey = passkeyAvailable && onVerifyPasskey !== undefined;
  const [method, setMethod] = useState<StepUpMethod>(canUsePasskey ? "passkey" : "totp");
  const [totpCode, setTotpCode] = useState("");
  const [email, setEmail] = useState(defaultEmail ?? "");
  const [password, setPassword] = useState("");
  const [submitting, setSubmitting] = useState(false);
  const [errorMessage, setErrorMessage] = useState<string | null>(null);

  const actionLabel = ACTION_LABELS.get(challenge.action) ?? "Confirmer cette action sensible";
  const maxMinutes = Math.max(1, Math.floor(challenge.max_age_secs / 60));

  async function handlePasskey(verify: () => Promise<void>) {
    setSubmitting(true);
    setErrorMessage(null);
    try {
      await verify();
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

  async function handlePasswordSubmit(event: SyntheticEvent<HTMLFormElement>) {
    event.preventDefault();
    if (!onVerifyPassword) return;
    const trimmedEmail = email.trim();
    if (!trimmedEmail || !password.trim()) {
      setErrorMessage("Saisis ton adresse e-mail et ton mot de passe actuel.");
      return;
    }
    setSubmitting(true);
    setErrorMessage(null);
    try {
      await onVerifyPassword(trimmedEmail, password);
      setPassword("");
    } catch {
      setPassword("");
      setErrorMessage("Identifiants invalides ou vérification par code requise.");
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

          <Stack direction={{ xs: "column", sm: "row" }} spacing={1} useFlexGap sx={{ flexWrap: "wrap" }}>
            {canUsePasskey && (
              <ActionButton
                emphasis={method === "passkey" ? "primary" : "secondary"}
                aria-pressed={method === "passkey"}
                onClick={() => {
                  setMethod("passkey");
                  setPassword("");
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
                setPassword("");
                setErrorMessage(null);
              }}
            >
              Code d’authentification
            </ActionButton>
            {onVerifyPassword && (
              <ActionButton
                emphasis={method === "password" ? "primary" : "secondary"}
                aria-pressed={method === "password"}
                onClick={() => {
                  setMethod("password");
                  setErrorMessage(null);
                }}
              >
                Mot de passe
              </ActionButton>
            )}
          </Stack>

          {method === "passkey" && passkeyAvailable && onVerifyPasskey && (
            <ActionButton
              disabled={submitting}
              onClick={() => { void handlePasskey(onVerifyPasskey); }}
            >
              {submitting ? "Vérification en cours…" : "Vérifier avec une clé d’accès"}
            </ActionButton>
          )}

          {method === "totp" && (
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

          {method === "password" && onVerifyPassword && (
            <Stack
              component="form"
              spacing={2}
              onSubmit={(event) => { void handlePasswordSubmit(event); }}
              aria-busy={submitting}
            >
              <TextField
                id={emailInputId}
                name="step_up_email"
                label="Adresse e-mail"
                type="email"
                fullWidth
                disabled={submitting}
                value={email}
                onChange={(event) => { setEmail(event.target.value); }}
                slotProps={{ htmlInput: { autoComplete: "email" } }}
              />
              <TextField
                id={passwordInputId}
                name="step_up_password"
                label="Mot de passe actuel"
                type="password"
                fullWidth
                disabled={submitting}
                value={password}
                onChange={(event) => { setPassword(event.target.value); }}
                slotProps={{ htmlInput: { autoComplete: "current-password" } }}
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

/**
 * Inline Passkey/WebAuthn (when available), TOTP, and password step-up dialog rendered
 * without unmounting the underlying form when a high-blast-radius mutation returns
 * `403 step_up_required` (STORY-039.01 E2).
 */
export function StepUpModal(props: StepUpModalProps) {
  if (!props.challenge) return null;
  return (
    <StepUpDialogBody
      key={`${props.challenge.action}:${String(props.challenge.max_age_secs)}`}
      {...props}
      challenge={props.challenge}
    />
  );
}
