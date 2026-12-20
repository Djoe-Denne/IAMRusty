import { Alert, Box, Button, Container, Divider, Stack, TextField, Typography } from "@mui/material";
import { useCallback, useEffect, useId, useRef, useState } from "react";
import { Link, useNavigate } from "react-router";
import { ActionButton } from "../../shared/ui/ActionButton";
import { ChoiceField } from "../../shared/ui/choices";
import { ConnectionPanel, CreateConnection } from "./Connections";
import { DirectoryPanel } from "./DirectoryPanel";
import { References } from "./References";
import {
  catalogue, clearPending, detail, discardTest, mutate, now, outstanding, Problem, readTest, recover, testKey,
  type Actor, type Change, type Outcome, type Pending, type PendingTest, type Scope, type Transport,
} from "./administration";
import { stateNames, uuid, type Catalogue, type Detail } from "./contract";

function OrganizationPicker() {
  const [id, setId] = useState("");
  const navigate = useNavigate();
  return (
    <Stack component="form" spacing={2} onSubmit={event => {
      event.preventDefault();
      if (uuid(id)) void navigate(`/work-connections/${id}`);
    }}>
      <Typography>Indiquez l’organisation que vous administrez. Seuls ses propriétaires et administrateurs peuvent continuer.</Typography>
      <Typography>Utilisez l’UUID indiqué à la fin du lien d’administration ou demandez-le au propriétaire.</Typography>
      <TextField fullWidth required autoFocus name="organization_id" label="Identifiant de l’organisation" value={id}
        slotProps={{ inputLabel: { shrink: true } }} error={!!id && !uuid(id)}
        helperText={id && !uuid(id) ? "Format invalide. Saisissez l’UUID seul, avec les quatre tirets."
          : "Exemple : 9f0c3210-4b95-45ac-809a-b86c6b0bd3a1"}
        onChange={event => { setId(event.target.value.trim().toLowerCase()); }} />
      <Box><ActionButton type="submit" disabled={!uuid(id)}>Ouvrir l’organisation</ActionButton></Box>
    </Stack>
  );
}

const unconfirmed = {
  created: "Création non confirmée.", drafted: "Enregistrement non confirmé.",
  test_started: "Démarrage du test non confirmé.", test_finished: "Résultat du test non confirmé.",
  enabled: "Activation non confirmée.", suspended: "Suspension non confirmée.",
  revoked: "Révocation non confirmée.", rolled_back: "Restauration non confirmée.",
  issue: "Création du lien non confirmée.", withdraw: "Retrait du lien non confirmé.",
};

function recoveryGuidance(pending: Pending, absent: boolean): string {
  if (absent) return "Aucun reçu disponible. Actualisez et contrôlez l’état avant toute nouvelle modification.";
  if ("expires" in pending) return "Confirmez cette opération avec le même identifiant.";
  return "Vérifiez le reçu avant toute nouvelle tentative.";
}

function Recovery({ pending, absent, retry, abandon }: Readonly<{
  pending: Pending; absent: boolean; retry: () => void; abandon: () => void;
}>) {
  const message = useId();
  const guidance = recoveryGuidance(pending, absent);
  return (
    <Alert severity="warning">
      <Typography id={message}>{unconfirmed[pending.fact]} {guidance}</Typography>
      <Typography variant="body2">Opération : {pending.id}</Typography>
      <Box sx={{ display: "flex", gap: 1, flexWrap: "wrap", mt: 1 }}>
        <ActionButton data-admin-focus aria-describedby={message} onClick={retry}>
          {"expires" in pending ? "Confirmer avec le même identifiant" : "Vérifier le reçu"}
        </ActionButton>
        {absent && <ActionButton emphasis="secondary" onClick={abandon}>Actualiser sans conclure</ActionButton>}
      </Box>
    </Alert>
  );
}

type View = { list: Catalogue; item?: Detail; missing?: boolean };
async function load(scope: Scope, signal: AbortSignal, selected?: string): Promise<View> {
  const list = await catalogue(scope, signal);
  const id = selected ?? list.connections[0]?.connection_id;
  if (!id) return { list };
  // A return selector is only a hint. Never read a removed connection or silently select its neighbour.
  if (!list.connections.some(item => item.connection_id === id)) return { list, missing: true };
  const item = await detail(scope, id, signal);
  return { list, item };
}

