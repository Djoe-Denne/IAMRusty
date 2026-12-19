import { useEffect, useId, useRef, type SyntheticEvent } from "react";
import { Alert, Box, Button, Container, Link, Paper, Stack, TextField, Typography } from "@mui/material";
import { Link as RouterLink } from "react-router";
import { ActionButton } from "../../shared/ui/ActionButton";
import { uiAppearances, type UiAppearance } from "../../shared/ui/appearance";
import { ChoiceField } from "../../shared/ui/choices";
import { UiAppearanceSurface } from "../../shared/ui/UiAppearanceProvider";
import { guidedExistingSignInPath, type WorkConnectionChoice } from "./browserClient";
import type { WorkContext } from "./workIntent";

export interface SignUpState {
  kind: "choice" | "email" | "username" | "inbox";
  pending?: boolean;
  resent?: boolean;
  error?: "invalid" | "expired" | "throttled" | "unavailable" | "secure-session-unavailable" | "username-taken";
}

interface SignUpViewProps {
  appearance: UiAppearance;
  onAppearanceChange: (id: string) => void;
  state: SignUpState;
  email: string;
  signInPath: string;
  onEmailChoice: () => void;
  onGithubChoice: () => Promise<void>;
  workContext?: WorkContext | undefined;
  workChoices?: readonly WorkConnectionChoice[] | undefined;
  onWorkChoice: (connectionId: string) => Promise<void>;
  onCredentials: (credentials: { email: string; password: string }) => Promise<void>;
  onUsername: (username: string) => Promise<void>;
  onResend: () => Promise<void>;
  onRestart: () => void;
}

const appearanceOptions = uiAppearances.map(({ id, name }) => ({ value: id, label: name }));
const errorMessages = {
  invalid: "Ces informations n’ont pas été acceptées. Vérifiez-les et réessayez.",
  "username-taken": "Ce nom d’utilisateur est déjà pris. Choisissez-en un autre.",
  expired: "Cette tentative n’est plus valide. Recommencez la création du compte.",
  throttled: "Trop de tentatives. Patientez avant de réessayer.",
  unavailable: "L’inscription est momentanément indisponible. Réessayez dans quelques instants.",
  "secure-session-unavailable": "Ce navigateur ne permet pas de continuer de façon sécurisée. Utilisez un navigateur compatible.",
};

/** Shared creation/existing-account entry, shown once before selecting a method. */
function AccountChoice({ onEmailChoice, onGithubChoice, workContext, workChoices, onWorkChoice, disabled }: Pick<SignUpViewProps,
  "onEmailChoice" | "onGithubChoice" | "workContext" | "workChoices" | "onWorkChoice"> & { disabled: boolean }) {
  return (
    <Stack spacing={2}>
      <Typography>Créez un compte ou retrouvez votre compte existant.</Typography>
      <ActionButton onClick={onEmailChoice} disabled={disabled} fullWidth>Créer un compte avec une adresse e-mail</ActionButton>
      <ActionButton onClick={() => { void onGithubChoice(); }} disabled={disabled} fullWidth>Créer un compte avec GitHub</ActionButton>
      {workChoices?.map(choice => (
        <ActionButton key={choice.connection_id} onClick={() => { void onWorkChoice(choice.connection_id); }}
          disabled={disabled} fullWidth sx={{ overflowWrap: "anywhere" }}>
          Créer un compte avec {choice.label}
        </ActionButton>
      ))}
      <Button component={RouterLink} to={guidedExistingSignInPath} state={workContext} disabled={disabled} sx={{ color: "text.primary" }}>
        Se connecter à un compte existant
      </Button>
    </Stack>
  );
}

function signupHeading(kind: SignUpState["kind"]): string {
  if (kind === "inbox") return "Consultez votre boîte mail";
  if (kind === "username") return "Choisissez votre nom d’utilisateur";
  return "Créer un compte";
}

