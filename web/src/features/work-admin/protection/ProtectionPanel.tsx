import { Alert, Box, Button, Divider, Paper, Stack, TextField, Typography } from "@mui/material";
import { useCallback, useEffect, useRef, useState } from "react";
import { ActionButton } from "../../../shared/ui/ActionButton";
import { uuid } from "../contract";
import {
  choices, keyVersion, operations, outcomes, phases, protectionReport, receipt,
  type Change, type Report, type RequestProtection,
} from "./contract";
import { Backups, Dependencies, History, timestamp } from "./ProtectionRecords";

type Props = { organization: string; keyId: string; request: RequestProtection };
type Controls = { report: Report; send: (action: Change) => void };
const messages = {
  setup_required: "Les contenus privés restent bloqués jusqu’à la réussite du test de chiffrement et de déchiffrement.",
  ready: "Chaque nouvel accès dépend de l’autorisation du service de clés.",
  withdrawn: "Seule l’administration de récupération reste disponible. Rétablissez les droits sur la clé avant de la tester.",
  unavailable: "Les accès aux contenus sont suspendus. Vérifiez le service de clés et ses autorisations, puis rétablissez l’accès.",
  lost: "Cette version est définitivement perdue. Les contenus et sauvegardes qui en dépendent sont irrécupérables.",
};

function failure(status: number) {
  if (status === 403 || status === 404) return "Administration refusée. Vérifiez votre compte et l’organisation.";
  if (status === 401) return "Session expirée. Reconnectez-vous pour continuer.";
  if (status === 409) return "L’état a changé. Actualisez et vérifiez la situation avant toute autre action.";
  return "Résultat non confirmé. Actualisez avant de réessayer.";
}

function useReport({ organization, keyId, request }: Props) {
  const [report, setReport] = useState<Report>();
  const [error, setError] = useState("");
  const [busy, setBusy] = useState(true);
  const active = useRef<AbortController | null>(null);

  const run = useCallback((update?: { current: Report; change: Change }) => {
    if (active.current) return;
    const operation = new AbortController();
    active.current = operation;
    setBusy(true);
    setError("");
    const body = update && { ...update.change, generation: update.current.generation };
    void request(keyId, organization, operation.signal, body).then(({ status, value }) => {
      if (operation.signal.aborted) return;
      if (status !== 200) {
        setReport(undefined);
        setError(failure(status));
        return;
      }
      setReport(update ? receipt(value, update.current, update.change) : protectionReport(value, organization));
    }).catch(() => {
      if (operation.signal.aborted) return;
      setReport(undefined);
      setError(failure(0));
    }).finally(() => {
      if (active.current !== operation) return;
      active.current = null;
      setBusy(false);
    });
  }, [keyId, organization, request]);

  useEffect(() => {
    run();
    return () => {
      active.current?.abort();
      active.current = null;
    };
  }, [run]);

  return {
    report, error, busy, refresh: () => { run(); },
    send: (change: Change) => { if (report) run({ current: report, change }); },
  };
}

function Binding({ report, send }: Readonly<Controls>) {
  const [reference, setReference] = useState(report.reference ?? "");
  const external = report.mode === "enterprise";
  return (
    <Stack spacing={2}>
      <Typography component="h2" variant="h5">Vérification de la clé</Typography>
      {external ? (
        <TextField label="Référence de clé" value={reference} autoComplete="off"
          onChange={event => { setReference(event.target.value.trim().toLowerCase()); }}
          error={!!reference && !uuid(reference)}
          helperText="UUID approuvé pour cette organisation. Ne saisissez jamais la clé, un jeton ou une adresse de serveur." />
      ) : <Typography>oodhive vérifiera la clé attribuée à ce mode pour votre organisation.</Typography>}
      <Box><ActionButton disabled={external && !uuid(reference)}
        onClick={() => { send(external ? { action: "verify", reference } : { action: "verify" }); }}>
        Vérifier la clé
      </ActionButton></Box>
    </Stack>
  );
}

function Rotation({ report, send }: Readonly<Controls>) {
  const [input, setInput] = useState("");
  const version = Number(input);
  const valid = /^[1-9]\d{0,9}$/.test(input) && keyVersion(version) && version > (report.version ?? 0);
  return (
    <Stack spacing={2}>
      <Typography component="h2" variant="h5">Changer de version</Typography>
      <Typography>Créez d’abord la nouvelle version dans le service de clés. Après vérification, les nouvelles
        écritures l’utiliseront. Les anciennes données et sauvegardes doivent être traitées séparément.</Typography>
      <Stack direction={{ xs: "column", sm: "row" }} spacing={2} sx={{ alignItems: { sm: "start" } }}>
        <TextField label="Nouvelle version" value={input} error={!!input && !valid}
          slotProps={{ htmlInput: { inputMode: "numeric", maxLength: 10 } }}
          helperText={input && !valid ? "Indiquez un entier supérieur à la version active." : "Dernière version publiée par le service."}
          onChange={event => { setInput(event.target.value); }} />
        <ActionButton emphasis="secondary" disabled={!valid} onClick={() => { send({ action: "rotate", version }); }}>
          Vérifier et activer
        </ActionButton>
      </Stack>
    </Stack>
  );
}

