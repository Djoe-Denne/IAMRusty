import { Alert, Box, Chip, Divider, Paper, Stack, TextField, Typography } from "@mui/material";
import { useRef, useState } from "react";
import { ActionButton } from "../../shared/ui/ActionButton";
import { ChoiceField } from "../../shared/ui/choices";
import type { Change } from "./administration";
import { restorable, stateNames, testNames, validLabel, type Catalogue, type Detail } from "./contract";

type Submit = { submit: (change: Change) => void };
const row = { display: "flex", flexWrap: "wrap", alignItems: "center", gap: 1 } as const;

function Label({ value, update }: Readonly<{ value: string; update: (label: string) => void }>) {
  const invalid = !!value && !validLabel(value);
  return <TextField required fullWidth name="label" label="Nom affiché" value={value}
    onChange={event => { update(event.target.value); }} error={invalid}
    helperText={invalid ? "128 octets maximum, sans espaces aux extrémités ni caractères de contrôle."
      : "Ce nom permettra aux membres de reconnaître l’annuaire."} />;
}

export function CreateConnection({ registrations, submit }: Pick<Catalogue, "registrations"> & Submit) {
  const [selected, setSelected] = useState(registrations[0]?.registration_id ?? "");
  const [label, setLabel] = useState("");
  const option = registrations.find(item => item.registration_id === selected);
  if (!registrations.length) return <Typography>Aucun autre annuaire approuvé à ajouter.</Typography>;
  return (
    <Stack component="form" aria-label="Nouvelle connexion" spacing={2} onSubmit={event => {
      event.preventDefault();
      if (option && validLabel(label)) submit({ fact: "created", registration: option.registration_id, label });
    }}>
      <Typography variant="h5" component="h2" tabIndex={-1} data-admin-focus>Nouvelle connexion</Typography>
      <ChoiceField label="Annuaire approuvé" value={selected} onChange={setSelected}
        options={registrations.map(item => ({
          value: item.registration_id, label: `${item.protocol.toUpperCase()} · ${item.registration_id}`,
        }))} />
      {option && <Typography variant="body2">{option.registration_id} · configuration {option.default_version}</Typography>}
      <Label value={label} update={setLabel} />
      <Box><ActionButton type="submit" disabled={!option || !validLabel(label)}>Créer le brouillon</ActionButton></Box>
    </Stack>
  );
}

function EditDraft({ item, submit }: { item: Detail } & Submit) {
  const [label, setLabel] = useState(item.label);
  const versions = item.configuration_versions;
  const [version, setVersion] = useState(versions.includes(item.configuration_version) ? String(item.configuration_version) : "");
  const approved = versions.find(value => String(value) === version);
  return (
    <Box component="details">
      <Typography component="summary" sx={{ cursor: "pointer", py: 1 }}>Modifier le brouillon</Typography>
      <Stack component="form" aria-label="Modifier le brouillon" spacing={2} sx={{ mt: 1 }} onSubmit={event => {
        event.preventDefault();
        if (approved && validLabel(label)) submit({
          fact: "drafted", connection: item.connection_id, version: item.version,
          body: { label, configuration_version: approved },
        });
      }}>
        <Label value={label} update={setLabel} />
        <ChoiceField label="Configuration approuvée" onChange={setVersion} value={version}
          options={[{ value: "", label: "Choisir une configuration", disabled: true },
            ...versions.map(value => ({ value: String(value), label: `Version ${String(value)}` }))]} />
        <Typography>Chaque modification crée une nouvelle révision à tester, sans changer l’accès actuel.</Typography>
        <Box><ActionButton type="submit" disabled={!approved || !validLabel(label)}>Enregistrer le brouillon</ActionButton></Box>
      </Stack>
    </Box>
  );
}

function testDescription(item: Pick<Detail, "state" | "revision" | "active_revision" | "test_status">) {
  if (item.state === "revoked") return "Test indisponible après révocation";
  if (item.revision === item.active_revision && item.test_status === "untested") {
    return "Révision en service. Nouveau test facultatif.";
  }
  if (item.state === "suspended" && item.test_status === "untested") {
    return "Nouveau test obligatoire avant de réactiver la connexion.";
  }
  return `Test : ${testNames[item.test_status]}`;
}

