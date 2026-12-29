import {
  Alert,
  Box,
  Chip,
  Dialog,
  DialogActions,
  DialogContent,
  DialogTitle,
  Paper,
  Stack,
  Typography,
} from "@mui/material";
import { useCallback, useEffect, useId, useRef, useState } from "react";
import { ActionButton } from "../../shared/ui/ActionButton";
import {
  parseArchivedOrgProjects,
  parseBulkUnarchiveOutcome,
  parseHiveResponsibilities,
  type ArchivedOrgProjectItem,
  type LifecycleTransport,
} from "./contract";

export interface OrganizationLifecyclePanelProps {
  readonly organizationId: string;
  readonly transport: LifecycleTransport;
}

const VISIBILITY_LABELS: Record<ArchivedOrgProjectItem["visibility"], string> = {
  public: "Public",
  internal: "Interne",
  private: "Privé",
};

function formatBulkReopenSummary(reopened: number, skipped: number): string {
  const reopenedText = reopened === 1
    ? "1 projet éligible rouvert."
    : `${String(reopened)} projets éligibles rouverts.`;
  if (skipped === 0) return reopenedText;
  const skippedText = skipped === 1
    ? " 1 projet archivé indépendamment est resté archivé."
    : ` ${String(skipped)} projets archivés indépendamment sont restés archivés.`;
  return reopenedText + skippedText;
}

function isAborted(signal: AbortSignal): boolean {
  return signal.aborted;
}

