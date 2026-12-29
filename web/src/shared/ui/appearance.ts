import { createTheme } from "@mui/material/styles";

type SemanticToken = { main: string; contrastText: string };

type AppearanceDefinition = {
  id: string;
  name: string;
  description: string;
  mode: "light" | "dark";
  background: string;
  surface: string;
  ink: string;
  muted: string;
  outline: string;
  accent: string;
  onAccent: string;
  error: string;
  warning: SemanticToken;
  info: SemanticToken;
  success: SemanticToken;
  focus: string;
  radius: number;
  controlRadius: string;
  displayFont: string;
  controlFont?: string;
};

const sans = '"Segoe UI", system-ui, sans-serif';
const mono = 'Consolas, "Courier New", monospace';

const otherAppearances: readonly AppearanceDefinition[] = [
  {
    id: "forge",
    name: "Forge ouverte",
    description: "Graphite, menthe et commandes carrées.",
    mode: "dark",
    background: "#101619", surface: "#222c31", ink: "#eff8f5", muted: "#b1c6c1",
    outline: "#708d87", accent: "#83ebc7", onAccent: "#091b15", focus: "#f2cd84",
    error: "#ff9792",
    warning: { main: "#f2cd84", contrastText: "#101619" },
    info: { main: "#83d4eb", contrastText: "#101619" },
    success: { main: "#83ebc7", contrastText: "#091b15" },
    radius: 0, controlRadius: "0", displayFont: mono, controlFont: mono,
  },
  {
    id: "agora",
    name: "Agora",
    description: "Lilas, prune et formes aux coins asymétriques.",
    mode: "light",
    background: "#f7effa", surface: "#fff9fc", ink: "#33233d", muted: "#644d6a",
    outline: "#855a7a", accent: "#8b2864", onAccent: "#fff9fc", focus: "#895010",
    error: "#982d53",
    warning: { main: "#895010", contrastText: "#fff9fc" },
    info: { main: "#5a3d7a", contrastText: "#fff9fc" },
    success: { main: "#245c3c", contrastText: "#fff9fc" },
    radius: 12, controlRadius: "14px 5px 14px 5px", displayFont: '"Trebuchet MS", "Segoe UI", sans-serif',
  },
];

function appearanceTheme(look: AppearanceDefinition) {
  const focusRing = { outline: `2px solid ${look.focus}`, outlineOffset: 3 };
  const controlFont = look.controlFont ?? sans;
  return createTheme({
    palette: {
      mode: look.mode,
      background: { default: look.background, paper: look.surface },
      text: { primary: look.ink, secondary: look.muted },
      primary: { main: look.accent, contrastText: look.onAccent },
      error: { main: look.error },
      warning: look.warning,
      info: look.info,
      success: look.success,
      divider: look.outline,
    },
    shape: { borderRadius: look.radius },
    typography: {
      fontFamily: sans,
      h2: { fontFamily: look.displayFont, fontWeight: 700 },
      button: { fontFamily: controlFont, textTransform: "none", fontWeight: 700 },
    },
    components: {
      MuiButton: {
        defaultProps: { disableElevation: true },
        styleOverrides: {
          root: {
            minHeight: 44,
            borderRadius: look.controlRadius,
            "&.Mui-focusVisible, &:focus-visible": focusRing,
          },
          outlined: { "&.MuiButton-outlinedPrimary": { borderColor: look.outline } },
        },
      },
      MuiChip: {
        styleOverrides: {
          root: {
            borderRadius: look.controlRadius,
            fontFamily: controlFont,
          },
        },
      },
      MuiLink: {
        styleOverrides: {
          root: { "&:focus-visible": focusRing },
        },
      },
      MuiOutlinedInput: {
        styleOverrides: {
          root: {
            minHeight: 44,
            borderRadius: look.controlRadius,
            fontFamily: controlFont,
            "&.MuiInputBase-multiline": { borderRadius: look.radius },
            "&.Mui-focused": focusRing,
          },
          notchedOutline: { borderColor: look.outline },
        },
      },
      MuiInputLabel: {
        styleOverrides: { root: { fontFamily: controlFont } },
      },
      MuiCheckbox: {
        styleOverrides: { root: { minWidth: 44, minHeight: 44, "&.Mui-focusVisible": focusRing } },
      },
      MuiFormControlLabel: {
        styleOverrides: { label: { fontFamily: controlFont } },
      },
    },
  });
}

function createAppearance(look: AppearanceDefinition) {
  return {
    id: look.id,
    name: look.name,
    description: look.description,
    theme: appearanceTheme(look),
  };
}

export type UiAppearance = ReturnType<typeof createAppearance>;

export const carnetCommunAppearance = createAppearance({
  id: "carnet",
  name: "Carnet commun",
  description: "Ivoire, encre verte et commandes arrondies.",
  mode: "light",
  background: "#f9f6ec", surface: "#fffdf6", ink: "#1a302c", muted: "#465c52",
  outline: "#647c72", accent: "#185841", onAccent: "#fffdf6", focus: "#775210",
  error: "#8b312d",
  warning: { main: "#8c4a00", contrastText: "#fffdf6" },
  info: { main: "#0e5a78", contrastText: "#fffdf6" },
  success: { main: "#185841", contrastText: "#fffdf6" },
  radius: 16, controlRadius: "999px", displayFont: 'Georgia, "Times New Roman", serif',
});

export const uiAppearances = [carnetCommunAppearance, ...otherAppearances.map(createAppearance)];
