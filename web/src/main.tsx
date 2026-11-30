import { CssBaseline, ThemeProvider } from "@mui/material";
import { createRoot } from "react-dom/client";
import { RouterProvider } from "react-router/dom";
import { router } from "./app/router";
import { theme } from "./app/theme";

const root = document.getElementById("root");
if (!root) {
  throw new Error("Missing AIForAll mount point");
}

createRoot(root).render(
  <ThemeProvider theme={theme}>
    <CssBaseline />
    <RouterProvider router={router} />
  </ThemeProvider>,
);
