import { Button, Container, Stack } from "@mui/material";
import { useCallback, useState } from "react";
import { Link, useLoaderData } from "react-router";
import { ProjectContributionsPanel } from "../features/account-lifecycle/ProjectContributionsPanel";
import { PublicProjectPage, publicProjectLoader } from "../features/public-project/PublicProjectPage";
import { AccountEntry } from "../features/sign-in/AccountEntry";
import { browserLifecycleRequest, type VerifiedBrowserAccount } from "../features/sign-in/browserClient";

export { publicProjectLoader };

export function PublicProjectRoute() {
  const project = useLoaderData<typeof publicProjectLoader>();
  const [verifiedAccount, setVerifiedAccount] = useState<VerifiedBrowserAccount | null>(null);
  const bindingKeyId = verifiedAccount?.bindingKeyId ?? null;
  const transport = useCallback(
    (path: string, method: "GET" | "POST", signal: AbortSignal, body?: unknown) =>
      bindingKeyId
        ? browserLifecycleRequest(bindingKeyId, path, method, signal, body)
        : Promise.resolve({ status: 0, value: undefined }),
    [bindingKeyId],
  );
  let signInPath = "/login";
  if (project) {
    const projectPath = `/projects/${project.id}`;
    signInPath = `/login?return_to=${encodeURIComponent(projectPath)}`;
  }
  return (
    <Container component="main" maxWidth="sm" sx={{ py: 4 }}>
      <Stack spacing={2}>
        <nav aria-label="Main navigation">
          <Button component={Link} to="/">oodhive</Button>
          <Button component={Link} to="/status">Service status</Button>
          <AccountEntry signInPath={signInPath} onAccountChange={setVerifiedAccount} />
        </nav>
        <PublicProjectPage
          project={project}
          contributions={project && verifiedAccount ? (
            <ProjectContributionsPanel
              key={`${project.id}:${verifiedAccount.bindingKeyId}`}
              projectId={project.id}
              transport={transport}
            />
          ) : undefined}
        />
      </Stack>
    </Container>
  );
}
