import { Button, Container, Stack, Typography } from "@mui/material";
import { createBrowserRouter, Link, Outlet } from "react-router";
import { AccountEntry } from "../features/sign-in/AccountEntry";
import { BackendStatusPage, backendStatusLoader } from "../features/status/BackendStatusPage";
import { UiAppearanceSurface, useUiAppearance } from "../shared/ui/UiAppearanceProvider";

async function signInRoute(key: string) {
  const { SignInPage, signInLoader } = await import("../features/sign-in/SignInPage");
  return { loader: signInLoader, element: <SignInPage key={key} /> };
}

function LoginRouteFallback() {
  const { appearance } = useUiAppearance();
  return (
    <UiAppearanceSurface appearance={appearance}>
      <Container maxWidth="sm" sx={{ py: 4 }}>
        <Typography role="status">Chargement de la connexion…</Typography>
      </Container>
    </UiAppearanceSurface>
  );
}

function Layout() {
  return (
    <Container component="main" maxWidth="sm" sx={{ py: 4 }}>
      <Stack spacing={2}>
        <nav aria-label="Main navigation">
          <Button component={Link} to="/">AIForAll</Button>
          <Button component={Link} to="/status">Service status</Button>
          <AccountEntry signInPath="/login?return_to=%2Fstatus" />
        </nav>
        <Outlet />
      </Stack>
    </Container>
  );
}

export const router = createBrowserRouter([
  {
    path: "/login",
    lazy: () => signInRoute("credentials"),
    HydrateFallback: LoginRouteFallback,
  },
  {
    path: "/login/complete",
    lazy: () => signInRoute("complete"),
    HydrateFallback: LoginRouteFallback,
  },
  ...(import.meta.env.DEV ? [{
    path: "/ui-reference",
    lazy: async () => {
      const { UiReferencePage } = await import("../features/ui-reference/UiReferencePage");
      return { Component: UiReferencePage };
    },
  }] : []),
  {
    path: "/",
    element: (
      <Container
        component="main"
        maxWidth="sm"
        sx={{ display: "grid", placeItems: "center", minHeight: "100svh", py: 4 }}
      >
        <Stack spacing={2} sx={{ textAlign: "center" }}>
          <Typography variant="h3" component="h1">AIForAll is coming</Typography>
          <Typography variant="body1" color="text.secondary">
            We’re building a place to discover and collaborate on projects.
          </Typography>
          <AccountEntry signInPath="/login" />
        </Stack>
      </Container>
    ),
  },
  {
    Component: Layout,
    children: [
      { path: "status", loader: backendStatusLoader, Component: BackendStatusPage },
      { path: "*", element: <Typography variant="h4" component="h1">Page not found</Typography> },
    ],
  },
]);
