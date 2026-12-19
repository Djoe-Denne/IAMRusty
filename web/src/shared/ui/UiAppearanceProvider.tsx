import { Box, CssBaseline } from "@mui/material";
import { ThemeProvider } from "@mui/material/styles";
import { createContext, useContext, useState, type ReactNode } from "react";
import { carnetCommunAppearance, uiAppearances, type UiAppearance } from "./appearance";

const preferenceKey = "oodhive.appearance";

type UiAppearancePreference = {
  appearance: UiAppearance;
  selectAppearance: (id: string) => void;
};

const UiAppearanceContext = createContext<UiAppearancePreference | null>(null);

function readAppearance() {
  try {
    const storedId = window.localStorage.getItem(preferenceKey);
    return uiAppearances.find(({ id }) => id === storedId) ?? carnetCommunAppearance;
  } catch {
    return carnetCommunAppearance;
  }
}

export function UiAppearanceProvider({ children }: { children: ReactNode }) {
  const [appearance, setAppearance] = useState(readAppearance);

  function selectAppearance(id: string) {
    const selection = uiAppearances.find((candidate) => candidate.id === id);
    if (!selection) return;
    setAppearance(selection);
    try {
      window.localStorage.setItem(preferenceKey, selection.id);
    } catch {
      // The visible selection still works when storage is disabled.
    }
  }

  return (
    <UiAppearanceContext.Provider value={{ appearance, selectAppearance }}>
      <ThemeProvider theme={appearance.theme}>
        <CssBaseline enableColorScheme />
        {children}
      </ThemeProvider>
    </UiAppearanceContext.Provider>
  );
}

export function useUiAppearance() {
  const preference = useContext(UiAppearanceContext);
  if (!preference) throw new Error("Missing UI appearance provider");
  return preference;
}

export function UiAppearanceSurface({ appearance, children }: { appearance: UiAppearance; children: ReactNode }) {
  return (
    <ThemeProvider theme={appearance.theme}>
      <Box
        component="main"
        lang="fr"
        data-appearance={appearance.id}
        sx={{
          minHeight: "100svh",
          bgcolor: "background.default",
          color: "text.primary",
          colorScheme: appearance.theme.palette.mode,
          typography: "body1",
        }}
      >
        {children}
      </Box>
    </ThemeProvider>
  );
}
