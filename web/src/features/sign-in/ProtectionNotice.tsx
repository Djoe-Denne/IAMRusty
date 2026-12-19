import { Alert, AlertTitle, Button, Stack } from "@mui/material";
import { useEffect, useState } from "react";
import { Link } from "react-router";
import { consumeRecommendation, hasRecommendation } from "./browserClient";

export function ProtectionNotice({ bindingKeyId }: Readonly<{ bindingKeyId: string }>) {
  const [visible, setVisible] = useState(() => hasRecommendation(bindingKeyId));
  useEffect(() => { consumeRecommendation(bindingKeyId); }, [bindingKeyId]);
  if (!visible) return null;
  return <Alert severity="info" role="status" sx={{ textAlign: "left", maxWidth: 520 }}>
    <AlertTitle>Renforce la protection de ton compte</AlertTitle>
    Plusieurs tentatives de connexion ont échoué. La double authentification ajoute une vérification à chaque connexion.
    <Stack direction="row" useFlexGap sx={{ flexWrap: "wrap", gap: 1, mt: 1 }}>
      <Button component={Link} to="/account/settings#double-authentification" variant="contained"
        onClick={() => { setVisible(false); }}>Activer la double authentification</Button>
      <Button color="inherit" onClick={() => { setVisible(false); }}>Pas maintenant</Button>
    </Stack>
  </Alert>;
}