function Cutoff({ report, send }: Readonly<Controls>) {
  const [confirm, setConfirm] = useState(false);
  const trigger = useRef<HTMLButtonElement>(null);
  const accept = useRef<HTMLButtonElement>(null);
  useEffect(() => {
    if (confirm) accept.current?.focus();
  }, [confirm]);
  return (
    <Stack spacing={2}>
      {(report.phase === "withdrawn" || report.phase === "unavailable") && (
        <Box><ActionButton onClick={() => { send({ action: "restore" }); }}>Vérifier et rétablir</ActionButton></Box>
      )}
      {(report.phase === "ready" || report.phase === "unavailable") && <Box>
        <Button ref={trigger} color="error" variant="outlined" onClick={() => { setConfirm(true); }}>Retirer l’accès</Button>
        {confirm && <Stack spacing={2} sx={{ mt: 2 }}>
          <Alert severity="warning" id="withdraw-warning">Retirer l’accès à l’organisation {report.organization} bloque
            immédiatement toute nouvelle lecture, écriture, recherche et restauration. Les données déjà communiquées restent
            accessibles à leurs destinataires. Une nouvelle vérification sera nécessaire pour rétablir l’accès.</Alert>
          <Stack direction={{ xs: "column", sm: "row" }} spacing={1}>
            <Button ref={accept} aria-describedby="withdraw-warning" variant="contained" color="error"
              onClick={() => { send({ action: "withdraw" }); }}>Confirmer le retrait</Button>
            <Button onClick={() => { setConfirm(false); trigger.current?.focus(); }}>Annuler</Button>
          </Stack>
        </Stack>}
      </Box>}
    </Stack>
  );
}

function CurrentState({ report }: Readonly<{ report: Report }>) {
  const choice = choices[report.mode];
  const latest = report.history[0];
  return (
    <Paper variant="outlined" sx={{ p: { xs: 2, sm: 3 } }}>
      <Stack spacing={1.5}>
        <Typography sx={{ typography: "button", color: "primary.main" }}>{choice.name}</Typography>
        <Typography component="h1" tabIndex={-1} data-protection-focus variant="h2" sx={{ fontSize: "clamp(2rem, 5vw, 3rem)" }}>
          {phases[report.phase]}
        </Typography>
        <Typography>{messages[report.phase]}</Typography>
        <Typography color="text.secondary">{choice.detail}</Typography>
        {report.reference && <Box>
          <Typography sx={{ fontWeight: 700 }}>Référence enregistrée · version {report.version}</Typography>
          <Typography>{report.reference}</Typography>
        </Box>}
        {report.verified_at && <Typography>Dernière vérification réussie : {timestamp(report.verified_at)}</Typography>}
        {latest && report.last_outcome !== "setup_required" && (
          <Alert role="status" severity={report.last_outcome === "passed" ? "success" : "warning"}>
            {operations[latest.operation]} · {outcomes[report.last_outcome]}
          </Alert>
        )}
      </Stack>
    </Paper>
  );
}

export function ProtectionPanel(props: Readonly<Props>) {
  const { report, error, busy, refresh, send } = useReport(props);
  const panel = useRef<HTMLDivElement>(null);
  useEffect(() => {
    if (!busy) panel.current?.querySelector<HTMLElement>("[data-protection-focus]")?.focus();
  }, [busy]);
  return (
    <Stack ref={panel} spacing={3}>
      <Stack direction={{ xs: "column", sm: "row" }} spacing={2} sx={{ justifyContent: "space-between", alignItems: { sm: "center" } }}>
        <Box>
          <Typography sx={{ fontWeight: 700 }}>Chiffrement de l’organisation</Typography>
          <Typography color="text.secondary">{props.organization}</Typography>
        </Box>
        <Button onClick={refresh} variant="outlined" disabled={busy}>Actualiser</Button>
      </Stack>
      {busy && <Typography role="status">Vérification en cours…</Typography>}
      {error && <Alert severity="error" tabIndex={-1} data-protection-focus>{error}</Alert>}
      {report && <Stack component="fieldset" key={report.generation} disabled={busy} spacing={3}
        sx={{ m: 0, border: 0, minWidth: 0, p: 0 }} aria-busy={busy}>
        <CurrentState report={report} />
        {(report.phase === "setup_required" || report.phase === "ready") && <Binding report={report} send={send} />}
        {report.phase === "ready" && <><Divider /><Rotation report={report} send={send} /></>}
        {report.phase !== "setup_required" && <>
          <Divider />
          <Dependencies report={report} send={send} />
          <Backups report={report} send={send} />
          <Cutoff report={report} send={send} />
        </>}
        <Divider />
        <History report={report} />
      </Stack>}
    </Stack>
  );
}