function History({ item, submit }: { item: Detail } & Submit) {
  const allowed = restorable(item);
  return (
    <Box component="details">
      <Typography component="summary" sx={{ cursor: "pointer", py: 1 }}>Historique des versions</Typography>
      <Typography variant="body2">Restaurer une révision déjà activée crée un brouillon à tester.</Typography>
      <Stack component="ol" spacing={2} sx={{ pl: 3 }}>
        {item.history.slice().reverse().map(entry => (
          <li key={entry.version}>
            <Typography>Version {entry.version} · {new Date(entry.at * 1000).toLocaleString("fr-FR")}</Typography>
            <Typography variant="body2">
              Révision {entry.revision} · configuration {entry.configuration_version} · {stateNames[entry.state]}
              {" · "}{testDescription(entry)}
            </Typography>
          </li>
        ))}
      </Stack>
      {item.state !== "revoked" && <Box sx={row}>{allowed.map(revision => (
        <ActionButton emphasis="secondary" key={revision} onClick={() => { submit({
          fact: "rolled_back", connection: item.connection_id, version: item.version, body: { revision },
        }); }}>Restaurer la révision {revision}</ActionButton>
      ))}</Box>}
    </Box>
  );
}

export function ConnectionPanel({ item, submit }: { item: Detail } & Submit) {
  const [confirm, setConfirm] = useState(false);
  const revoke = useRef<HTMLButtonElement>(null);
  const deployed = item.configuration_versions.includes(item.configuration_version);
  const active = item.revision === item.active_revision;
  const target = { connection: item.connection_id, version: item.version };
  return (
    <Paper component="section" variant="outlined" sx={{ p: { xs: 2, sm: 3 } }}>
      <Stack spacing={2}>
        <Box sx={row}>
          <Typography variant="h5" component="h2" tabIndex={-1} data-admin-focus>{item.label}</Typography>
          <Chip label={stateNames[item.state]} />
        </Box>
        <Typography variant="body2">{item.connection_id} · version {item.version} · génération {item.generation}</Typography>
        <Typography>{item.active_revision ? `Révision active : ${String(item.active_revision)}` : "Aucune révision active"}</Typography>
        <Divider />
        <Typography variant="h6" component="h3">Révision {item.revision} · configuration {item.configuration_version}</Typography>
        <Typography>{testDescription(item)}</Typography>
        {item.state !== "revoked" && <>
          {!deployed && <Alert severity="warning">Configuration indisponible. Choisissez une version approuvée.</Alert>}
          <Typography>Le test ouvre l’annuaire dans cet onglet. Il ne crée ni compte ni accès et n’active rien.</Typography>
          <Box sx={row}>
            <ActionButton emphasis={active || item.test_status === "verified" ? "secondary" : "primary"} disabled={!deployed}
              onClick={() => { submit({ ...target, fact: "test_started", body: { revision: item.revision } }); }}>
              {!active && item.test_status === "untested" ? "Tester la connexion" : "Relancer le test"}
            </ActionButton>
            {!active && <ActionButton disabled={!deployed || item.test_status !== "verified"}
              onClick={() => { submit({ ...target, fact: "enabled", body: { revision: item.revision } }); }}>
              Activer la révision {item.revision}
            </ActionButton>}
          </Box>
          <EditDraft item={item} submit={submit} />
        </>}
        <History item={item} submit={submit} />
        {item.state === "revoked" ? <Alert severity="info">Cette révocation est définitive.</Alert> : <>
          <Divider />
          <Box sx={row}>
            {item.state === "enabled" && <ActionButton emphasis="secondary"
              onClick={() => { submit({ ...target, fact: "suspended", body: {} }); }}>Suspendre la connexion</ActionButton>}
            <ActionButton ref={revoke} color="error" emphasis="quiet" aria-expanded={confirm}
              onClick={() => { setConfirm(!confirm); }}>Révoquer la connexion</ActionButton>
          </Box>
          {confirm && <Alert severity="warning">
            Révoquer « {item.label} » bloquera définitivement les nouvelles connexions par cet annuaire.
            <Box sx={{ ...row, mt: 1 }}>
              <ActionButton autoFocus emphasis="secondary" onClick={() => {
                setConfirm(false);
                revoke.current?.focus();
              }}>Annuler</ActionButton>
              <ActionButton color="error" onClick={() => { submit({ ...target, fact: "revoked", body: {} }); }}>
                Confirmer la révocation
              </ActionButton>
            </Box>
          </Alert>}
        </>}
      </Stack>
    </Paper>
  );
}
