import { Alert, Box, Button, Container, Paper, Stack, TextField, Typography } from "@mui/material";
import { useEffect, useRef, useState, type SyntheticEvent } from "react";
import { Link, useLoaderData, useNavigate, type LoaderFunctionArgs } from "react-router";
import { ActionButton } from "../../shared/ui/ActionButton";
import { UiAppearanceSurface, useUiAppearance } from "../../shared/ui/UiAppearanceProvider";
import {
  BrowserSignInError, browserAccount, cancelWorkSignup, confirmProviderSignup, guidedExistingSignInPath, readProviderSignup,
} from "./browserClient";
import { forgetWork, readWork, workContext, type WorkContext } from "./workIntent";

type Preparation = Awaited<ReturnType<typeof readProviderSignup>>;
type FinalizedSignup = Awaited<ReturnType<typeof confirmProviderSignup>>;
type SignupProblem = { message: string; signInPath: string; terminal?: boolean; linked?: boolean };
type InitialSignup = { enterprise: boolean; work: WorkContext | undefined } &
  ({ preparation: Preparation } | { problem: SignupProblem });

function signupProblem(error: unknown, enterprise: boolean): string {
  if (error instanceof BrowserSignInError) {
    if (enterprise) {
      if (error.code === "provider_sign_in_required") return "Ce compte professionnel est déjà lié. Connectez-vous avec celui-ci.";
      if (error.code === "provider_cancelled") return "L’inscription avec votre compte professionnel a été annulée.";
      if (error.code === "username_taken") return "Ce nom d’utilisateur est déjà pris. Choisissez-en un autre.";
    }
    if (error.code === "existing_account") return "Un compte utilise déjà cette adresse. Connectez-vous à ce compte.";
    if (error.code === "provider_sign_in_required") return "Ce compte GitHub est déjà lié. Connectez-vous avec GitHub.";
    if (error.code === "flow_unavailable") return "Cette tentative n’est plus valide. Recommencez l’inscription.";
    if (error.code === "invalid_request") return "Vérifiez les informations saisies avant de réessayer.";
  }
  return enterprise ? "L’inscription avec votre compte professionnel n’a pas pu être confirmée."
    : "L’inscription GitHub n’a pas pu être confirmée.";
}

function failureDetails(error: unknown, enterprise: boolean): SignupProblem {
  const code = error instanceof BrowserSignInError ? error.code : "";
  return {
    message: signupProblem(error, enterprise),
    signInPath: code === "existing_account" ? guidedExistingSignInPath : "/login",
    linked: enterprise && code === "provider_sign_in_required",
    terminal: enterprise && ["existing_account", "provider_sign_in_required", "provider_cancelled",
      "flow_unavailable", "session_changed"].includes(code),
  };
}

export async function githubSignupLoader({ request }: LoaderFunctionArgs): Promise<InitialSignup> {
  const url = new URL(request.url);
  const enterprise = url.searchParams.has("method");
  const intent = enterprise ? readWork("signup") : undefined;
  const work = workContext(intent);
  try {
    if (enterprise && (url.search !== "?method=work" || !intent?.keyId)) throw new BrowserSignInError("flow_unavailable");
    const preparation = await readProviderSignup(request.signal, intent?.keyId);
    return { enterprise, work, preparation };
  } catch (error) {
    request.signal.throwIfAborted();
    const problem = failureDetails(error, enterprise);
    if (problem.terminal && intent?.keyId && url.search === "?method=work") forgetWork("signup", intent.keyId);
    return { enterprise, work, problem };
  }
}

function Guidance({ problem, work }: { problem: SignupProblem; work: WorkContext | undefined }) {
  return <>
    <Alert severity="warning">{problem.message}</Alert>
    <Button component={Link} to={problem.signInPath} state={work} replace>
      {problem.linked ? "Se connecter avec mon compte professionnel"
        : work && problem.signInPath === guidedExistingSignInPath ? "Se connecter à un compte existant" : "Se connecter"}
    </Button>
    <Button component={Link} to="/signup" state={work} replace>Recommencer l’inscription</Button>
  </>;
}

function ProviderSignupForm({ preparation, work }: { preparation: Preparation; work: WorkContext | undefined }) {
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
        if (work && readWork("signup")?.keyId !== preparation.bindingKeyId) throw new BrowserSignInError("flow_unavailable");
        completed = await confirmProviderSignup(body, request.signal, preparation.bindingKeyId, Boolean(work));
        if (active.current !== request || request.signal.aborted) return;
        if (work) forgetWork("signup", preparation.bindingKeyId);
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
        const problem: SignupProblem = completed ? {
          message: "La vérification de la session est momentanément indisponible. Réessayez sans recommencer l’inscription.",
          signInPath: "/login",
        } : failureDetails(failure, Boolean(work));
        if (problem.terminal) forgetWork("signup", preparation.bindingKeyId);
        setError(problem);
      }
    } finally {
      if (active.current === request) {
        active.current = null;
        setBusy(false);
      }
    }
  }

  async function cancel() {
    if (!work || active.current || finalized) return;
    const request = new AbortController();
    active.current = request;
    setBusy(true);
    try {
      if (readWork("signup")?.keyId !== preparation.bindingKeyId) throw new BrowserSignInError("flow_unavailable");
      forgetWork("signup", preparation.bindingKeyId);
      await cancelWorkSignup(request.signal, preparation.bindingKeyId);
      if (!request.signal.aborted) await navigate("/signup", { replace: true, state: work });
    } catch {
      if (!request.signal.aborted) setError({
        message: "L’inscription a été abandonnée sur cet appareil. L’annulation n’a pas pu être confirmée.",
        signInPath: "/login", terminal: true,
      });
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

  if (error?.terminal) return <Guidance problem={error} work={work} />;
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
            ? <TextField name="email" label="Adresse e-mail" type="email" autoComplete="email" required disabled={busy}
                helperText={work ? "Cette adresse restera non vérifiée. Vous pourrez vous connecter avec votre compte professionnel." : undefined} />
            : <Typography sx={{ overflowWrap: "anywhere" }}>Adresse e-mail : {preparation.email}</Typography>}
          <ActionButton type="submit" fullWidth disabled={busy}>Créer mon compte</ActionButton>
          {work && <ActionButton emphasis="quiet" disabled={busy} onClick={() => { void cancel(); }}>Annuler l’inscription</ActionButton>}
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
            <Typography component="h1" variant="h4">{initial.enterprise
              ? "Terminer l’inscription avec votre compte professionnel" : "Terminer l’inscription avec GitHub"}</Typography>
            {"preparation" in initial
              ? <ProviderSignupForm key={initial.preparation.bindingKeyId} preparation={initial.preparation} work={initial.work} />
              : <Guidance problem={initial.problem} work={initial.work} />}
          </Stack>
        </Paper>
      </Container>
    </UiAppearanceSurface>
  );
}
