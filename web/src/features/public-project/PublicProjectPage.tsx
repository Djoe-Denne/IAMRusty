import { Stack, Typography } from "@mui/material";
import { useEffect, type ReactNode } from "react";
import type { LoaderFunctionArgs } from "react-router";

const canonicalProjectId = /^[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}$/;

type PublicProject = {
  id: string;
  name: string;
  description: string | null;
  createdByLabel?: string | undefined;
};

function readPublicProject(data: unknown, id: string): PublicProject | null {
  if (typeof data !== "object" || data === null
    || !("id" in data) || data.id !== id
    || !("visibility" in data) || data.visibility !== "public"
    || !("status" in data) || data.status !== "active"
    || !("name" in data) || typeof data.name !== "string" || !data.name.trim()
    || !("description" in data) || (data.description !== null && typeof data.description !== "string")) {
    return null;
  }
  const createdByLabel = "created_by_label" in data && typeof data.created_by_label === "string" && data.created_by_label.trim()
    ? data.created_by_label
    : undefined;
  return createdByLabel
    ? { id, name: data.name, description: data.description, createdByLabel }
    : { id, name: data.name, description: data.description };
}

export async function publicProjectLoader({ request, params }: LoaderFunctionArgs): Promise<PublicProject | null> {
  const { projectId } = params;
  const { signal } = request;
  if (!projectId || !canonicalProjectId.test(projectId)
    || new URL(request.url).pathname !== `/projects/${projectId}`) {
    return null;
  }

  try {
    const response = await fetch(`/manifesto/api/projects/${projectId}`, {
      credentials: "omit",
      mode: "same-origin",
      cache: "no-store",
      redirect: "error",
      headers: { Accept: "application/json" },
      signal,
    });
    signal.throwIfAborted();
    if (!response.ok) return null;
    const data: unknown = await response.json();
    signal.throwIfAborted();
    return readPublicProject(data, projectId);
  } catch {
    signal.throwIfAborted();
    return null;
  }
}

export function PublicProjectPage({
  project,
  contributions,
}: Readonly<{ project: PublicProject | null; contributions?: ReactNode }>) {
  const heading = project?.name ?? "Project unavailable";
  useEffect(() => {
    const previousTitle = document.title;
    document.title = `${heading} | oodhive`;
    return () => { document.title = previousTitle; };
  }, [heading]);

  return (
    <Stack component="article" spacing={2} sx={{ overflowWrap: "anywhere" }}>
      <Typography variant="h4" component="h1">{heading}</Typography>
      {project?.createdByLabel && (
        <Typography variant="body2" color="text.secondary">
          Créé par : {project.createdByLabel}
        </Typography>
      )}
      {project?.description && (
        <Typography sx={{ whiteSpace: "pre-line" }}>{project.description}</Typography>
      )}
      {!project && <Typography>This project isn’t available to read.</Typography>}
      {project && contributions}
    </Stack>
  );
}
