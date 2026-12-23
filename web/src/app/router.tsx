import { Button, Container, Stack, Typography } from "@mui/material";
import { useEffect, useRef, useState, type ReactNode } from "react";
import { createBrowserRouter, Link, Outlet, useLoaderData, useLocation, useNavigate } from "react-router";
import { AccountEntry } from "../features/sign-in/AccountEntry";
import { GithubLinkSettings } from "../features/sign-in/GithubLinkSettings";
import { WorkLinkSettings } from "../features/sign-in/WorkLinkSettings";
import { AccountSettingsView } from "../features/account-settings/AccountSettingsView";
import { ClientIntegrityBadge, detectClientAttestation } from "../features/account-settings/ClientIntegrityPanel";
import { PasswordChangeSettings } from "../features/account-settings/PasswordChangeSettings";
import { TotpSettings } from "../features/sign-in/TotpSettings";
import { AddressConfirmation, ProfileAddresses, useAddressLink } from "../features/sign-in/ProfileAddresses";
import { ProtectionNotice } from "../features/sign-in/ProtectionNotice";
import { browserChangePassword, passwordChangeError } from "../features/sign-in/browserClient";
import { useBrowserAccount } from "../features/sign-in/useBrowserAccount";
import { PublicProjectPage, publicProjectLoader } from "../features/public-project/PublicProjectPage";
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

function Layout({ signInPath = "/login?return_to=%2Fstatus", children }: Readonly<{
  signInPath?: string;
  children?: ReactNode;
}>) {
  return (
    <Container component="main" maxWidth="sm" sx={{ py: 4 }}>
      <Stack spacing={2}>
        <nav aria-label="Main navigation">
          <Button component={Link} to="/">oodhive</Button>
          <Button component={Link} to="/status">Service status</Button>
          <AccountEntry signInPath={signInPath} />
        </nav>
        {children ?? <Outlet />}
      </Stack>
    </Container>
  );
}

function PublicProjectRoute() {
  const project = useLoaderData<typeof publicProjectLoader>();
  let signInPath = "/login";
  if (project) {
    const projectPath = `/projects/${project.id}`;
    signInPath = `/login?return_to=${encodeURIComponent(projectPath)}`;
  }
  return (
    <Layout signInPath={signInPath}>
      <PublicProjectPage project={project} />
    </Layout>
  );
}

function PublicProjectRouteFallback() {
  return (
    <Layout signInPath="/login">
      <Typography role="status">Loading project…</Typography>
    </Layout>
  );
}

function AccountSettingsRoute() {
  const { appearance } = useUiAppearance();
  const navigate = useNavigate();
  const { link, dismiss } = useAddressLink();
  const [revision, setRevision] = useState(0);
  const { state, retry, saveState, saveProfile, resetSave, logoutState, signOut } = useBrowserAccount();

  async function endSession() {
    if (await signOut()) await navigate("/", { replace: true, state: "confirmed-settings-logout" });
  }
  return (
    <UiAppearanceSurface appearance={appearance}>
      <AccountSettingsView
        key={state.account ? `${state.account.id}:${state.account.bindingKeyId}` : state.kind}
        state={state}
        onRetry={retry}
        saving={saveState.kind === "pending"}
        saved={saveState.kind === "saved"}
        saveError={saveState.kind === "failed" ? saveState.error : undefined}
        onSave={saveProfile}
        onResetSave={resetSave}
        logoutState={logoutState}
        onSignOut={() => { void endSession(); }}
        notice={<>
          {state.account && <ProtectionNotice bindingKeyId={state.account.bindingKeyId} />}
          {(state.kind === "signed-out" || state.kind === "verified") && (
            <AddressConfirmation key={link.revision} token={link.token} account={state.account}
              onVerified={() => { setRevision(previous => previous + 1); }}
              onDismiss={dismiss} />
          )}
        </>}
        signInMethods={state.kind === "verified" ? <>
          <ProfileAddresses key={revision} bindingKeyId={state.account.bindingKeyId} />
          <GithubLinkSettings bindingKeyId={state.account.bindingKeyId} githubLinked={state.account.github_linked} />
          <WorkLinkSettings bindingKeyId={state.account.bindingKeyId}
            onLinked={() => { setRevision(previous => previous + 1); }} />
          <Button component={Link} to="/work-connections">Administrer les connexions professionnelles</Button>
          <Button component={Link} to="/organizations">Organisations et chiffrement</Button>
          <PasswordChangeSettings showError={passwordChangeError}
            onChangePassword={(current, next, signal) =>
              browserChangePassword(state.account.bindingKeyId, current, next, signal)}
          />
          <TotpSettings bindingKeyId={state.account.bindingKeyId} username={state.account.username} owner={state.account.id} />
          <ClientIntegrityBadge attestation={detectClientAttestation()} />
        </> : null}
      />
    </UiAppearanceSurface>
  );
}

