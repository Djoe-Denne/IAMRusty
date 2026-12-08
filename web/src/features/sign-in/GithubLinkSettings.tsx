import { Alert, Button, Paper, Stack, Typography } from "@mui/material";
import { useCallback, useEffect, useRef, useState } from "react";
import { Link } from "react-router";
import { ActionButton } from "../../shared/ui/ActionButton";
import { BrowserSignInError, confirmGithubLink, readGithubLink, startGithubLink } from "./browserClient";

type LinkPreview = Awaited<ReturnType<typeof readGithubLink>>;
type LinkState = { kind: "idle" | "loading" | "linked" | "reauthentication" | "verified-address-required" | "preview-retry" }
  | { kind: "preview"; profile: LinkPreview }
  | { kind: "failed"; message: string };

// Tab-local navigation hint only. IAM owns the attempt and confirms its binding.
const returnHint = "oodhive-github-link-return";

function isReturning(bindingKeyId: string) {
  try { return window.sessionStorage.getItem(returnHint) === bindingKeyId; }
  catch { return false; }
}

function clearReturnHint() {
  try { window.sessionStorage.removeItem(returnHint); }
  catch { /* Storing a return hint is optional for account access. */ }
}

function linkFailure(error: unknown): LinkState {
  if (error instanceof BrowserSignInError) {
    if (error.code === "reauthentication_required") return { kind: "reauthentication" };
    if (error.code === "verified_address_required") {
      return { kind: "verified-address-required" };
    }
    if (error.code === "provider_already_linked") return { kind: "failed", message: "Ce compte GitHub est déjà lié." };
    if (error.code === "provider_email_conflict") return { kind: "failed", message: "L’adresse e-mail de ce compte GitHub ne peut pas être utilisée pour cette liaison." };
  }
  return { kind: "failed", message: "La liaison GitHub n’a pas pu être confirmée. Réessayez." };
}

function canRetryPreview(error: unknown) {
  return !(error instanceof BrowserSignInError)
    || ["authentication_unavailable", "invalid_response", "too_many_attempts"].includes(error.code);
}

export function GithubLinkSettings({ bindingKeyId, githubLinked }: { bindingKeyId: string; githubLinked: boolean }) {
  const [attempt, setState] = useState<LinkState>(() => ({ kind: isReturning(bindingKeyId) ? "loading" : "idle" }));
  const state: LinkState = githubLinked ? { kind: "linked" } : attempt;
  const active = useRef<AbortController | null>(null);

  const perform = useCallback(async (operation: "start" | "complete" | "confirm") => {
    if (active.current) return;
    const request = new AbortController();
    active.current = request;
    try {
      if (operation === "start") {
        const url = await startGithubLink(request.signal, bindingKeyId);
        if (active.current !== request || request.signal.aborted) return;
        window.sessionStorage.setItem(returnHint, bindingKeyId);
        window.location.assign(url);
        return;
      }
      if (operation === "complete") {
        const profile = await readGithubLink(request.signal, bindingKeyId);
        if (active.current !== request || request.signal.aborted) return;
        setState({ kind: "preview", profile });
        return;
      }
      await confirmGithubLink(request.signal, bindingKeyId);
      if (active.current === request && !request.signal.aborted) {
        clearReturnHint();
        setState({ kind: "linked" });
      }
    } catch (error) {
      if (active.current === request && !request.signal.aborted) {
        if (operation === "complete" && canRetryPreview(error)) {
          setState({ kind: "preview-retry" });
        } else {
          clearReturnHint();
          setState(linkFailure(error));
        }
      }
    } finally {
      if (active.current === request) active.current = null;
    }
  }, [bindingKeyId]);

  useEffect(() => {
    let mounted = true;
    queueMicrotask(() => {
      if (!mounted || !isReturning(bindingKeyId)) return;
      if (githubLinked) clearReturnHint();
      else void perform("complete");
    });
    return () => {
      mounted = false;
      active.current?.abort();
      active.current = null;
    };
  }, [bindingKeyId, githubLinked, perform]);

  function act(operation: "start" | "complete" | "confirm") {
    if (active.current) return;
    setState({ kind: "loading" });
    void perform(operation);
  }

  function cancelPreview() {
    clearReturnHint();
    setState({ kind: "idle" });
  }

  return (
    <Paper variant="outlined" sx={{ p: 3 }}>
      <Stack spacing={2} sx={{ alignItems: "flex-start", overflowWrap: "anywhere" }}>
        <Typography variant="h5" component="h2">Méthodes de connexion</Typography>
        {state.kind === "loading" && <Typography role="status">Vérification de la liaison GitHub…</Typography>}
        {state.kind === "linked" && <Typography role="status">GitHub est lié à votre compte.</Typography>}
        {state.kind === "reauthentication" && <>
          <Alert severity="warning">Reconnectez-vous avec une méthode déjà associée, puis recommencez la liaison.</Alert>
          <Button component={Link} to="/login?return_to=%2Faccount%2Fsettings" sx={{ color: "text.primary" }}>
            Se connecter à nouveau
          </Button>
        </>}
        {state.kind === "verified-address-required" && (
          <Alert severity="warning">
            Vérifiez d’abord une adresse e-mail de votre compte oodhive. Si vous avez reçu un e-mail de
            confirmation, ouvrez son lien, puis revenez dans les paramètres. Cette étape ne se fait pas ici.
          </Alert>
        )}
        {state.kind === "preview-retry" && <>
          <Alert severity="warning">Impossible d’afficher le compte GitHub pour le moment.</Alert>
          <ActionButton onClick={() => { act("complete"); }}>Réafficher le compte GitHub</ActionButton>
          <Button onClick={cancelPreview} sx={{ color: "text.primary" }}>Annuler</Button>
        </>}
        {state.kind === "preview" && <>
          <Typography>Compte GitHub : {state.profile.login ?? "GitHub"}</Typography>
          {state.profile.email && <Typography>Adresse GitHub : {state.profile.email}</Typography>}
          <Typography>
            GitHub deviendra une méthode de connexion à ce compte oodhive. Vos méthodes actuelles resteront disponibles.
          </Typography>
          <ActionButton onClick={() => { act("confirm"); }}>Confirmer la liaison</ActionButton>
          <Button onClick={cancelPreview} sx={{ color: "text.primary" }}>Annuler</Button>
        </>}
        {state.kind === "failed" && <Alert severity="warning">{state.message}</Alert>}
        {(state.kind === "idle" || state.kind === "failed") && (
          <Button onClick={() => { act("start"); }} sx={{ color: "text.primary" }}>Lier GitHub</Button>
        )}
      </Stack>
    </Paper>
  );
}