export function OrganizationLifecyclePanel({
  organizationId,
  transport,
}: Readonly<OrganizationLifecyclePanelProps>) {
  const dialogTitleId = useId();
  const [archived, setArchived] = useState<boolean | null>(null);
  const [orgName, setOrgName] = useState<string>("Organisation");
  const [loadFailed, setLoadFailed] = useState(false);
  const [confirmArchive, setConfirmArchive] = useState(false);
  const [dialogOpen, setDialogOpen] = useState(false);
  const [archivedProjects, setArchivedProjects] = useState<readonly ArchivedOrgProjectItem[]>([]);
  const [busy, setBusy] = useState(false);
  const [notice, setNotice] = useState<string | null>(null);
  const [error, setError] = useState<string | null>(null);
  const [dialogNotice, setDialogNotice] = useState<string | null>(null);
  const [dialogError, setDialogError] = useState<string | null>(null);
  const abortRef = useRef<AbortController | null>(null);
  const actionAbortRef = useRef<AbortController | null>(null);
  const busyRef = useRef(false);

  const loadOrganizationState = useCallback(() => {
    abortRef.current?.abort();
    const controller = new AbortController();
    abortRef.current = controller;
    void transport("/hive/api/me/responsibilities", "GET", controller.signal)
      .then((res) => {
        if (controller.signal.aborted) return;
        if (res.status >= 500) {
          setLoadFailed(true);
          return;
        }
        setLoadFailed(false);
        if (res.status !== 200) return;
        const parsed = parseHiveResponsibilities(res.value);
        const match = parsed?.organizations.find((o) => o.organization_id === organizationId);
        if (match) {
          setArchived(match.archived);
          setOrgName(match.organization_name);
        }
      })
      .catch(() => {
        if (!controller.signal.aborted) setLoadFailed(true);
      });
  }, [organizationId, transport]);

  useEffect(() => {
    loadOrganizationState();
    return () => {
      abortRef.current?.abort();
      actionAbortRef.current?.abort();
    };
  }, [loadOrganizationState]);

  const loadArchivedProjects = useCallback(async (signal: AbortSignal): Promise<boolean> => {
    const res = await transport(
      `/manifesto/api/organizations/${organizationId}/archived-projects`,
      "GET",
      signal,
    );
    if (signal.aborted) return false;
    if (res.status === 200) {
      const parsed = parseArchivedOrgProjects(res.value, organizationId);
      if (parsed) {
        setArchivedProjects(parsed);
        return true;
      }
    }
    return false;
  }, [organizationId, transport]);

  async function runLocked(task: (signal: AbortSignal) => Promise<void>) {
    if (busyRef.current) return;
    busyRef.current = true;
    setBusy(true);
    actionAbortRef.current?.abort();
    const controller = new AbortController();
    actionAbortRef.current = controller;
    try {
      await task(controller.signal);
    } finally {
      if (actionAbortRef.current === controller) actionAbortRef.current = null;
      busyRef.current = false;
      if (!controller.signal.aborted) setBusy(false);
    }
  }

  function handleArchive() {
    setError(null);
    setNotice(null);
    void runLocked(async (signal) => {
      try {
        const res = await transport(`/hive/api/organizations/${organizationId}/archive`, "POST", signal, {});
        if (signal.aborted) return;
        if (res.status === 200) {
          setArchived(true);
          setConfirmArchive(false);
          setNotice("Organisation archivée. Ses projets actifs ont été archivés avec elle et leurs relais en attente effacés.");
        } else if (res.status === 503) {
          setError("Archivage refusé : le service de projets est indisponible.");
        } else {
          setError("Impossible d’archiver cette organisation.");
        }
      } catch {
        if (!signal.aborted) setError("Impossible de confirmer l’archivage de l’organisation.");
      }
    });
  }

  function handleUnarchive() {
    setError(null);
    setNotice(null);
    setDialogError(null);
    setDialogNotice(null);
    void runLocked(async (signal) => {
      try {
        const res = await transport(`/hive/api/organizations/${organizationId}/unarchive`, "POST", signal, {});
        if (signal.aborted) return;
        if (res.status === 200) {
          setArchived(false);
          const summary = "Organisation désarchivée. Aucun projet n’a été rouvert automatiquement.";
          setNotice(summary);
          setDialogNotice(summary);
          const loaded = await loadArchivedProjects(signal);
          if (isAborted(signal)) return;
          if (!loaded) {
            setDialogError("Impossible de charger la liste des projets archivés. Réessayez.");
          }
          setDialogOpen(true);
        } else {
          setError("Impossible de désarchiver cette organisation.");
        }
      } catch {
        if (!signal.aborted) setError("Impossible de confirmer le désarchivage de l’organisation.");
      }
    });
  }

  function handleOpenReopenDialog() {
    setError(null);
    setDialogError(null);
    setDialogNotice(null);
    void runLocked(async (signal) => {
      try {
        const loaded = await loadArchivedProjects(signal);
        if (signal.aborted) return;
        if (loaded) {
          setDialogOpen(true);
        } else {
          setError("Impossible de charger les projets archivés de cette organisation.");
        }
      } catch {
        if (!signal.aborted) setError("Impossible de charger les projets archivés.");
      }
    });
  }

  function handleRetryDialogLoad() {
    setDialogError(null);
    void runLocked(async (signal) => {
      try {
        const loaded = await loadArchivedProjects(signal);
        if (signal.aborted) return;
        if (!loaded) {
          setDialogError("Impossible de charger les projets archivés. Réessayez.");
        }
      } catch {
        if (!signal.aborted) setDialogError("Impossible de charger les projets archivés.");
      }
    });
  }

  function handleReopenOne(project: ArchivedOrgProjectItem) {
    setDialogError(null);
    setDialogNotice(null);
    void runLocked(async (signal) => {
      try {
        const res = await transport(`/manifesto/api/projects/${project.project_id}/unarchive`, "POST", signal, {});
        if (signal.aborted) return;
        if (res.status === 200) {
          const msg = `Projet ${project.project_name} rouvert.`;
          setNotice(msg);
          setDialogNotice(msg);
          const loaded = await loadArchivedProjects(signal);
          if (!isAborted(signal) && !loaded) {
            setDialogError("Le projet est rouvert, mais la liste n’a pas pu être actualisée.");
          }
        } else if (res.status === 409) {
          setDialogError("Désarchivez d’abord l’organisation avant de rouvrir un projet.");
        } else {
          setDialogError(`Impossible de rouvrir le projet ${project.project_name}.`);
        }
      } catch {
        if (!signal.aborted) setDialogError("Impossible de confirmer la réouverture du projet.");
      }
    });
  }

  function handleReopenAllEligible() {
    setDialogError(null);
    setDialogNotice(null);
    void runLocked(async (signal) => {
      try {
        const res = await transport(
          `/manifesto/api/organizations/${organizationId}/projects/unarchive`,
          "POST",
          signal,
          { mode: "all_eligible" },
        );
        if (signal.aborted) return;
        const outcome = res.status === 200 ? parseBulkUnarchiveOutcome(res.value, organizationId) : null;
        if (outcome) {
          const summary = formatBulkReopenSummary(
            outcome.unarchived_project_ids.length,
            outcome.skipped_independent_project_ids.length,
          );
          setNotice(summary);
          setDialogNotice(summary);
          const loaded = await loadArchivedProjects(signal);
          if (!isAborted(signal) && !loaded) {
            setDialogError("La réouverture a réussi, mais la liste n’a pas pu être actualisée.");
          }
        } else {
          setDialogError("Impossible de rouvrir les projets éligibles.");
        }
      } catch {
        if (!signal.aborted) setDialogError("Impossible de confirmer la réouverture groupée.");
      }
    });
  }

  if (archived === null) {
    if (!loadFailed) return null;
    return (
      <Paper variant="outlined" sx={{ p: { xs: 2, sm: 3 } }} data-testid="organization-lifecycle-panel">
        <Stack spacing={1.5}>
          <Alert severity="warning" role="alert">
            Impossible de charger l’état d’archivage de l’organisation.
          </Alert>
          <Box>
            <ActionButton emphasis="secondary" size="small" onClick={loadOrganizationState}>
              Réessayer
            </ActionButton>
          </Box>
        </Stack>
      </Paper>
    );
  }

  const eligibleCount = archivedProjects.filter((p) => p.eligible_for_bulk_reopen).length;

  return (
    <Paper variant="outlined" sx={{ p: { xs: 2, sm: 3 } }} data-testid="organization-lifecycle-panel">
      <Stack spacing={2} sx={{ overflowWrap: "anywhere" }}>
        <Stack direction={{ xs: "column", sm: "row" }} spacing={1} sx={{ justifyContent: "space-between", alignItems: { sm: "center" } }}>
          <Box>
            <Typography variant="h5" component="h2">Archivage de l’organisation</Typography>
            <Typography variant="body2" color="text.secondary">{orgName}</Typography>
          </Box>
          <Chip
            size="small"
            label={archived ? "Organisation archivée" : "Organisation active"}
            color={archived ? "warning" : "success"}
            variant="outlined"
          />
        </Stack>

        {notice && <Alert severity="success" role="status">{notice}</Alert>}
        {error && <Alert severity="error" role="alert">{error}</Alert>}

        {archived ? (
          <Stack spacing={1.5}>
            <Typography variant="body2" color="text.secondary">
              Désarchiver l’organisation ne rouvre jamais automatiquement ses projets : vous choisirez ensuite individuellement ou en lot les projets éligibles à rouvrir.
            </Typography>
            <Box>
              <ActionButton disabled={busy} onClick={handleUnarchive}>
                Désarchiver l’organisation
              </ActionButton>
            </Box>
          </Stack>
        ) : (
          <Stack spacing={1.5}>
            <Stack direction={{ xs: "column", sm: "row" }} spacing={1.5}>
              {!confirmArchive && (
                <ActionButton
                  emphasis="secondary"
                  color="error"
                  disabled={busy}
                  onClick={() => { setConfirmArchive(true); }}
                >
                  Archiver l’organisation
                </ActionButton>
              )}
              <ActionButton
                emphasis="secondary"
                disabled={busy}
                onClick={handleOpenReopenDialog}
              >
                Gérer les projets archivés
              </ActionButton>
            </Stack>

            {confirmArchive && (
              <Alert severity="warning">
                <Stack spacing={1.5}>
                  <Typography variant="body2">
                    Archiver l’organisation désactivera ses projets actifs (motif : archivage d’organisation) et effacera leurs choix de relais en attente. Les projets déjà archivés indépendamment conservent leur motif indépendant.
                  </Typography>
                  <Stack direction={{ xs: "column", sm: "row" }} spacing={1}>
                    <ActionButton color="error" disabled={busy} onClick={handleArchive}>
                      Confirmer l’archivage
                    </ActionButton>
                    <ActionButton emphasis="quiet" disabled={busy} onClick={() => { setConfirmArchive(false); }}>
                      Annuler
                    </ActionButton>
                  </Stack>
                </Stack>
              </Alert>
            )}
          </Stack>
        )}
      </Stack>

      <Dialog
        open={dialogOpen}
        onClose={busy ? undefined : () => { setDialogOpen(false); }}
        aria-labelledby={dialogTitleId}
        fullWidth
        maxWidth="sm"
        slotProps={{
          paper: {
            variant: "outlined",
            sx: { bgcolor: "background.paper", backgroundImage: "none", color: "text.primary" },
          },
        }}
      >
        <DialogTitle id={dialogTitleId} data-testid="reopen-projects-dialog">
          Choisir les projets à rouvrir
        </DialogTitle>
        <DialogContent>
          <Stack spacing={2} sx={{ pt: 0.5, overflowWrap: "anywhere" }}>
            {dialogNotice && <Alert severity="success" role="status">{dialogNotice}</Alert>}
            {dialogError && (
              <Alert
                severity="error"
                role="alert"
                action={(
                  <ActionButton emphasis="quiet" size="small" disabled={busy} onClick={handleRetryDialogLoad}>
                    Réessayer
                  </ActionButton>
                )}
              >
                {dialogError}
              </Alert>
            )}
            <Typography variant="body2" color="text.secondary">
              L’action « Rouvrir les projets éligibles » ne rouvre que les projets archivés avec l’organisation. Les projets archivés indépendamment restent archivés sauf action individuelle explicite.
            </Typography>
            {archivedProjects.length === 0 && !dialogError ? (
              <Typography variant="body2" color="text.secondary">
                Aucun projet archivé dans cette organisation.
              </Typography>
            ) : (
              archivedProjects.map((project) => (
                <Paper key={project.project_id} variant="outlined" sx={{ p: 2, bgcolor: "background.default" }}>
                  <Stack spacing={1}>
                    <Stack direction={{ xs: "column", sm: "row" }} spacing={1} sx={{ justifyContent: "space-between", alignItems: { sm: "center" } }}>
                      <Typography variant="subtitle1" component="h3" sx={{ fontWeight: 700 }}>
                        {project.project_name}
                      </Typography>
                      <Stack direction="row" spacing={1} useFlexGap sx={{ flexWrap: "wrap" }}>
                        <Chip
                          size="small"
                          label={project.archive_reason === "organization_archive"
                            ? "Archivé avec l’organisation"
                            : "Archivé indépendamment"}
                          color={project.eligible_for_bulk_reopen ? "info" : "default"}
                          variant="outlined"
                        />
                        <Chip
                          size="small"
                          label={VISIBILITY_LABELS[project.visibility]}
                          variant="outlined"
                        />
                      </Stack>
                    </Stack>
                    <Box>
                      <ActionButton
                        emphasis="secondary"
                        size="small"
                        disabled={busy}
                        onClick={() => { handleReopenOne(project); }}
                      >
                        Rouvrir {project.project_name}
                      </ActionButton>
                    </Box>
                  </Stack>
                </Paper>
              ))
            )}
          </Stack>
        </DialogContent>
        <DialogActions
          sx={{
            px: 3,
            pb: 2,
            flexDirection: { xs: "column", sm: "row" },
            alignItems: { xs: "stretch", sm: "center" },
            gap: 1,
          }}
        >
          {eligibleCount > 0 && (
            <ActionButton disabled={busy} onClick={handleReopenAllEligible}>
              Rouvrir les projets éligibles ({String(eligibleCount)})
            </ActionButton>
          )}
          <ActionButton emphasis="quiet" disabled={busy} onClick={() => { setDialogOpen(false); }}>
            Laisser les projets archivés
          </ActionButton>
        </DialogActions>
      </Dialog>
    </Paper>
  );
}
