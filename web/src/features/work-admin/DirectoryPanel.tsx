import {
  Alert, Box, Button, Checkbox, Divider, FormControlLabel, Paper, Stack, TextField, Typography,
} from "@mui/material";
import { useCallback, useEffect, useRef, useState } from "react";
import { ActionButton } from "../../shared/ui/ActionButton";
import { ChoiceField } from "../../shared/ui/choices";
import { Problem, type Scope } from "./administration";
import { uuid } from "./contract";
import {
  changeDirectory, loadDirectory, sourceNames, stateLabels,
  type Account, type Change, type Directory, type Enrollment, type Publication, type Review, type Rule,
  type Response, type Withdrawal,
} from "./directory";

type Submit = (change: Change) => void;
type Decision =
  | { kind: "mapping"; rule: Rule }
  | { kind: "removal"; rule: Rule }
  | { kind: "withdrawal"; account: Account; status: Withdrawal }
  | { kind: "recovery"; account: Account; review: Review }
  | { kind: "empty"; review: Review };

function receiptMessage(result: Extract<Response, { result: "resolution" | "rule" | "managed" }>) {
  if (result.result === "managed") return "Source enregistrée.";
  if (result.result === "rule") return result.rule.confirmed ? "Règle activée." : "Règle retirée.";
  return result.applied_revision === null ? "Demande retirée sans modification." :
    `Décision appliquée à la révision ${String(result.applied_revision)}.`;
}

function useDirectory(scope: Scope) {
  const [current, setCurrent] = useState<Directory>();
  const [decision, setDecision] = useState<Decision>();
  const [busy, setBusy] = useState(true);
  const [error, setError] = useState("");
  const [message, setMessage] = useState("");
  const pending = useRef<AbortController | null>(null);
  const panel = useRef<HTMLDivElement>(null);

  const run = useCallback((operation: (signal: AbortSignal) => Promise<void>) => {
    if (pending.current) return;
    const request = new AbortController();
    pending.current = request;
    setBusy(true);
    setError("");
    setMessage("");
    setDecision(undefined);
    void operation(request.signal).catch((reason: unknown) => {
      if (request.signal.aborted) return;
      setCurrent(undefined);
      setError(reason instanceof Problem ? reason.message :
        "Résultat indisponible. Relisez l’état de l’annuaire avant toute nouvelle action.");
    }).finally(() => {
      if (pending.current !== request) return;
      pending.current = null;
      setBusy(false);
    });
  }, []);

  const refresh = useCallback(() => {
    run(async signal => {
      const state = await loadDirectory(scope, signal);
      if (!signal.aborted) setCurrent(state);
    });
  }, [run, scope]);

  useEffect(() => {
    refresh();
    return () => {
      pending.current?.abort();
      pending.current = null;
    };
  }, [refresh]);

  useEffect(() => {
    if (!busy) panel.current?.querySelector<HTMLElement>("[data-directory-focus]")?.focus();
  }, [busy, decision]);

  const submit: Submit = change => {
    if (!current) return;
    run(async signal => {
      const result = await changeDirectory(scope, signal, current, change);
      signal.throwIfAborted();
      if (result.result === "status" || result.result === "enrollment") {
        setCurrent(result);
        return;
      }
      if (result.result === "withdrawal") {
        if (change.action !== "check_withdrawal") throw new Error("Unexpected withdrawal response");
        setDecision({ kind: "withdrawal", account: { issuer: change.issuer, subject: change.subject }, status: result });
        return;
      }
      if (result.result === "review") {
        if (change.action === "review_recovery") {
          setDecision({ kind: "recovery", account: { issuer: change.issuer, subject: change.subject }, review: result.preview });
        } else {
          setDecision({ kind: "empty", review: result.preview });
        }
        return;
      }
      if (result.result === "rule" && change.action === "preview") {
        setDecision({ kind: "mapping", rule: result.rule });
        return;
      }
      // Re-read the authoritative state after a commit. Never replay a mutation on timeout.
      const next = await loadDirectory(scope, signal);
      signal.throwIfAborted();
      setCurrent(next);
      setMessage(receiptMessage(result));
    });
  };
  return { current, decision, setDecision, busy, error, message, panel, refresh, submit };
}

