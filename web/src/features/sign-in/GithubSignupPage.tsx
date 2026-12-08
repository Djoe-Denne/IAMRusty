import { Alert, Box, Button, Container, Paper, Stack, TextField, Typography } from "@mui/material";
import { useEffect, useRef, useState, type SyntheticEvent } from "react";
import { Link, useLoaderData, useNavigate, type LoaderFunctionArgs } from "react-router";
import { ActionButton } from "../../shared/ui/ActionButton";
import { UiAppearanceSurface, useUiAppearance } from "../../shared/ui/UiAppearanceProvider";
import { BrowserSignInError, browserAccount, confirmGithubSignup, guidedExistingSignInPath, readGithubSignup } from "./browserClient";

type Preparation = Awaited<ReturnType<typeof readGithubSignup>>;
type FinalizedSignup = Awaited<ReturnType<typeof confirmGithubSignup>>;
type SignupProblem = { message: string; signInPath: string };
type InitialSignup = { preparation: Preparation } | { problem: SignupProblem };

function signupProblem(error: unknown): string {
  if (error instanceof BrowserSignInError) {
    if (error.code === "existing_account") return "Un compte utilise déjà cette adresse. Connectez-vous à ce compte.";
    if (error.code === "provider_sign_in_required") return "Ce compte GitHub est déjà lié. Connectez-vous avec GitHub.";
    if (error.code === "flow_unavailable") return "Cette tentative n’est plus valide. Recommencez l’inscription.";
    if (error.code === "invalid_request") return "Vérifiez les informations saisies avant de réessayer.";
  }
  return "L’inscription GitHub n’a pas pu être confirmée.";
}

function failureDetails(error: unknown): SignupProblem {
  return {
    message: signupProblem(error),
    signInPath: error instanceof BrowserSignInError && error.code === "existing_account"
      ? guidedExistingSignInPath : "/login",
  };
}

export async function githubSignupLoader({ request }: LoaderFunctionArgs): Promise<InitialSignup> {
  try {
    return { preparation: await readGithubSignup(request.signal) };
  } catch (error) {
    request.signal.throwIfAborted();
    return { problem: failureDetails(error) };
  }
}

function GithubSignupForm({ preparation }: { preparation: Preparation }) {
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<SignupProblem>();
  const [finalized, setFinalized] = useState<FinalizedSignup>();
  const active = useRef<AbortController | null>(null);
  const navigate = useNavigate();

  useEffect(() => () => {
    active.current?.abort();
    active.current = null;
  }, []);

  async function finish(body?: Record<string, string>) {
    if (active.current || (!body && !finalized)) return;
    const request = new AbortController();
    active.current = request;
    setBusy(true);
    setError(undefined);
    let completed = finalized;
    try {
      if (!completed && body) {
        completed = await confirmGithubSignup(body, request.signal, preparation.bindingKeyId);
        if (active.current !== request || request.signal.aborted) return;
        setFinalized(completed);
      }
      if (!completed) return;
      const verified = await browserAccount(request.signal);
      if (verified.id !== completed.userId || verified.bindingKeyId !== preparation.bindingKeyId) {
        throw new BrowserSignInError("session_unavailable");
      }
      if (active.current === request && !request.signal.aborted) await navigate(completed.returnTo, { replace: true });
    } catch (failure) {
      if (active.current === request && !request.signal.aborted) {
        setError(completed ? {
          message: "La vérification de la session est momentanément indisponible. Réessayez sans recommencer l’inscription.",
          signInPath: "/login",
        } : failureDetails(failure));
      }
    } finally {
      if (active.current === request) {
        active.current = null;
        setBusy(false);
      }
    }
  }

  function submit(event: SyntheticEvent<HTMLFormElement>) {
    event.preventDefault();
    const fields = new FormData(event.currentTarget);
    const username = fields.get("username");
    const email = fields.get("email");
    if (typeof username !== "string") return;
    if (preparation.email === null) {
      if (typeof email === "string") void finish({ username, email });
    } else {
      void finish({ username });
    }
  }

  return <>
    {error && <Alert severity="warning">{error.message}</Alert>}
    {error?.signInPath === guidedExistingSignInPath && (
      <Button component={Link} to={error.signInPath} replace>Se connecter à un compte existant</Button>
    )}
    {finalized ? (
      <>
        <Typography role="status">Nous vérifions votre session.</Typography>
        <ActionButton disabled={busy} onClick={() => { void finish(); }}>Vérifier la session</ActionButton>
      </>
    ) : (
      <Box component="form" onSubmit={submit} aria-busy={busy}>
        <Stack spacing={2.5}>
          <TextField name="username" label="Nom d’utilisateur" defaultValue={preparation.username}
            autoComplete="username" autoFocus required disabled={busy} />
          {preparation.email === null
            ? <TextField name="email" label="Adresse e-mail" type="email" autoComplete="email" required disabled={busy} />
            : <Typography sx={{ overflowWrap: "anywhere" }}>Adresse e-mail : {preparation.email}</Typography>}
          <ActionButton type="submit" fullWidth disabled={busy}>Créer mon compte</ActionButton>
        </Stack>
      </Box>
    )}
  </>;
}

export function GithubSignupPage() {
  const initial = useLoaderData<typeof githubSignupLoader>();
  const { appearance } = useUiAppearance();
  return (
    <UiAppearanceSurface appearance={appearance}>
      <Container maxWidth="sm" sx={{ py: { xs: 3, sm: 7 }, px: { xs: 2, sm: 3 } }}>
        <Paper variant="outlined" sx={{ p: { xs: 3, sm: 5 }, borderTop: 4, borderTopColor: "primary.main" }}>
          <Stack spacing={3}>
            <Typography component="h1" variant="h4">Terminer l’inscription avec GitHub</Typography>
            {"preparation" in initial
              ? <GithubSignupForm key={initial.preparation.bindingKeyId} preparation={initial.preparation} />
              : <>
                  <Alert severity="warning">{initial.problem.message}</Alert>
                  <Button component={Link} to={initial.problem.signInPath} replace>Se connecter</Button>
                  <Button component={Link} to="/signup" replace>Recommencer l’inscription</Button>
                </>}
          </Stack>
        </Paper>
      </Container>
    </UiAppearanceSurface>
  );
}
