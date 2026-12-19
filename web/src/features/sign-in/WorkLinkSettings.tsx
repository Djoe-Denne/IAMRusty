import { Alert, Button, Paper, Stack, Typography } from "@mui/material";
import { useEffect, useId, useRef, useState } from "react";
import { Link, useLocation, useNavigate } from "react-router";
import { ActionButton } from "../../shared/ui/ActionButton";
import {
  BrowserSignInError, browserWorkConnections, cancelWorkLink, confirmWorkLink, guidedExistingSignInPath, previewWorkLink, startWorkLink,
  type WorkConnectionChoice,
} from "./browserClient";
import { forgetWork, readWork, rememberWork, type WorkContext } from "./workIntent";

type Stage = { kind: "loading" | "linked" }
  | { kind: "choices"; connections: WorkConnectionChoice[] }
  | { kind: "confirm"; preview: Awaited<ReturnType<typeof previewWorkLink>> }
  | { kind: "error"; message: string; reauthenticate?: boolean };

function failure(error: unknown): Stage {
  if (error instanceof BrowserSignInError) {
    if (error.code === "provider_already_linked") {
      return { kind: "error", message: "Ce compte professionnel est déjà lié." };
    }
    if (error.code === "provider_email_conflict") {
      return { kind: "error", message: "L’adresse e-mail de ce compte professionnel ne peut pas être utilisée pour cette liaison." };
    }
    if (error.code === "reauthentication_required") {
      return { kind: "error", reauthenticate: true, message: "Reconnectez-vous avec une méthode déjà associée, puis recommencez la liaison." };
    }
    if (error.code === "verified_address_required") {
      return { kind: "error", message: "Vérifiez d’abord une adresse e-mail de votre compte oodhive." };
    }
  }
  return { kind: "error", message: "Liaison indisponible. Rouvrez le lien de votre organisation pour réessayer." };
}

function selectedWorkEntry(entries: string[], hash: string, search: string, continuation: WorkContext | undefined) {
  if (entries.length === 1) return entries[0];
  if (!hash && !search) return continuation?.entry;
  return undefined;
}

export function WorkLinkSettings({ bindingKeyId, onLinked }: Readonly<{ bindingKeyId: string; onLinked: () => void }>) {
  const { search, hash, key } = useLocation();
  const entries = new URLSearchParams(hash.slice(1)).getAll("work");
  const saved = readWork("link");
  const continuation = saved?.keyId === bindingKeyId ? saved : undefined;
  const entry = selectedWorkEntry(entries, hash, search, continuation);
  const returning = new URLSearchParams(search).get("link") === "work";
  if (!entry && !returning) return null;
  return <WorkLinkPanel key={`${bindingKeyId}:${key}`} bindingKeyId={bindingKeyId}
    entry={returning ? undefined : entry} continuation={continuation} onLinked={onLinked} />;
}