function Workspace({ scope, completion, initial, selection }: Readonly<{
  scope: Scope; completion?: PendingTest; initial: Pending | null; selection: string | undefined;
}>) {
  const [view, setView] = useState<View>();
  const [busy, setBusy] = useState(!completion && !initial);
  const [error, setError] = useState("");
  const [outcome, setOutcome] = useState<Outcome>();
  const [pending, setPending] = useState(initial);
  const [absent, setAbsent] = useState(false);
  const controller = useRef<AbortController | null>(null);
  const workspace = useRef<HTMLDivElement>(null);
  const selected = useRef(selection);
  const focusAfter = useRef<"admin" | "reference" | "keep">("admin");
  const forget = useCallback(() => {
    const section = workspace.current?.querySelector("[data-reference-focus]")?.parentElement;
    focusAfter.current = section?.contains(document.activeElement) ? "reference" : "keep";
    setOutcome(undefined);
  }, []);
  const item = view?.item;

  // The sharing controls unmount during recovery; the owner still holds the private entry.
  const issued = outcome?.reference;
  useEffect(() => {
    if (!issued?.entry) return;
    const timer = window.setTimeout(() => {
      focusAfter.current = "keep";
      setOutcome(current => current?.reference === issued ? undefined : current);
    }, Math.max(0, issued.expires * 1000 - Date.now()));
    return () => { window.clearTimeout(timer); };
  }, [issued]);

  useEffect(() => {
    if (busy) return;
    const target = focusAfter.current;
    focusAfter.current = "admin";
    if (target !== "keep") workspace.current?.querySelector<HTMLElement>(`[data-${target}-focus]`)?.focus();
  }, [busy, outcome]);

  const track = useCallback((task: (signal: AbortSignal) => Promise<void>) => {
    if (controller.current) return;
    const request = new AbortController();
    controller.current = request;
    void task(request.signal).catch((reason: unknown) => {
      if (request.signal.aborted) return;
      setOutcome(current => current?.connection ? undefined : current);
      let current: Pending | null;
      try { current = outstanding(scope); }
      catch {
        setView(undefined);
        setError("Stockage indisponible. Vérifiez le stockage de cet onglet avant de continuer.");
        return;
      }
      setPending(current);
      if (reason instanceof Problem) {
        if (reason.status === 404 && current) setAbsent(true);
        if ([401, 403, 404, 409].includes(reason.status)) {
          setView(undefined);
          setOutcome(undefined);
        }
        setError(!current || reason.status === 401 || reason.status === 403 ? reason.message : "");
      } else {
        setView(undefined);
        setOutcome(undefined);
        setError(current ? "" : "Impossible de confirmer la réponse. Vérifiez votre session et réessayez.");
      }
    }).finally(() => {
      if (controller.current !== request) return;
      controller.current = null;
      setBusy(false);
    });
  }, [scope]);

  function run(task: (signal: AbortSignal) => Promise<void>) {
    if (controller.current) return;
    setBusy(true);
    setError("");
    setAbsent(false);
    track(task);
  }

  const read = useCallback(async (signal: AbortSignal, id?: string) => {
    const updated = await load(scope, signal, id ?? selected.current);
    signal.throwIfAborted();
    if (updated.item) selected.current = updated.item.connection_id;
    if (updated.missing) setOutcome(undefined);
    setView(updated);
  }, [scope]);

  function refresh(id?: string) {
    setOutcome(current => current?.connection ? undefined : current);
    run(signal => read(signal, id));
  }

  useEffect(() => {
    if (!completion && !initial) track(read);
    const cancel = () => {
      controller.current?.abort();
      controller.current = null;
    };
    window.addEventListener("pagehide", cancel);
    return () => {
      cancel();
      window.removeEventListener("pagehide", cancel);
    };
  }, [completion, initial, read, track]);

  function execute(change?: Change) {
    run(async signal => {
      const previous = outstanding(scope);
      if (previous && change) {
        setPending(previous);
        return;
      }
      const result = previous ? await recover(scope, previous, signal)
        : change && await mutate(scope, change, signal);
      signal.throwIfAborted();
      if (!result) return;
      setPending(null);
      if (result.test) {
        try {
          const url = await scope.start(scope.bindingKeyId, result.test.test, signal);
          signal.throwIfAborted();
          window.location.assign(url);
          return;
        } catch {
          signal.throwIfAborted();
          discardTest(scope, result.test);
          setView(undefined);
          throw new Problem("Le test n’a pas pu démarrer. Actualisez puis relancez le test.");
        }
      }
      focusAfter.current = result.connection ? "admin" : "reference";
      setOutcome(result);
      if (!completion && result.connection) {
        setView(undefined);
        await read(signal, result.connection);
      }
    });
  }

  function content() {
    if (pending) {
      return <Recovery pending={pending} absent={absent} retry={() => { execute(); }} abandon={() => {
        clearPending(scope);
        setPending(null);
        if (!completion) refresh();
      }} />;
    }
    if (completion) {
      return !outcome && (
        <Stack spacing={2}>
          <Typography>Connexion : {completion.connection}</Typography>
          <Typography>Demandez le résultat du test à l’annuaire. Cette action ne modifie pas la connexion active.</Typography>
          <Box><ActionButton data-admin-focus onClick={() => { execute({ fact: "test_finished", pending: completion }); }}>
            Terminer le test
          </ActionButton></Box>
        </Stack>
      );
    }
    return (
      <Stack spacing={3}>
        <Box sx={{ display: "flex", gap: 1, flexWrap: "wrap", alignItems: "center" }}>
          <ActionButton emphasis="secondary" onClick={() => { refresh(item?.connection_id); }}>Actualiser</ActionButton>
          <Button component={Link} to="/work-connections">Changer d’organisation</Button>
        </Box>
        {view && <>
          {view.missing && <Alert severity="warning" tabIndex={-1} data-admin-focus>
            La connexion sélectionnée ne figure plus dans cette organisation.
          </Alert>}
          {(view.list.connections.length > 1 || (view.missing && view.list.connections.length > 0)) &&
            <ChoiceField label="Connexion" value={item?.connection_id ?? ""}
              options={[...(item ? [] : [{ value: "", label: "Choisir une connexion", disabled: true }]),
                ...view.list.connections.map(entry => ({
                  value: entry.connection_id, label: `${entry.label} · ${stateNames[entry.state]} · ${entry.connection_id}`,
                }))]} onChange={refresh} />}
          {item && <ConnectionPanel key={`${item.connection_id}:${String(item.version)}`} item={item} submit={execute} />}
          <CreateConnection key={view.list.registrations.map(entry => entry.registration_id).join(":")}
            registrations={view.list.registrations} submit={execute} />
          <Divider />
          <References key={outcome?.reference?.id ?? "new"} issued={outcome?.reference} forget={forget}
            enabled={view.list.connections.some(entry => entry.state === "enabled")} submit={execute} />
        </>}
      </Stack>
    );
  }

  return (
    <Stack ref={workspace} spacing={2}>
      <Typography>Organisation : {scope.organization}</Typography>
      {busy && <Typography role="status">Opération en cours…</Typography>}
      {error && <Alert data-admin-focus tabIndex={-1} severity="error">{error}</Alert>}
      {!pending && outcome && <Alert role="status" severity={outcome.failed ? "error" : "success"}>{outcome.message}</Alert>}
      <Box component="fieldset" disabled={busy} aria-busy={busy} sx={{ border: 0, m: 0, p: 0, minWidth: 0 }}>
        {content()}
      </Box>
      {completion && <Button component={Link} replace to={`/work-connections/${scope.organization}`} data-admin-focus
        state={{ organization: scope.organization, testedConnection: completion.connection }}>
        Retour à l’organisation
      </Button>}
    </Stack>
  );
}