export function SignUpView(props: Readonly<SignUpViewProps>) {
  const { state, appearance, onAppearanceChange, signInPath, email } = props;
  const id = useId();
  const heading = useRef<HTMLHeadingElement>(null);
  const passwordInput = useRef<HTMLInputElement>(null);
  const errorAlert = useRef<HTMLDivElement>(null);
  const busy = Boolean(state.pending);
  const canSubmit = state.error !== "expired" && state.error !== "secure-session-unavailable";

  useEffect(() => {
    if (state.kind === "inbox") heading.current?.focus();
  }, [state.kind]);
  useEffect(() => {
    if (state.error) errorAlert.current?.focus();
  }, [state.error]);

  function submit(event: SyntheticEvent<HTMLFormElement>) {
    event.preventDefault();
    if (busy || !canSubmit) return;
    const data = new FormData(event.currentTarget);
    if (state.kind === "email") {
      const emailValue = data.get("email");
      const password = data.get("password");
      if (passwordInput.current) passwordInput.current.value = "";
      if (typeof emailValue === "string" && typeof password === "string") {
        void props.onCredentials({ email: emailValue, password });
      }
    } else if (state.kind === "username") {
      const username = data.get("username");
      if (typeof username === "string") void props.onUsername(username);
    }
  }

  return (
    <UiAppearanceSurface appearance={appearance}>
      <Container maxWidth="sm" sx={{ py: { xs: 3, sm: 7 }, px: { xs: 2, sm: 3 } }}>
        <Stack spacing={3}>
          <Link component={RouterLink} to="/" color="text.secondary">← Retour à l’accueil</Link>
          <Stack direction={{ xs: "column", sm: "row" }} spacing={2} sx={{ justifyContent: "space-between" }}>
            <Typography variant="h5" sx={{ fontWeight: 700 }}>oodhive</Typography>
            <Box sx={{ width: { xs: "100%", sm: "12rem" } }}>
              <ChoiceField label="Apparence" options={appearanceOptions} value={appearance.id} onChange={onAppearanceChange} />
            </Box>
          </Stack>
          <Paper variant="outlined" sx={{ p: { xs: 3, sm: 5 }, borderTop: 4, borderTopColor: "primary.main" }}>
            <Stack spacing={3}>
              <Typography ref={heading} tabIndex={-1} component="h1" variant="h3" id={`${id}-title`}>
                {signupHeading(state.kind)}
              </Typography>
              {state.error && <Alert ref={errorAlert} tabIndex={-1} severity="error" id={`${id}-error`}>{errorMessages[state.error]}</Alert>}
              {state.kind === "choice" && <AccountChoice onEmailChoice={props.onEmailChoice}
                workContext={props.workContext} workChoices={props.workChoices} onWorkChoice={props.onWorkChoice}
                onGithubChoice={props.onGithubChoice} disabled={busy} />}
              {(state.kind === "email" || state.kind === "username") && (
                <Box component="form" key={state.kind} onSubmit={submit}
                  aria-labelledby={`${id}-title`} aria-busy={busy} aria-describedby={state.error ? `${id}-error` : undefined}>
                  <Stack spacing={2.5}>
                    {state.kind === "email" ? <>
                      <TextField name="email" label="Adresse e-mail" type="email" autoComplete="email" required fullWidth autoFocus disabled={busy} />
                      <TextField name="password" label="Mot de passe" type="password" autoComplete="new-password"
                        inputRef={passwordInput} required fullWidth disabled={busy} />
                    </> : <>
                      <Typography>La prochaine étape enverra un e-mail de confirmation. Vous ne serez pas connecté automatiquement.</Typography>
                      <TextField name="username" label="Nom d’utilisateur" autoComplete="username" required fullWidth autoFocus disabled={busy} />
                    </>}
                    <ActionButton type="submit" fullWidth disabled={busy || !canSubmit}>
                      {state.kind === "email" ? "Continuer" : "Envoyer l’e-mail de confirmation"}
                    </ActionButton>
                  </Stack>
                </Box>
              )}
              {state.kind === "inbox" && <>
                <Typography sx={{ overflowWrap: "anywhere" }}>Un e-mail de confirmation a été demandé pour {email}. Suivez le lien reçu, puis connectez-vous séparément.</Typography>
                <ActionButton disabled={busy} onClick={() => { void props.onResend(); }}>Renvoyer l’e-mail</ActionButton>
              </>}
              {(busy || state.resent) && (
                <Typography role="status" aria-live="polite">
                  {busy ? "Envoi en cours…" : "Si cette adresse est enregistrée, un e-mail de confirmation a été envoyé."}
                </Typography>
              )}
              {state.kind !== "choice" && (
                <Button component={RouterLink} to={signInPath} sx={{ color: "text.primary" }}>Se connecter</Button>
              )}
              {(state.kind === "username" || state.error === "expired") && (
                <Button disabled={busy} onClick={props.onRestart} sx={{ color: "text.primary" }}>
                  Recommencer l’inscription
                </Button>
              )}
            </Stack>
          </Paper>
        </Stack>
      </Container>
    </UiAppearanceSurface>
  );
}
