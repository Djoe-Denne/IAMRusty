import { useEffect, useId, useRef, useState, type SyntheticEvent } from "react";
import { Link as RouterLink } from "react-router";
import {
  Alert,
  AlertTitle,
  Box,
  CircularProgress,
  Container,
  Divider,
  Link,
  Paper,
  Stack,
  TextField,
  Typography,
} from "@mui/material";
import { ActionButton } from "../../shared/ui/ActionButton";
import { uiAppearances, type UiAppearance } from "../../shared/ui/appearance";
import { ChoiceField } from "../../shared/ui/choices";
import { UiAppearanceSurface } from "../../shared/ui/UiAppearanceProvider";
import { formValue } from "../../shared/forms/formValue";

import { VerificationResend } from "./VerificationResend";
import { guidedExistingSignInPath, type WorkConnectionChoice } from "./browserClient";
import type { WorkContext } from "./workIntent";

export type SignInState = (
  | { kind: "credentials" }
  | { kind: "verification"; source: "password" | "github" | "enterprise" }
  | { kind: "confirmation" }
) & {
  pending?: boolean;
  navigating?: boolean;
  error?: "rejected" | "provider-rejected" | "work-provider-rejected" | "work-unlinked" | "expired" | "throttled" | "unavailable"
    | "secure-session-unavailable" | "registration_incomplete" | "email_not_verified";
};

export interface SignInViewProps {
  appearance: UiAppearance;
  onAppearanceChange: (id: string) => void;
  state: SignInState;
  unconfirmedEmail?: string | undefined;
  onCredentials: (credentials: { email: string; password: string }) => void | Promise<void>;
  onVerification: (code: string) => void | Promise<void>;
  onRecoverApp?: () => void;
  onGitHub: () => void | Promise<void>;
  workConnections?: readonly WorkConnectionChoice[] | undefined;
  workContext?: WorkContext | undefined;
  onWorkConnection?: ((connection: string) => void | Promise<void>) | undefined;
  onConfirmAccount: () => void | Promise<void>;
  onRestart: () => void;
}

/**
 * Presentation only. The caller owns the active attempt, cancellation, stale
 * responses, session binding and navigation after confirmed authentication.
 * Callback completion is not an authentication result.
 */
const appearanceOptions = uiAppearances.map(({ id, name }) => ({ value: id, label: name }));

export function SignInView(props: SignInViewProps) {
  const { appearance } = props;
  return (
    <UiAppearanceSurface appearance={appearance}>
      <SignInPanel {...props} />
    </UiAppearanceSurface>
  );
}

