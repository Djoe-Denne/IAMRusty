import { Box, Container, Paper, Stack, Typography } from "@mui/material";
import { ThemeProvider } from "@mui/material/styles";
import { useState } from "react";
import { ActionButton } from "../../shared/ui/ActionButton";
import { uiAppearances } from "../../shared/ui/appearance";
import { ChoiceField, FilterChecklist } from "../../shared/ui/choices";

const views = [{ value: "3d", label: "Vue 3D" }, { value: "2d", label: "Vue 2D" }];
const topics = [{ value: "software", label: "Logiciels libres" }, { value: "culture", label: "Culture" }];

function AppearancePreview({ appearance }: Readonly<{ appearance: (typeof uiAppearances)[number] }>) {
  const [view, setView] = useState("3d");
  const [topicsSelected, setTopicsSelected] = useState<string[]>([]);
  const [message, setMessage] = useState("");

  function changeView(next: string) {
    setView(next);
    setMessage("");
  }

  function changeTopics(next: string[]) {
    setTopicsSelected(next);
    setMessage("");
  }

  function reset() {
    setView("3d");
    setTopicsSelected([]);
    setMessage("Filtres réinitialisés.");
  }

  const headingId = `appearance-${appearance.id}`;
  return (
    <ThemeProvider theme={appearance.theme}>
      <Paper
        component="section"
        aria-labelledby={headingId}
        variant="outlined"
        sx={{ bgcolor: "background.paper", color: "text.primary", colorScheme: appearance.theme.palette.mode, p: { xs: 2, sm: 3 } }}
      >
        <Stack spacing={2.5}>
          <Box>
            <Typography id={headingId} component="h2" variant="h2" sx={{ fontSize: { xs: "1.5rem", sm: "2rem" } }}>
              {appearance.name}
            </Typography>
            <Typography color="text.secondary">{appearance.description}</Typography>
          </Box>
          <ChoiceField label="Affichage" options={views} value={view} onChange={changeView} />
          <FilterChecklist label="Thèmes" options={topics} selected={topicsSelected} onChange={changeTopics} />
          <Stack direction="row" spacing={1} useFlexGap sx={{ flexWrap: "wrap" }}>
            <ActionButton onClick={() => { setMessage("Filtres appliqués."); }}>Appliquer</ActionButton>
            <ActionButton emphasis="secondary" onClick={reset}>Réinitialiser</ActionButton>
            <ActionButton emphasis="quiet" disabled>Indisponible</ActionButton>
          </Stack>
          <Typography role="status" variant="body2" color="text.secondary" sx={{ minHeight: "1.5em" }}>
            {message}
          </Typography>
        </Stack>
      </Paper>
    </ThemeProvider>
  );
}

export function UiReferencePage() {
  return (
    <Container lang="fr" component="main" maxWidth="lg" sx={{ py: { xs: 3, sm: 5 } }}>
      <Stack spacing={3}>
        <Box component="header">
          <Typography component="p" variant="overline" color="text.secondary">oodhive · Bibliothèque de composants</Typography>
          <Typography component="h1" variant="h3" gutterBottom>Référentiel UI</Typography>
          <Typography color="text.secondary">
            Les mêmes boutons, champs et listes dans les trois apparences. Chaque aperçu est interactif.
          </Typography>
        </Box>
        <Box sx={{ display: "grid", gap: 2, gridTemplateColumns: { xs: "minmax(0, 1fr)", lg: "repeat(3, minmax(0, 1fr))" } }}>
          {uiAppearances.map((appearance) => <AppearancePreview key={appearance.id} appearance={appearance} />)}
        </Box>
      </Stack>
    </Container>
  );
}
