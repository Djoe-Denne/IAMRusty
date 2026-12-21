import { Alert, Box, Button, FormControlLabel, Paper, Radio, RadioGroup, Stack, TextField, Typography } from "@mui/material";
import { useEffect, useRef, useState } from "react";
import { useNavigate } from "react-router";
import { ActionButton } from "../../../shared/ui/ActionButton";
import { uuid } from "../contract";
import {
  choices, createdOrganization, named, publicName, publicSlug, type Creation, type Mode, type RequestProtection,
} from "./contract";

function ExistingOrganization() {
  const [id, setId] = useState("");
  const navigate = useNavigate();
  return (
    <Box component="details" sx={{ borderTop: 1, borderColor: "divider", pt: 2 }}>
      <Typography component="summary" sx={{ color: "primary.main", cursor: "pointer", fontWeight: 700, py: 1.5 }}>
        Administrer une organisation existante
      </Typography>
      <Stack component="form" spacing={2} sx={{ mt: 2 }} onSubmit={event => {
        event.preventDefault();
        if (uuid(id)) void navigate(`/organizations/${id}`);
      }}>
        <TextField label="Identifiant de l’organisation" value={id} error={!!id && !uuid(id)}
          onChange={event => { setId(event.target.value.trim().toLowerCase()); }}
          helperText="Utilisez l’UUID du lien d’administration fourni par le propriétaire." />
        <Box><ActionButton type="submit" emphasis="secondary" disabled={!uuid(id)}>Consulter la protection</ActionButton></Box>
      </Stack>
    </Box>
  );
}

function Selection({ mode, select }: Readonly<{ mode: Mode | ""; select: (mode: Mode) => void }>) {
  return (
    <Box component="fieldset" sx={{ border: 0, m: 0, p: 0, minWidth: 0 }}>
      <Typography component="legend" sx={{ fontWeight: 700, fontSize: "1.25rem", p: 0 }}>
        Qui contrôle la clé de chiffrement ?
      </Typography>
      <Typography color="text.secondary" sx={{ mb: 2 }}>Ce choix sera définitif pour cette organisation.</Typography>
      <RadioGroup name="protection" value={mode} sx={{ gap: 1.5 }} onChange={(_, value) => {
        if (named(choices, value)) select(value);
      }}>
        {Object.entries(choices).map(([id, choice]) => (
          <FormControlLabel key={id} value={id} control={<Radio />} disableTypography
            sx={{
              m: 0, p: 1.5, gap: 0.5, border: 1, borderRadius: 1, alignItems: "flex-start",
              borderColor: mode === id ? "primary.main" : "divider", bgcolor: "background.paper",
              boxShadow: mode === id ? "inset 0 0 0 1px currentColor" : undefined,
              "&:focus-within": { outline: "3px solid", outlineColor: "primary.main", outlineOffset: 3 },
            }}
            label={<Box component="span" sx={{ display: "block", pt: 1 }}>
              <Typography component="span" sx={{ typography: "button", display: "block" }}>{choice.name}</Typography>
              <Typography component="span" color="text.secondary">{choice.detail}</Typography>
            </Box>} />
        ))}
      </RadioGroup>
    </Box>
  );
}

function Review({ creation }: Readonly<{ creation: Creation }>) {
  const choice = choices[creation.protection.mode];
  return (
    <Stack spacing={2}>
      <Typography variant="h2" component="h1" tabIndex={-1} autoFocus sx={{ fontSize: "clamp(2rem, 5vw, 3rem)" }}>
        Confirmer la création
      </Typography>
      <Paper variant="outlined" sx={{ p: 2.5 }}>
        <Typography color="text.secondary">Nom et identifiant publics</Typography>
        <Typography component="h2" variant="h5">{creation.name} · {creation.slug}</Typography>
        <Typography sx={{ mt: 2, fontWeight: 700 }}>{choice.name} · choix définitif</Typography>
        <Typography>{choice.detail}</Typography>
      </Paper>
      <Typography>La clé doit être vérifiée avant tout enregistrement privé. Elle protège les noms et descriptions
        des projets, leurs messages, pièces jointes et brouillons, ainsi que l’historique et les sauvegardes applicatives.</Typography>
      <Typography>À votre demande, les services autorisés peuvent lire en mémoire le texte d’un message pour y
        effectuer une recherche ou en produire un résumé local. Les index, les données de calcul, les demandes et les résumés dépendent aussi de la clé choisie.
        Ce choix n’autorise aucun partage externe.</Typography>
      <Typography>En cas de retrait, les nouveaux accès sont bloqués. Les informations publiques, la référence,
        les versions et le journal d’administration restent accessibles pour le rétablissement.
        Les comptes personnels et les autres organisations restent indépendants.</Typography>
      <Alert severity="warning">La perte définitive de la clé rend les contenus et sauvegardes qui en dépendent irrécupérables.
        Les données déjà communiquées ne peuvent pas être rappelées.</Alert>
    </Stack>
  );
}