function SignInPanel({
  appearance,
  onAppearanceChange,
  state,
  unconfirmedEmail,
  onCredentials,
  onVerification,
  onRecoverApp,
  onGitHub,
  workConnections,
  workContext,
  onWorkConnection,
  onConfirmAccount,
  onRestart,
}: SignInViewProps) {
  const id = useId();
  const locked = useRef(false);
  const passwordInput = useRef<HTMLInputElement>(null);
  const codeInput = useRef<HTMLInputElement>(null);
  const accountRetry = useRef<HTMLButtonElement>(null);
  const restart = useRef<HTMLButtonElement>(null);
  const [submitting, setSubmitting] = useState(false);
  const [callbackFailed, setCallbackFailed] = useState(false);
  const busy = Boolean(state.pending) || submitting;
  const error = state.error ?? (callbackFailed ? "unavailable" : undefined);
  const verification = state.kind === "verification";
  const confirmation = state.kind === "confirmation";
  const canRetryAccount = error !== "expired" && error !== "secure-session-unavailable";
  const errorId = `${id}-error`;
  const helpId = `${id}-help`;
  const errorMessages = {
    "secure-session-unavailable":
      "Une session sécurisée ne peut pas être établie dans ce navigateur. Utilisez un navigateur compatible avec la connexion sécurisée.",
    unavailable: confirmation
      ? "La vérification est momentanément indisponible. Vous pouvez réessayer sans saisir de nouveau vos identifiants."
      : "La connexion est momentanément indisponible. Réessayez dans quelques instants.",
    "provider-rejected": "La connexion avec GitHub n’a pas abouti. Réessayez ou utilisez votre adresse e-mail.",
    "work-provider-rejected": "La connexion avec votre compte professionnel n’a pas abouti. Réessayez avec votre lien d’organisation.",
    "work-unlinked": "Ce compte professionnel n’est pas lié. Connectez-vous à votre compte oodhive pour le lier ou choisissez de créer un compte si votre organisation le permet.",
    expired: "Cette tentative de connexion n’est plus valide. Recommencez la connexion.",
    throttled: "Trop de tentatives de connexion. Patientez avant de réessayer.",
    registration_incomplete: "Terminez votre inscription en choisissant un nom d’utilisateur.",
    email_not_verified: "Confirmez votre adresse e-mail avant de vous connecter.",
    rejected: verification
      ? "La vérification n’a pas abouti. Vérifiez votre code et réessayez."
      : "L’adresse e-mail ou le mot de passe est incorrect. Réessayez.",
  } satisfies Record<NonNullable<SignInState["error"]>, string>;

  useEffect(() => {
    if (busy || !error) return;
    if (confirmation) {
      (accountRetry.current ?? restart.current)?.focus();
      return;
    }
    if (error !== "rejected" && error !== "unavailable") return;
    const retryField = verification ? codeInput.current : passwordInput.current;
    retryField?.focus();
  }, [busy, confirmation, error, verification]);

  async function run(action: () => void | Promise<void>) {
    if (locked.current || state.pending) return;
    locked.current = true;
    setSubmitting(true);
    setCallbackFailed(false);
    try {
      await action();
    } catch {
      // Never display raw transport exceptions or authentication details.
      setCallbackFailed(true);
    } finally {
      locked.current = false;
      setSubmitting(false);
    }
  }

  function submit(event: SyntheticEvent<HTMLFormElement>) {
    event.preventDefault();
    if (busy || locked.current) return;
    const form = event.currentTarget;
    const data = new FormData(form);
    if (verification) {
      const code = formValue(data, "code");
      form.reset();
      void run(() => onVerification(code));
    } else {
      const email = formValue(data, "email");
      const password = formValue(data, "password");
      // Keep the address for a retry, but clear the password before awaiting IAM.
      if (passwordInput.current) passwordInput.current.value = "";
      void run(() => onCredentials({ email, password }));
    }
  }

  return (
    <Container maxWidth="sm" sx={{ py: { xs: 3, sm: 7 }, px: { xs: 2, sm: 3 } }}>
      <Stack spacing={3}>
        <Box>
          <Link href="/" color="text.secondary" underline="hover" sx={{ fontSize: "0.875rem" }}>
            ← Retour à l’accueil
          </Link>
          <Stack
            direction={{ xs: "column", sm: "row" }}
            spacing={2}
            sx={{ mt: 3, alignItems: { xs: "stretch", sm: "center" }, justifyContent: "space-between" }}
          >
            <Typography sx={{ fontWeight: 700, letterSpacing: "-0.04em" }} variant="h5">
              oodhive
            </Typography>
            <Box sx={{ width: { xs: "100%", sm: "12rem" } }}>
              <ChoiceField
                label="Apparence"
                options={appearanceOptions}
                value={appearance.id}
                onChange={onAppearanceChange}
              />
            </Box>
          </Stack>
        </Box>
        <Paper
          variant="outlined"
          sx={{
            p: { xs: 3, sm: 5 },
            borderColor: "divider",
            borderTop: 4,
            borderTopColor: "primary.main",
            bgcolor: "background.paper",
          }}
        >
          <Stack spacing={3}>
            <Box>
              <Typography variant="overline" color="text.secondary">
                Votre espace commun
              </Typography>
              <Typography
                id={`${id}-title`}
                component="h1"
                variant="h2"
                sx={{ fontSize: { xs: "2rem", sm: "2.5rem" }, mb: 1 }}
              >
                Connexion
              </Typography>
              <Typography color="text.secondary">
                {verification
                  ? "Une dernière vérification pour continuer."
                  : confirmation
                    ? (busy ? "Nous vérifions votre session." : "Confirmez votre session pour continuer.")
                    : "Retrouvez votre place dans oodhive."}
              </Typography>
            </Box>

            {error && (
              <Alert severity="error" id={errorId} role="alert" aria-labelledby={`${id}-error-title`}>
                <AlertTitle id={`${id}-error-title`}>
                  {confirmation ? "Session non confirmée" : "Connexion impossible"}
                </AlertTitle>
                {errorMessages[error]}
              </Alert>
            )}
            {error === "email_not_verified" && unconfirmedEmail && (
              <VerificationResend key={unconfirmedEmail} email={unconfirmedEmail} disabled={busy} />
            )}

            {confirmation ? (
              canRetryAccount && (
                <ActionButton
                  ref={accountRetry}
                  fullWidth
                  size="large"
                  disabled={busy}
                  onClick={() => { void run(onConfirmAccount); }}
                >
                  Vérifier la session
                </ActionButton>
              )
            ) : <Box
              component="form"
              key={verification ? `verification-${state.source}` : "credentials"}
              onSubmit={submit}
              aria-labelledby={`${id}-title`}
              aria-busy={busy}
              aria-describedby={error ? errorId : undefined}
            >
              <Stack spacing={2.5}>
                {verification ? (
                  <>
                    <Typography id={helpId} variant="body2" color="text.secondary">
                      {state.source === "github"
                        ? "Pour terminer votre connexion avec GitHub, saisissez le code de votre application d’authentification."
                        : "Saisissez le code de votre application d’authentification."}
                    </Typography>
                    <TextField
                      id={`${id}-code`}
                      name="code"
                      label="Code de vérification"
                      inputRef={codeInput}
                      autoComplete="one-time-code"
                      autoFocus
                      required
                      fullWidth
                      disabled={busy}
                      error={error === "rejected"}
                      slotProps={{
                        inputLabel: { required: false },
                        htmlInput: {
                          inputMode: "numeric",
                          "aria-describedby": `${helpId}${error ? ` ${errorId}` : ""}`,
                        },
                      }}
                    />
                  </>
                ) : (
                  <>
                    <TextField
                      id={`${id}-email`}
                      name="email"
                      type="email"
                      label="Adresse e-mail"
                      autoComplete="username"
                      required
                      fullWidth
                      disabled={busy}
                      error={error === "rejected"}
                      slotProps={{
                        inputLabel: { required: false },
                        htmlInput: { "aria-describedby": error ? errorId : undefined },
                      }}
                    />
                    <TextField
                      id={`${id}-password`}
                      name="password"
                      type="password"
                      label="Mot de passe"
                      inputRef={passwordInput}
                      autoComplete="current-password"
                      required
                      fullWidth
                      disabled={busy}
                      error={error === "rejected"}
                      slotProps={{
                        inputLabel: { required: false },
                        htmlInput: { "aria-describedby": error ? errorId : undefined },
                      }}
                    />
                  </>
                )}
                <ActionButton type="submit" fullWidth size="large" disabled={busy}>
                  {verification ? "Vérifier le code" : "Se connecter"}
                </ActionButton>
                {!verification && <Link component={RouterLink} to="/reset-password">Mot de passe oublié ?</Link>}
                {verification && onRecoverApp && <ActionButton emphasis="quiet" type="button" disabled={busy}
                  onClick={onRecoverApp}>Je n’ai plus accès à mon application</ActionButton>}
              </Stack>
            </Box>}

            <Box role="status" aria-live="polite" aria-atomic="true" sx={{ position: busy ? "static" : "absolute" }}>
              {busy && (
                <Stack direction="row" spacing={1.5} sx={{ alignItems: "center" }}>
                  <CircularProgress size={16} aria-hidden="true" />
                  <Typography variant="body2" color="text.secondary">
                    {confirmation ? "Vérification de la session…" : "Connexion en cours…"}
                  </Typography>
                </Stack>
              )}
            </Box>

            {verification || confirmation ? (
              <ActionButton
                emphasis="quiet"
                ref={restart}
                disabled={state.navigating}
                onClick={() => { setCallbackFailed(false); onRestart(); }}
              >
                Recommencer la connexion
              </ActionButton>
            ) : (
              <Stack spacing={2.5}>
                <Divider><Typography variant="body2" color="text.secondary">ou</Typography></Divider>
                <ActionButton
                  emphasis="secondary"
                  size="large"
                  fullWidth
                  disabled={busy}
                  onClick={() => { void run(onGitHub); }}
                >
                  Continuer avec GitHub
                </ActionButton>
                {workConnections && workConnections.length > 0 && onWorkConnection && (
                  <Stack spacing={1} role="group" aria-labelledby={`${id}-work`}>
                    <Typography id={`${id}-work`} variant="body2" color="text.secondary">
                      Compte professionnel
                    </Typography>
                    {workConnections.map(({ connection_id, label }) => (
                      <ActionButton
                        key={connection_id}
                        emphasis="secondary"
                        size="large"
                        fullWidth
                        disabled={busy}
                        onClick={() => { void run(() => onWorkConnection(connection_id)); }}
                      >
                        {label}
                      </ActionButton>
                    ))}
                  </Stack>
                )}
                {workContext && <Link component={RouterLink} to={guidedExistingSignInPath} state={workContext}
                  sx={{ textAlign: "center" }}>Se connecter à un compte existant</Link>}
                <Link component={RouterLink} to="/signup" state={workContext} sx={{ textAlign: "center" }}>Créer un compte</Link>
              </Stack>
            )}
          </Stack>
        </Paper>
      </Stack>
    </Container>
  );
}
