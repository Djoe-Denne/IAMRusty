import { Alert, Stack, Typography } from "@mui/material";
import { useLoaderData, type LoaderFunctionArgs } from "react-router";
import { getJson } from "../../shared/api/getJson";

export async function backendStatusLoader({ request }: LoaderFunctionArgs): Promise<boolean> {
  try {
    const data = await getJson("/iam/.well-known/jwks.json", request.signal);
    return typeof data === "object" && data !== null && "keys" in data && Array.isArray(data.keys);
  } catch {
    return false;
  }
}

export function BackendStatusPage() {
  const available = useLoaderData<typeof backendStatusLoader>();
  return (
    <Stack spacing={2}>
      <Typography variant="h4" component="h1">Service status</Typography>
      <Alert severity={available ? "success" : "warning"} role="status">
        {available ? "IAM API reachable" : "IAM API unavailable"}
      </Alert>
    </Stack>
  );
}
