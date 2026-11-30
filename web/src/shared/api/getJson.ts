export async function getJson(path: string, signal: AbortSignal): Promise<unknown> {
  const response = await fetch(path, { headers: { Accept: "application/json" }, signal });
  if (!response.ok) {
    throw new Error(`The API returned HTTP ${String(response.status)}`);
  }
  return response.json();
}