function WorkLinkPanel({ bindingKeyId, entry, continuation, onLinked }: Readonly<{
  bindingKeyId: string; entry: string | undefined; continuation: WorkContext | undefined; onLinked: () => void;
}>) {
  const heading = useId();
  const [stage, setStage] = useState<Stage>({ kind: "loading" });
  const active = useRef<AbortController | null>(null);
  const navigate = useNavigate();
  const retry = entry && entry !== continuation?.entry ? { entry, returnTo: "/account/settings", guided: false } : continuation;
  useEffect(() => {
    const request = new AbortController();
    active.current = request;
    const { signal } = request;
    async function read() {
      try {
        signal.throwIfAborted();
        const next: Stage = entry
          ? { kind: "choices", connections: await browserWorkConnections(entry, signal) }
          : { kind: "confirm", preview: await previewWorkLink(signal, bindingKeyId) };
        if (!signal.aborted) setStage(next);
      } catch (error) {
        if (!signal.aborted) setStage(failure(error));
      } finally {
        if (active.current === request) active.current = null;
      }
    }
    queueMicrotask(() => { void read(); });
    return () => { active.current?.abort(); active.current = null; };
  }, [bindingKeyId, entry]);

  async function startChoice(action: WorkConnectionChoice, entry: string, request: AbortController) {
    const url = await startWorkLink(entry, action.connection_id, request.signal, bindingKeyId);
    if (!request.signal.aborted && retry) {
      rememberWork("link", retry, bindingKeyId);
      window.location.assign(url);
    }
  }

  async function cancelConfirmation(confirmation: Extract<Stage, { kind: "confirm" }>, request: AbortController) {
    await cancelWorkLink(confirmation.preview.attemptId, request.signal, bindingKeyId);
    if (!request.signal.aborted) {
      forgetWork("link", bindingKeyId);
      await navigate("/account/settings", { replace: true });
    }
  }

  async function confirmConnection(confirmation: Extract<Stage, { kind: "confirm" }>, request: AbortController) {
    await confirmWorkLink(confirmation.preview, request.signal, bindingKeyId);
    if (!request.signal.aborted) {
      forgetWork("link", bindingKeyId);
      setStage({ kind: "linked" });
      onLinked();
    }
  }

  async function submit(action: WorkConnectionChoice | "confirm" | "cancel") {
    if (active.current) return;
    const request = new AbortController();
    active.current = request;
    try {
      setStage({ kind: "loading" });
      if (typeof action === "object" && entry) {
        await startChoice(action, entry, request);
      } else if (stage.kind === "confirm" && action === "cancel") {
        await cancelConfirmation(stage, request);
      } else if (stage.kind === "confirm" && action === "confirm") {
        await confirmConnection(stage, request);
      }
    } catch (error) {
      if (!request.signal.aborted) setStage(failure(error));
    } finally {
      if (active.current === request) active.current = null;
    }
  }

  return (
    <Paper component="section" aria-labelledby={heading} variant="outlined" sx={{ p: { xs: 2, sm: 3 } }}>
      <Stack spacing={2} sx={{ alignItems: "flex-start", overflowWrap: "anywhere" }}>
        <Typography id={heading} variant="h2" component="h2" sx={{ fontSize: { xs: "1.5rem", sm: "2rem" } }}>
          Compte professionnel
        </Typography>
        {stage.kind === "loading" && <Typography role="status">Vérification en cours…</Typography>}
        {stage.kind === "error" && <Alert severity="warning">{stage.message}</Alert>}
        {stage.kind === "choices" && (stage.connections.length
          ? stage.connections.map((choice) => <ActionButton key={choice.connection_id}
              onClick={() => { void submit(choice); }}>Lier {choice.label}</ActionButton>)
          : <Alert severity="warning">Aucune connexion disponible pour ce lien.</Alert>)}
        {stage.kind === "confirm" && <>
          <Typography>
            Utiliser <strong>{stage.preview.label}</strong> pour vous connecter à ce compte oodhive ?
            Vos autres méthodes de connexion et vos droits d’accès restent inchangés.
          </Typography>
          <ActionButton onClick={() => { void submit("confirm"); }}>Confirmer la liaison</ActionButton>
          <ActionButton emphasis="quiet" onClick={() => { void submit("cancel"); }}>
            Annuler
          </ActionButton>
        </>}
        {stage.kind === "linked" && <Typography role="status">Compte professionnel lié.</Typography>}
        {stage.kind === "error" && stage.reauthenticate && retry && (
          <Button component={Link} state={retry}
            to={retry.guided ? guidedExistingSignInPath : "/login?return_to=%2Faccount%2Fsettings"}>
            Se reconnecter pour lier ce compte
          </Button>
        )}
        {stage.kind === "error" && <Button component={Link} to="/account/settings"
          onClick={() => { forgetWork("link", bindingKeyId); }}>Retour aux paramètres</Button>}
      </Stack>
    </Paper>
  );
}
