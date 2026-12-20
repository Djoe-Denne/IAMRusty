import { Alert, Box, Divider, Paper, Stack, Typography } from "@mui/material";
import { ActionButton } from "../../../shared/ui/ActionButton";
import { operations, outcomes, type Change, type Report } from "./contract";

const dates = new Intl.DateTimeFormat("fr-FR", { dateStyle: "medium", timeStyle: "long" });

export function timestamp(value: string) {
  return <time dateTime={value}>{dates.format(new Date(value))}</time>;
}

type Props = { report: Report; send: (change: Change) => void };

function remaining(report: Report) {
  const earlier = report.dependencies.filter(row => row.version !== report.version && !row.destroyed);
  return {
    records: earlier.some(row => row.live + row.historical > 0),
    backups: earlier.some(row => row.backups > 0),
  };
}

export function Dependencies({ report, send }: Readonly<Props>) {
  const pending = remaining(report);
  return (
    <Stack spacing={2}>
      <Typography variant="h5" component="h2">Versions encore nécessaires</Typography>
      {report.dependencies.length === 0 && <Typography>Aucun contenu enregistré.</Typography>}
      {report.dependencies.map(row => (
        <Paper variant="outlined" key={row.version} sx={{ p: 2 }}>
          <Typography component="h3" sx={{ fontWeight: 700 }}>
            Version {row.version}{row.version === report.version && report.phase === "ready" && " · nouvelles écritures"}
          </Typography>
          <Typography>Contenus actuels : {row.live} · Historique : {row.historical} · Copies et manifestes : {row.backups}</Typography>
          {row.destroyed && <Typography color="error">Version détruite. Ces données sont irrécupérables.</Typography>}
        </Paper>
      ))}
      {(pending.records || pending.backups) && <Alert severity="warning">
        Conservez les anciennes versions. {pending.records && "La rotation des contenus reste incomplète. "}
        {pending.backups && "Des sauvegardes dépendent encore de ces versions."}
      </Alert>}
      {pending.records && report.phase === "ready" && (
        <Box><ActionButton onClick={() => { send({ action: "advance" }); }}>Poursuivre la rotation</ActionButton></Box>
      )}
      <Typography color="text.secondary">Chaque étape traite jusqu’à quatre enregistrements.
        Vérifiez également les sauvegardes d’infrastructure avant tout retrait de version.</Typography>
    </Stack>
  );
}

export function Backups({ report, send }: Readonly<Props>) {
  const ready = report.phase === "ready";
  const lostContent = report.dependencies.some(row => row.destroyed && row.live + row.historical > 0);
  const records = report.dependencies.reduce((sum, item) => sum + item.live + item.historical, 0);
  return (
    <Stack spacing={2}>
      <Divider />
      <Typography variant="h5" component="h2">Sauvegardes applicatives</Typography>
      <Typography>Le test de restauration vérifie les contenus en mémoire isolée sans remplacer les données courantes.
        Un test passé ne garantit pas la disponibilité actuelle des clés.</Typography>
      {ready && <Box>
        <ActionButton emphasis="secondary" disabled={lostContent || !records || records > 64 || report.snapshots.length >= 32}
          onClick={() => { send({ action: "backup", snapshot: crypto.randomUUID() }); }}>Créer une sauvegarde</ActionButton>
        {lostContent && <Typography color="error">Une clé détruite empêche de sauvegarder tous les contenus.</Typography>}
        <Typography color="text.secondary" sx={{ mt: 1 }}>De 1 à 64 enregistrements. Sauvegardes : {report.snapshots.length} sur 32.</Typography>
      </Box>}
      {report.snapshots.map(snapshot => (
        <Paper variant="outlined" key={snapshot.id} sx={{ p: 2 }}>
          <Stack spacing={1}>
            <Typography component="h3" sx={{ fontWeight: 700 }}>{timestamp(snapshot.created_at)} · Enregistrements : {snapshot.records}</Typography>
            <Typography color="text.secondary">{snapshot.id}</Typography>
            {snapshot.lost > 0
              ? <Typography color="error">Restauration complète impossible. Copies ou manifestes perdus : {snapshot.lost}.</Typography>
              : <Typography>{snapshot.verified_at ? <>Restauration vérifiée le {timestamp(snapshot.verified_at)}</> : "Restauration à vérifier"}</Typography>}
            {snapshot.remaining > 0 && <Typography>Copies ou manifestes à protéger avec la nouvelle clé : {snapshot.remaining}.</Typography>}
            {ready && <Stack direction={{ xs: "column", sm: "row" }} spacing={1}>
              {snapshot.lost === 0 && <ActionButton emphasis="secondary" onClick={() => { send({ action: "check_backup", snapshot: snapshot.id }); }}>
                Vérifier la restauration
              </ActionButton>}
              {snapshot.remaining > 0 && <ActionButton emphasis="quiet"
                onClick={() => { send({ action: "rewrap_backup", snapshot: snapshot.id }); }}>
                Poursuivre la rotation de cette sauvegarde
              </ActionButton>}
            </Stack>}
          </Stack>
        </Paper>
      ))}
    </Stack>
  );
}

export function History({ report }: Readonly<{ report: Report }>) {
  return (
    <Box>
      <Typography variant="h5" component="h2">Activité récente</Typography>
      <Stack component="ol" divider={<Divider component="li" aria-hidden />} spacing={1.5} sx={{ pl: 0, listStyle: "none" }}>
        {report.history.map((item, index) => (
          <Box component="li" key={report.generation - index}>
            <Stack direction={{ xs: "column", sm: "row" }} sx={{ justifyContent: "space-between" }}>
              <Typography sx={{ fontWeight: 700 }}>{operations[item.operation]}</Typography>
              <Typography color="text.secondary">{timestamp(item.at)}</Typography>
            </Stack>
            <Typography>{outcomes[item.outcome]}</Typography>
            {item.reference && <Typography variant="body2" color="text.secondary">
              Version {item.version} · {item.reference}
            </Typography>}
          </Box>
        ))}
      </Stack>
    </Box>
  );
}