type Props = { actor: { id: string; bindingKeyId: string }; request: RequestProtection };

export function CreateOrganization({ actor, request }: Readonly<Props>) {
  const navigate = useNavigate();
  const [name, setName] = useState("");
  const [slug, setSlug] = useState("");
  const [mode, setMode] = useState<Mode | "">("");
  const [creation, setCreation] = useState<Creation>();
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState("");
  const active = useRef<AbortController | null>(null);
  useEffect(() => () => { active.current?.abort(); }, []);
  const valid = publicName(name) && publicSlug(slug);

  async function submit(choice: Creation) {
    if (active.current) return;
    const operation = new AbortController();
    active.current = operation;
    setBusy(true);
    setError("");
    try {
      const { status, value } = await request(actor.bindingKeyId, null, operation.signal, choice);
      if (operation.signal.aborted) return;
      if (status === 409) setError("Création en conflit. Vérifiez l’identifiant public ou ouvrez l’organisation existante.");
      else if (status === 401 || status === 403) setError("Création refusée. Vérifiez votre compte.");
      else if (status === 400 || status === 422) setError("Vérifiez le nom et l’identifiant publics.");
      else if (status === 200) {
        const id = createdOrganization(value, actor.id, choice);
        await navigate(`/organizations/${id}`, { replace: true });
      } else throw new Error("Unconfirmed creation");
    } catch {
      if (!operation.signal.aborted) setError("Création non confirmée. Réessayez sans modifier vos choix pour retrouver la même organisation.");
    } finally {
      if (!operation.signal.aborted) {
        active.current = null;
        setBusy(false);
      }
    }
  }

  if (creation) return (
    <Stack spacing={3} aria-busy={busy}>
      <Review creation={creation} />
      {error && <Alert severity="error">{error}</Alert>}
      <Stack direction={{ xs: "column", sm: "row" }} spacing={2}>
        <ActionButton disabled={busy} onClick={() => { void submit(creation); }}>
          {busy ? "Création en cours…" : "Créer l’organisation"}
        </ActionButton>
        <Button disabled={busy} onClick={() => { setCreation(undefined); setError(""); }}>Modifier mes choix</Button>
      </Stack>
    </Stack>
  );
  return (
    <Stack spacing={3}>
      <Typography variant="h2" component="h1" sx={{ fontSize: "clamp(2rem, 5vw, 3rem)" }}>Créer une organisation</Typography>
      <ExistingOrganization />
      <Stack component="form" spacing={3} onSubmit={event => {
        event.preventDefault();
        if (valid && mode) setCreation({ name, slug, protection: { mode, intent: crypto.randomUUID() } });
      }}>
        <Stack direction={{ xs: "column", sm: "row" }} spacing={2}>
          <TextField fullWidth label="Nom public" value={name} onChange={event => { setName(event.target.value); }}
            error={!!name && !publicName(name)} helperText={name && !publicName(name)
              ? "255 octets maximum, sans espaces aux extrémités ni caractères de contrôle." : "Visible même si la clé est indisponible."} />
          <TextField fullWidth label="Identifiant public" value={slug} onChange={event => { setSlug(event.target.value); }}
            error={!!slug && !publicSlug(slug)} helperText="Minuscules, chiffres et tirets entre les mots. 100 caractères maximum." />
        </Stack>
        <Selection mode={mode} select={setMode} />
        <Box><ActionButton type="submit" disabled={!valid || !mode}>Vérifier mes choix</ActionButton></Box>
      </Stack>
    </Stack>
  );
}