function HomePage() {
  const focusHeading = useLocation().state === "confirmed-settings-logout";
  const heading = useRef<HTMLHeadingElement>(null);
  useEffect(() => {
    if (focusHeading) heading.current?.focus();
  }, [focusHeading]);

  return (
    <Container
      component="main"
      maxWidth="sm"
      sx={{ display: "grid", placeItems: "center", minHeight: "100svh", py: 4 }}
    >
      <Stack spacing={2} sx={{ textAlign: "center" }}>
        <Typography ref={heading} tabIndex={-1} variant="h3" component="h1">oodhive is coming</Typography>
        <Typography variant="body1" color="text.secondary">
          We’re building a place to discover and collaborate on projects.
        </Typography>
        <AccountEntry signInPath="/login" />
      </Stack>
    </Container>
  );
}

export const router = createBrowserRouter([
  {
    path: "/signup",
    lazy: async () => {
      const { SignUpPage } = await import("../features/sign-in/SignUpPage");
      return { Component: SignUpPage };
    },
    HydrateFallback: LoginRouteFallback,
  },
  {
    path: "/signup/complete",
    lazy: async () => {
      const { GithubSignupPage, githubSignupLoader } = await import("../features/sign-in/GithubSignupPage");
      return { Component: GithubSignupPage, loader: githubSignupLoader };
    },
    HydrateFallback: LoginRouteFallback,
  },
  {
    path: "/verify-email",
    lazy: async () => {
      const { EmailVerificationPage, emailVerificationLoader } = await import("../features/sign-in/EmailVerificationPage");
      return { Component: EmailVerificationPage, loader: emailVerificationLoader };
    },
    HydrateFallback: LoginRouteFallback,
  },
  {
    path: "/reset-password",
    lazy: async () => {
      const { PasswordRecoveryPage } = await import("../features/sign-in/PasswordRecoveryPage");
      return { Component: PasswordRecoveryPage };
    },
    HydrateFallback: LoginRouteFallback,
  },
  {
    path: "/organizations/:organizationId?",
    lazy: async () => {
      const { ProtectionRoute } = await import("./ProtectionRoute");
      return { Component: ProtectionRoute };
    },
    HydrateFallback: LoginRouteFallback,
  },
  {
    path: "/work-connections/test/complete",
    lazy: async () => {
      const { WorkAdminRoute, testReturnLoader } = await import("./WorkAdminRoute");
      return { loader: testReturnLoader, element: <WorkAdminRoute callback /> };
    },
    HydrateFallback: LoginRouteFallback,
  },
  {
    path: "/work-connections/:organizationId?",
    lazy: async () => {
      const { WorkAdminRoute } = await import("./WorkAdminRoute");
      return { Component: WorkAdminRoute };
    },
    HydrateFallback: LoginRouteFallback,
  },
  {
    path: "/account/settings",
    Component: AccountSettingsRoute,
  },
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
  ...(import.meta.env.DEV ? [
    {
      path: "/ui-reference",
      lazy: async () => {
        const { UiReferencePage } = await import("../features/ui-reference/UiReferencePage");
        return { Component: UiReferencePage };
      },
    },
    {
      path: "/ui-security",
      lazy: async () => {
        const { SecurityUiPreview } = await import("./SecurityUiPreview");
        return { Component: SecurityUiPreview };
      },
    },
  ] : []),
  {
    path: "/",
    Component: HomePage,
  },
  {
    path: "/projects/:projectId",
    loader: publicProjectLoader,
    Component: PublicProjectRoute,
    HydrateFallback: PublicProjectRouteFallback,
  },
  {
    Component: Layout,
    children: [
      { path: "status", loader: backendStatusLoader, Component: BackendStatusPage },
      { path: "*", element: <Typography variant="h4" component="h1">Page not found</Typography> },
    ],
  },
]);