function EnrollmentForm({ pending, submit }: Readonly<{ pending: Enrollment | null; submit: Submit }>) {
  const [profile, setProfile] = useState(pending?.profile_id ?? "");
  const [population, setPopulation] = useState(pending?.binding_id ?? "");
  const [confirmed, setConfirmed] = useState(false);
  const ready = uuid(profile) && uuid(population) && confirmed;
  return (
    <Stack component="form" spacing={2} onSubmit={event => {
      event.preventDefault();
      if (ready) submit({ action: "enroll", enrollment_id: pending?.enrollment_id ?? crypto.randomUUID(),
        profile_id: profile, binding_id: population });
    }}>
      <Typography variant="h5" component="h2">Choisir la source de l’annuaire</Typography>
      <Typography>Utilisez les deux identifiants transmis par votre équipe informatique.
        Cette source sera seule responsable des personnes, des groupes et des appartenances.</Typography>
      {pending && <Alert severity="warning">Activation en attente. L’administrateur à l’origine de la demande peut
        reprendre cette opération avec les mêmes identifiants.</Alert>}
      <TextField label="Profil de la source" multiline maxRows={2} value={profile} disabled={Boolean(pending)}
        onChange={event => { setProfile(event.target.value.trim()); setConfirmed(false); }}
        error={Boolean(profile) && !uuid(profile)} helperText="Identifiant du profil approuvé (UUID)." />
      <TextField label="Population" multiline maxRows={2} value={population} disabled={Boolean(pending)}
        onChange={event => { setPopulation(event.target.value.trim()); setConfirmed(false); }}
        error={Boolean(population) && !uuid(population)} helperText="Identifiant de la population à synchroniser (UUID)." />
      <Alert severity="warning">Dès l’activation, les modifications locales des connexions professionnelles sont
        verrouillées. L’import ne lie aucun compte et n’accorde aucun droit à lui seul.</Alert>
      <FormControlLabel control={<Checkbox checked={confirmed} onChange={event => { setConfirmed(event.target.checked); }} />}
        label="Je confirme cette source pour cette population" />
      <Box><ActionButton type="submit" disabled={!ready}>
        {pending ? "Reprendre l’activation" : "Activer la synchronisation"}
      </ActionButton></Box>
    </Stack>
  );
}

function PublicationSummary({ state, submit }: Readonly<{ state: Publication; submit: Submit }>) {
  const counts = state.report;
  const warning = ["incomplete", "review", "stale"].includes(state.state);
  return (
    <Paper variant="outlined" sx={{ p: { xs: 2, sm: 3 } }}>
      <Stack spacing={2}>
        <Box>
          <Typography variant="overline">{sourceNames[state.kind]} · Révision {state.revision}</Typography>
          <Typography variant="h5" component="h2" aria-live="polite">{stateLabels[state.state]}</Typography>
        </Box>
        {warning && <Alert severity="warning">La dernière publication reste en vigueur.
          Aucune absence n’est déduite d’un import incomplet.</Alert>}
        {counts && <>
          <Typography variant="body2">Changements publiés · Position {state.cursor}</Typography>
          <Box component="dl" sx={{ m: 0, display: "grid", gap: 2,
            gridTemplateColumns: "repeat(auto-fit, minmax(112px, 1fr))" }}>
            {Object.entries({ Personnes: counts.people, Groupes: counts.groups, Appartenances: counts.edges,
              Retraits: counts.withdrawals }).map(([label, count]) => (
              <Box key={label}>
                <Typography component="dt" color="text.secondary" variant="body2">{label}</Typography>
                <Typography component="dd" variant="h5" sx={{ m: 0 }}>{count}</Typography>
              </Box>
            ))}
          </Box>
          <Typography variant="body2">{counts.unresolved === 1 ? "1 personne sans liaison confirmée" :
            `${String(counts.unresolved)} personnes sans liaison confirmée`} dans l’annuaire à cette révision.</Typography>
        </>}
        <Box component="details">
          <Typography component="summary" sx={{ cursor: "pointer" }}>Identifiants de la source</Typography>
          <Typography variant="body2">Profil : {state.profile_id}</Typography>
          <Typography variant="body2">Population : {state.binding_id}</Typography>
        </Box>
        {state.pending_approval && <Alert severity="warning">Une confirmation reste à vérifier.
          <Button onClick={() => { submit({ action: "settle" }); }}>Résoudre la demande en attente</Button>
        </Alert>}
        <Stack direction="row" useFlexGap sx={{ flexWrap: "wrap" }} spacing={1}>
          {state.kind !== "Scim" && <ActionButton onClick={() => { submit({ action: "pull" }); }}>
            Synchroniser
          </ActionButton>}
          {state.state === "review" && <ActionButton emphasis="secondary"
            onClick={() => { submit({ action: "review_empty" }); }}>Examiner l’import vide</ActionButton>}
        </Stack>
      </Stack>
    </Paper>
  );
}