type Screen = { kind: "picker" } | { kind: "error"; message: string }
  | { kind: "workspace"; scope: Scope; initial: Pending | null; completion?: PendingTest };

function resolveScreen(actor: Actor, transport: Transport, organization: string | undefined, callback: boolean): Screen {
  try {
    if (callback) {
      const completion = readTest(sessionStorage.getItem(testKey) ?? "", actor, now());
      const scope = { ...actor, ...transport, organization: completion.organization };
      return { kind: "workspace", scope, initial: outstanding(scope), completion };
    }
    if (!organization) return { kind: "picker" };
    if (!uuid(organization)) return { kind: "error", message: "Identifiant d’organisation invalide." };
    const scope = { ...actor, ...transport, organization };
    return { kind: "workspace", scope, initial: outstanding(scope) };
  } catch (reason) {
    return { kind: "error", message: reason instanceof Problem ? reason.message
      : "Données de reprise indisponibles ou invalides. Vérifiez le stockage de cet onglet." };
  }
}

export function WorkAdminPage({ actor, transport, organization, callback, selection }: Readonly<{
  actor: Actor; transport: Transport; organization: string | undefined; callback: boolean; selection: string | undefined;
}>) {
  const [screen] = useState(() => resolveScreen(actor, transport, organization, callback));
  const [directory, setDirectory] = useState(false);
  const sectionName = directory ? "Annuaire et accès" : "Connexions professionnelles";
  return (
    <Container maxWidth="md" sx={{ py: 4, overflowWrap: "anywhere" }}>
      <Stack spacing={3}>
        <Box sx={{ display: "flex", alignItems: "center", flexWrap: "wrap", justifyContent: "space-between", gap: 1 }}>
          <Button component={Link} to="/account/settings">Paramètres du compte</Button>
          {screen.kind === "workspace" && !callback && <Button variant="outlined"
            onClick={() => { setDirectory(value => !value); }}>
            {directory ? "Connexions professionnelles" : "Annuaire et accès"}
          </Button>}
        </Box>
        <Typography variant="h4" component="h1" sx={{ fontFamily: "h2.fontFamily", fontWeight: "h2.fontWeight" }}>
          {callback ? "Résultat du test" : sectionName}
        </Typography>
        {screen.kind === "picker" && <OrganizationPicker />}
        {screen.kind === "error" && <>
          <Alert severity="error">{screen.message}</Alert>
          <Button component={Link} to="/work-connections">Choisir une organisation</Button>
        </>}
        {screen.kind === "workspace" && (directory
          ? <DirectoryPanel scope={screen.scope} /> : <Workspace {...screen} selection={selection} />)}
      </Stack>
    </Container>
  );
}
