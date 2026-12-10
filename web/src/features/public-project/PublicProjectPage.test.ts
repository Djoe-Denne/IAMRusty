import { RouterContextProvider, type LoaderFunctionArgs } from "react-router";
import { afterEach, expect, it, vi } from "vitest";
import { publicProjectLoader } from "./PublicProjectPage";

const projectId = "00fbda13-b49e-40f5-9447-db2fdff6517f";
const project = { id: projectId, name: "Community Garden", description: null, visibility: "public", status: "active" };

function loaderArgs(signal?: AbortSignal): LoaderFunctionArgs {
  const url = new URL(`/projects/${projectId}`, "https://aiforall.example");
  return {
    request: new Request(url, { signal: signal ?? null }),
    params: { projectId },
    context: new RouterContextProvider(),
    url,
    pattern: "/projects/:projectId",
  };
}

afterEach(() => {
  vi.unstubAllGlobals();
});

it("keeps only the public fields and requests them with the router's signal and no credentials", async () => {
  const args = loaderArgs();
  const fetch = vi.fn().mockResolvedValue(Response.json({ ...project, owner_id: "ignored" }));
  vi.stubGlobal("fetch", fetch);

  await expect(publicProjectLoader(args)).resolves.toEqual({
    id: projectId,
    name: project.name,
    description: null,
  });
  expect(fetch).toHaveBeenCalledExactlyOnceWith(`/manifesto/api/projects/${projectId}`, {
    credentials: "omit",
    mode: "same-origin",
    cache: "no-store",
    redirect: "error",
    headers: { Accept: "application/json" },
    signal: args.request.signal,
  });
});

it("propagates cancellation when a valid body arrives after the router aborts", async () => {
  const controller = new AbortController();
  vi.stubGlobal("fetch", vi.fn().mockResolvedValue({
    ok: true,
    json: () => {
      controller.abort();
      return Promise.resolve(project);
    },
  }));
  await expect(publicProjectLoader(loaderArgs(controller.signal))).rejects.toMatchObject({ name: "AbortError" });
});