function ruleDescription(state: Publication, rule: Rule) {
  const { project_id, access } = rule.mapping;
  return `${groupName(state, rule)} · ${access === "read" ? "Lecture" : "Écriture"} · `
    + (project_id === null ? "Organisation" : `Projet ${project_id}`);
}

function groupName(state: Publication, rule: Rule) {
  return state.groups.find(group => group.id === rule.mapping.group_id)?.label ?? "Groupe absent";
}

function MappingForm({ state, submit }: Readonly<{ state: Publication; submit: Submit }>) {
  const [group, setGroup] = useState("");
  const [scope, setScope] = useState("organization");
  const [project, setProject] = useState("");
  const [access, setAccess] = useState<"read" | "write">("read");
  const ready = state.groups.some(item => item.id === group) && (scope === "organization" || uuid(project));
  const labels = new Map<string, number>();
  for (const item of state.groups) labels.set(item.label, (labels.get(item.label) ?? 0) + 1);
  return (
    <Stack component="form" spacing={2} onSubmit={event => {
      event.preventDefault();
      if (ready) submit({ action: "preview", mapping: {
        group_id: group, access, project_id: scope === "organization" ? null : project,
      } });
    }}>
      <ChoiceField label="Groupe" value={group} onChange={setGroup} options={[
        { value: "", label: "Choisir un groupe", disabled: true },
        ...state.groups.map(item => ({
          value: item.id, label: labels.get(item.label) === 1 ? item.label : `${item.label} · ${item.id}`,
        })),
      ]} />
      <Stack direction={{ xs: "column", sm: "row" }} spacing={2}>
        <ChoiceField label="Périmètre" value={scope} onChange={setScope}
          options={[{ value: "organization", label: "Organisation" }, { value: "project", label: "Projet" }]} />
        <ChoiceField label="Droit" value={access} onChange={value => { setAccess(value === "write" ? "write" : "read"); }}
          options={[{ value: "read", label: "Lecture" }, { value: "write", label: "Écriture" }]} />
      </Stack>
      {scope === "project" && <TextField label="Identifiant du projet" multiline maxRows={2} value={project}
        onChange={event => { setProject(event.target.value.trim()); }} error={Boolean(project) && !uuid(project)} />}
      <Box><ActionButton type="submit" disabled={!ready}>Prévisualiser la règle</ActionButton></Box>
    </Stack>
  );
}

function WithdrawalForm({ submit }: Readonly<{ submit: Submit }>) {
  const [issuer, setIssuer] = useState("");
  const [subject, setSubject] = useState("");
  const ready = issuer.length > 0 && issuer.length <= 256 && uuid(subject);
  return (
    <Stack component="form" spacing={2} onSubmit={event => {
      event.preventDefault();
      if (ready) submit({ action: "check_withdrawal", issuer, subject });
    }}>
      <Typography variant="h5" component="h2">Retrait d’accès</Typography>
      <Typography>Vérifiez un compte dans cette organisation. Une désactivation confirmée
        bloque aussi les droits accordés directement.</Typography>
      <TextField label="Émetteur du compte" multiline maxRows={3} value={issuer} onChange={event => { setIssuer(event.target.value.trim()); }}
        helperText="Adresse exacte de l’émetteur, telle qu’enregistrée pour le compte." />
      <TextField label="Identifiant du compte" multiline maxRows={2} value={subject} onChange={event => { setSubject(event.target.value.trim()); }}
        error={Boolean(subject) && !uuid(subject)} helperText="UUID du compte. Une adresse e-mail ne suffit pas." />
      <Box><ActionButton type="submit" emphasis="secondary" disabled={!ready}>Vérifier le retrait</ActionButton></Box>
    </Stack>
  );
}

function withdrawalLabel(status: Withdrawal) {
  if (status.effective) return "Retrait effectif";
  return status.associated ? "Aucun retrait confirmé" : "Compte sans liaison confirmée";
}

function Confirmation({ decision, state, submit, cancel }: Readonly<{
  decision: Decision; state: Publication; submit: Submit; cancel: () => void;
}>) {
  const actions = (label: string, change: Change) => (
    <Stack direction="row" sx={{ flexWrap: "wrap" }} useFlexGap spacing={1}>
      <ActionButton data-directory-focus onClick={() => { submit(change); }}>{label}</ActionButton>
      <Button onClick={cancel}>Annuler</Button>
    </Stack>
  );
  if (decision.kind === "withdrawal") {
    const { effective, active, associated } = decision.status;
    return <Stack spacing={2}>
      <Typography variant="h5" component="h2" tabIndex={-1} data-directory-focus>
        {withdrawalLabel(decision.status)}
      </Typography>
      <Typography>{decision.account.subject} · {decision.account.issuer}</Typography>
      {effective && active && associated
        ? actions("Examiner le rétablissement", { action: "review_recovery", ...decision.account })
        : <Box><Button onClick={cancel}>Fermer</Button></Box>}
    </Stack>;
  }
  if (decision.kind === "mapping" || decision.kind === "removal") {
    const remove = decision.kind === "removal";
    return <Stack spacing={2}>
      <Typography variant="h5" component="h2">{remove ? "Retirer cette règle" : "Effet de la règle"}</Typography>
      <Typography>{ruleDescription(state, decision.rule)}</Typography>
      <Typography variant="body2">Groupe : {decision.rule.mapping.group_id}</Typography>
      <Typography>{remove ? "Les autres règles et les droits directs restent en vigueur."
        : "Seuls les membres actifs de ce groupe avec une liaison confirmée recevront ce droit."}</Typography>
      {remove ? actions("Confirmer le retrait", { action: "revoke", rule_id: decision.rule.id })
        : actions("Confirmer la règle", { action: "confirm", preview_id: decision.rule.id })}
    </Stack>;
  }
  return <Stack spacing={2}>
    <Typography variant="h5" component="h2">Révision {decision.review.revision} · Décision à confirmer</Typography>
    {decision.kind === "empty"
      ? <Alert severity="warning">Cet import vide retirera l’accès de {decision.review.affected} personnes.</Alert>
      : <Typography>Le compte {decision.account.subject} ({decision.account.issuer}) est à nouveau actif à la source.
        Seuls ses droits actuels pourront s’appliquer.</Typography>}
    {actions(decision.kind === "empty" ? "Confirmer l’import vide" : "Confirmer le rétablissement",
      { action: "approve", review_id: decision.review.id })}
  </Stack>;
}

export function DirectoryPanel({ scope }: Readonly<{ scope: Scope }>) {
  const { current, decision, setDecision, busy, error, message, panel, refresh, submit } = useDirectory(scope);
  return (
    <Stack spacing={3} ref={panel} aria-busy={busy}>
      <Box sx={{ display: "flex", alignItems: "center", flexWrap: "wrap", justifyContent: "space-between", gap: 1 }}>
        <Typography color="text.secondary" variant="body2">Organisation : {scope.organization}</Typography>
        <Button onClick={refresh} disabled={busy}>Actualiser l’annuaire</Button>
      </Box>
      {busy && <Typography role="status">Vérification en cours…</Typography>}
      {error && <Alert severity="error" tabIndex={-1} data-directory-focus>{error}</Alert>}
      {message && <Alert severity="success" role="status" tabIndex={-1} data-directory-focus>{message}</Alert>}
      {!busy && current?.result === "enrollment" && <EnrollmentForm pending={current.pending} submit={submit} />}
      {!busy && current?.result === "status" && <>
        <PublicationSummary state={current} submit={submit} />
        {decision && <Paper variant="outlined" sx={{ p: 2, borderColor: "primary.main" }}>
          <Confirmation decision={decision} state={current} submit={submit} cancel={() => { setDecision(undefined); }} />
        </Paper>}
        <Stack spacing={2}>
          <Box>
            <Typography variant="h5" component="h2">Règles de groupe</Typography>
            <Typography>Le nom d’un groupe ne donne aucun droit. Chaque règle accorde un seul droit.</Typography>
          </Box>
          {current.rules.length === 0 && <Typography color="text.secondary">Aucune règle active.</Typography>}
          {current.rules.map(rule => (
            <Box key={rule.id}>
              <Typography>{ruleDescription(current, rule)}</Typography>
              <Typography color="text.secondary" variant="body2">Groupe : {rule.mapping.group_id}</Typography>
              <Button disabled={Boolean(decision)} onClick={() => { setDecision({ kind: "removal", rule }); }}
                aria-label={`Retirer la règle de ${groupName(current, rule)}`}>Retirer la règle</Button>
            </Box>
          ))}
          {!decision && current.groups.length > 0 && <MappingForm state={current} submit={submit} />}
        </Stack>
        {!decision && <><Divider /><WithdrawalForm submit={submit} /></>}
      </>}
    </Stack>
  );
}
